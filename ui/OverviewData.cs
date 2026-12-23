// The Overview's data, read from the files on disk so it works while the engine is off.
// Sources: <data>\store\journal-*.jsonl (every
// done, only logged and undo), meter-*.jsonl (Paceline's own CPU and memory), sessions-*.jsonl (game sessions checked
// against governor2), <data>\learner.json, <root>\state\update.json (src/updater.rs state_path). No row is made up: an
// empty or missing file is an empty view.
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.Json.Nodes;

namespace PacelineApp
{
    internal sealed class JRow
    {
        public long Id, Pid; public double Ts; public long? UndoOf;
        public string Kind = "", Feature = "", Exe = "", Reason = "";
        public JsonNode Action;
        // a pause Windows itself ends with the engine that made it (src/actuate.rs PAUSED_BY_HANDLE)
        public bool ByHandle;
        static double? D(JsonNode n) => n is JsonValue v && v.TryGetValue<double>(out var x) ? x : null;
        public static JRow Parse(string line)
        {
            try
            {
                if (JsonNode.Parse(line) is not JsonObject o) return null;
                // the action node is detached from the parsed row and kept as is (no deep copy of every row)
                var act = o["action"]; o.Remove("action");
                return new JRow
                {
                    Id = (long)(D(o["id"]) ?? -1), Ts = D(o["ts"]) ?? 0, Pid = (long)(D(o["pid"]) ?? 0), UndoOf = D(o["undo_of"]) is double u ? (long)u : null,
                    Kind = string.Intern((string)o["kind"] ?? ""), Feature = string.Intern((string)o["feature"] ?? ""), Exe = string.Intern((string)o["exe"] ?? ""), Reason = (string)o["reason"] ?? "",
                    Action = act, ByHandle = o["before"] is JsonValue bv && bv.TryGetValue<string>(out var bs) && bs == "handle",
                };
            }
            catch { return null; }
        }
    }

    internal sealed class OverviewData
    {
        public List<JRow> Rows = new();      // the journal rows of the last RowsWindow with ts <= now, oldest first
        public List<JRow> Open = new();      // changes in place now: live rows no later row closes (undo_of), as Enforcer::reopen reads them
        public List<(double T, double Cpu, double Ram, bool Over)> Meter = new(); // the last hour of self-meter samples
        public List<JsonObject> Sessions = new(); // game sessions of the last 7 days, MinGameSessionSecs or longer
        // collectors::MIN_GAME_SESSION_SECS (src/collectors.rs): a shorter row, stored by an older engine, is not a game session
        public const double MinGameSessionSecs = 120;
        public JsonObject Learner, Update;

        // what the app keeps of the journal in memory (gate note "journal kept fully in memory"; PacelineApp at ~320 MB on
        // the laptop): every row of the last 8 days (the 7d chart and the timelines), and of older files only what tells a
        // change still in place (its live row and the rows that close one). A file no longer on disk leaves the cache.
        public const double RowsWindow = 8 * 86400;
        static readonly Dictionary<string, (long Len, DateTime M, bool Full, List<JRow> Rows)> cache = new(StringComparer.OrdinalIgnoreCase);

        public static OverviewData Read(string dataDir, string root, double now)
        {
            var d = new OverviewData();
            string store = Path.Combine(dataDir ?? "", "store");
            if (Directory.Exists(store))
            {
                var files = Directory.GetFiles(store, "journal-*.jsonl").OrderBy(f => f, StringComparer.Ordinal).ToList();
                Purge(files);
                var all = new List<JRow>();
                foreach (var f in files)
                {
                    bool full = DayEnd(f) is not double end || end >= now - RowsWindow;
                    all.AddRange(Journal(f, full).Where(r => r.Ts <= now));
                }
                all.Sort((a, b) => a.Ts != b.Ts ? a.Ts.CompareTo(b.Ts) : a.Id.CompareTo(b.Id));
                var closed = new HashSet<long>(all.Where(r => r.UndoOf != null).Select(r => r.UndoOf.Value));
                d.Open = all.Where(r => r.Kind == "live" && !closed.Contains(r.Id)).ToList();
                d.Rows = all.Where(r => r.Ts >= now - RowsWindow).ToList();

                foreach (var f in Directory.GetFiles(store, "meter-*.jsonl").OrderByDescending(f => f, StringComparer.Ordinal).Take(2))
                    foreach (var l in Tail(f, 256 * 1024))
                    {
                        try
                        {
                            if (JsonNode.Parse(l) is not JsonObject o) continue;
                            double? t = Num(o["ts"]), c = Num(o["cpu_pct_1m"]), m = Num(o["ram_mb"]);
                            if (t == null || c == null || m == null || t > now || t < now - 3600) continue;
                            d.Meter.Add((t.Value, c.Value, m.Value, o["over_budget"] is JsonValue ob && ob.TryGetValue<bool>(out var b) && b));
                        }
                        catch { }
                    }
                d.Meter.Sort((a, b) => a.T.CompareTo(b.T));
                if (d.Meter.Count > 360) { int k = (int)Math.Ceiling(d.Meter.Count / 360.0); d.Meter = d.Meter.Where((_, i) => i % k == 0 || i == d.Meter.Count - 1).ToList(); }

                foreach (var f in Directory.GetFiles(store, "sessions-*.jsonl").OrderByDescending(f => f, StringComparer.Ordinal).Take(8))
                    foreach (var l in SafeLines(f))
                        try { if (JsonNode.Parse(l) is JsonObject o && (Num(o["end"]) ?? 0) >= now - 7 * 86400 && (Num(o["start"]) ?? 0) <= now && SessionSecs(o) >= MinGameSessionSecs) d.Sessions.Add(o); } catch { }
                // only real game sessions: judged by the evidence-based detection with a game of ours, or
                // with a live game hold in them (older rows of the 3D-only detection drew false game bands)
                d.Sessions = d.Sessions.Where(s => RealSession(s, d.Rows)).OrderBy(s => Num(s["start"]) ?? 0).ToList();
                // a game running now shows on the chart before its sessions row is stored (at its end)
                double after = d.Sessions.Count > 0 ? d.Sessions.Max(s => Num(s["end"]) ?? 0) : 0;
                if (LoadHistory.OngoingGame(dataDir, now, after) is (double ga, double gb) && gb - ga >= MinGameSessionSecs)
                    d.Sessions.Add(new JsonObject { ["start"] = ga, ["end"] = gb, ["secs"] = gb - ga, ["ours"] = new JsonArray(), ["ongoing"] = true });
            }
            d.Learner = Obj(Path.Combine(dataDir ?? "", "learner.json"));
            if (root != null) d.Update = Obj(Path.Combine(root, "state", "update.json"));
            return d;
        }

        internal static bool RealSession(JsonObject s, List<JRow> rows)
        {
            double a = Num(s["start"]) ?? 0, b = Num(s["end"]) ?? 0;
            bool ours = (s["ours"] as JsonArray)?.Count > 0;
            bool judged = s["judged"] is JsonValue j && j.TryGetValue<bool>(out var x) && x;
            return ours && judged || rows.Any(r => r.Feature == "hold" && r.Kind == "live" && r.Ts >= a - 5 && r.Ts <= b + 5);
        }

        // collectors::session_secs: its secs, else end - start
        static double SessionSecs(JsonObject o) => Num(o["secs"]) ?? ((Num(o["end"]) ?? 0) - (Num(o["start"]) ?? 0));
        static double? Num(JsonNode n) => n is JsonValue v && v.TryGetValue<double>(out var x) && !double.IsNaN(x) ? x : null;
        static JsonObject Obj(string p) { try { return File.Exists(p) ? JsonNode.Parse(File.ReadAllText(p)) as JsonObject : null; } catch { return null; } }
        static IEnumerable<string> SafeLines(string f)
        {
            try { using var fs = new FileStream(f, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete); using var r = new StreamReader(fs); return r.ReadToEnd().Split('\n').Select(x => x.Trim()).Where(x => x.Length > 0).ToList(); }
            catch { return Array.Empty<string>(); }
        }
        // a journal file parsed once per size and write time (the engine appends to today's file only); `full` false
        // keeps only the rows that tell a change still in place
        static List<JRow> Journal(string f, bool full)
        {
            var fi = new FileInfo(f);
            lock (cache)
                if (cache.TryGetValue(f, out var c) && c.Len == fi.Length && c.M == fi.LastWriteTimeUtc && c.Full == full) return c.Rows;
            var rows = SafeLines(f).Select(JRow.Parse).Where(r => r != null && (full || r.Kind == "live" || r.UndoOf != null)).ToList();
            rows.TrimExcess();
            lock (cache) cache[f] = (fi.Length, fi.LastWriteTimeUtc, full, rows);
            return rows;
        }
        // the cache keeps only files still on disk
        internal static void Purge(IReadOnlyCollection<string> onDisk)
        {
            var keep = new HashSet<string>(onDisk, StringComparer.OrdinalIgnoreCase);
            lock (cache) foreach (var k in cache.Keys.Where(k => !keep.Contains(k)).ToList()) cache.Remove(k);
        }
        internal static int CachedFiles { get { lock (cache) return cache.Count; } }
        // the end of a store file's day (<kind>-YYYY-MM-DD.jsonl), unix seconds
        static double? DayEnd(string f)
        {
            string n = Path.GetFileNameWithoutExtension(f);
            return n.Length >= 10 && DateTime.TryParseExact(n[^10..], "yyyy-MM-dd", System.Globalization.CultureInfo.InvariantCulture, System.Globalization.DateTimeStyles.AdjustToUniversal | System.Globalization.DateTimeStyles.AssumeUniversal, out var day)
                ? new DateTimeOffset(day.AddDays(1), TimeSpan.Zero).ToUnixTimeSeconds() : null;
        }
        // the last `bytes` of a file as whole lines (the meter files reach megabytes a day)
        static IEnumerable<string> Tail(string f, int bytes)
        {
            try
            {
                using var fs = new FileStream(f, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
                long start = Math.Max(0, fs.Length - bytes);
                fs.Seek(start, SeekOrigin.Begin);
                var buf = new byte[fs.Length - start]; int n = 0, k;
                while (n < buf.Length && (k = fs.Read(buf, n, buf.Length - n)) > 0) n += k;
                var lines = Encoding.UTF8.GetString(buf, 0, n).Split('\n').Select(x => x.Trim()).Where(x => x.Length > 0).ToList();
                if (start > 0 && lines.Count > 0) lines.RemoveAt(0); // a cut first line
                return lines;
            }
            catch { return Array.Empty<string>(); }
        }
    }
}
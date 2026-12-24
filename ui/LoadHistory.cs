// The busy chart over hours and days.
// The engine keeps only ~6 minutes in memory (src/web.rs HISTORY_CAP); every sample it took is on disk in
// data/store/samples-*.jsonl (one row about every 2 s, ~6.5 MB a day). Each file is read once into 20-second steps
// (sum, count, low, high, samples over 85%, samples with a game running) and kept by file length and time; today's
// file is read on from where the last read stopped, so a week of data costs one pass and then a few new lines.
// A range is drawn from those steps merged into its own step (1h: 20 s, 24h: 5 min, 7d: 30 min): the line is the
// average, the band the lowest and highest sample in each step, so a short spike stays visible.
using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;

namespace PacelineApp
{
    // Ram: the average share of RAM in use in the step (NaN: no sample of the step has one; engines before the RAM reading)
    // Gpu: the average graphics load (3D), NaN when no sample of the step has one
    // Awake: seconds the PC had been awake at a live sample (src/util.rs awake_secs; NaN: not reported)
    internal sealed class LoadStep { public double T0, Avg, Min, Max, SatFrac, Ram = double.NaN, Gpu = double.NaN, Awake = double.NaN; public int N; }
    internal sealed class LoadDay { public DateTime Day; public double Avg = -1, BusiestHourAvg = -1, MaxedMin; public int BusiestHour = -1, N; }

    internal static class LoadHistory
    {
        public const int Step = 20;
        public const double Saturated = 85, BusyFrom = 50;
        // RamSum / RamN: samples with a RAM reading; G: samples with a game running (the "games" list not empty)
        sealed class Agg { public double Sum, Min = double.MaxValue, Max = double.MinValue, RamSum, GpuSum; public int N, Sat, RamN, GpuN, G; }
        sealed class FileAgg { public long Len, Off; public DateTime Mt; public SortedDictionary<long, Agg> Steps = new(); }
        static readonly Dictionary<string, FileAgg> cache = new(StringComparer.OrdinalIgnoreCase);

        // the 20 s steps of every samples file that can hold [from, to]
        static List<KeyValuePair<long, Agg>> Steps(string dataDir, double from, double to)
        {
            var store = Path.Combine(dataDir ?? "", "store");
            var all = new List<KeyValuePair<long, Agg>>();
            if (!Directory.Exists(store)) return all;
            DateTime d0 = DateTimeOffset.FromUnixTimeSeconds((long)from).UtcDateTime.Date.AddDays(-1), d1 = DateTimeOffset.FromUnixTimeSeconds((long)to).UtcDateTime.Date.AddDays(1);
            long k0 = (long)Math.Floor(from / Step), k1 = (long)Math.Floor(to / Step);
            var files = Directory.GetFiles(store, "samples-*.jsonl");
            // memory: only the files on disk and of the longest range (7d, plus a day each side) stay cached
            DateTime oldest = DateTimeOffset.FromUnixTimeSeconds((long)to).UtcDateTime.Date.AddDays(-9);
            lock (cache)
            {
                var keep = new HashSet<string>(files, StringComparer.OrdinalIgnoreCase);
                foreach (var k in cache.Keys.ToList())
                {
                    var st = Path.GetFileNameWithoutExtension(k).Substring(8);
                    if (!keep.Contains(k) || DateTime.TryParseExact(st, "yyyy-MM-dd", CultureInfo.InvariantCulture, DateTimeStyles.None, out var kd) && kd < oldest) cache.Remove(k);
                }
            }
            foreach (var f in files)
            {
                var stem = Path.GetFileNameWithoutExtension(f).Substring(8);
                if (DateTime.TryParseExact(stem, "yyyy-MM-dd", CultureInfo.InvariantCulture, DateTimeStyles.None, out var day) && (day < d0 || day > d1)) continue;
                FileAgg fa;
                lock (cache)
                {
                    if (!cache.TryGetValue(f, out fa)) cache[f] = fa = new FileAgg();
                    try { Read(f, fa); } catch (IOException) { } catch (UnauthorizedAccessException) { }
                    foreach (var kv in fa.Steps) if (kv.Key >= k0 && kv.Key <= k1) all.Add(kv);
                }
            }
            all.Sort((a, b) => a.Key.CompareTo(b.Key));
            return all;
        }

        static void Read(string f, FileAgg fa)
        {
            var fi = new FileInfo(f);
            if (!fi.Exists) return;
            if (fi.Length == fa.Len && fi.LastWriteTimeUtc == fa.Mt) return;
            if (fi.Length < fa.Off) { fa.Steps.Clear(); fa.Off = 0; }
            using var fs = new FileStream(f, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
            fs.Seek(fa.Off, SeekOrigin.Begin);
            var buf = new byte[1 << 20]; var carry = new List<byte>();
            long pos = fa.Off, at = fa.Off; int n;
            while ((n = fs.Read(buf, 0, buf.Length)) > 0)
            {
                long bufStart = at; at += n;
                int start = 0;
                for (int i = 0; i < n; i++)
                {
                    if (buf[i] != (byte)'\n') continue;
                    if (carry.Count > 0) { carry.AddRange(new ArraySegment<byte>(buf, start, i - start)); Line(carry.ToArray(), 0, carry.Count, fa); carry.Clear(); }
                    else Line(buf, start, i - start, fa);
                    pos = bufStart + i + 1; start = i + 1;
                }
                if (start < n) carry.AddRange(new ArraySegment<byte>(buf, start, n - start));
            }
            // a line still being written stays for the next read
            fa.Off = pos; fa.Len = fi.Length; fa.Mt = fi.LastWriteTimeUtc;
            if (carry.Count > 0) fa.Len = -1;
        }

        static readonly byte[] KTs = Encoding.ASCII.GetBytes("\"ts\":"), KTotal = Encoding.ASCII.GetBytes("\"total\":"), KRam = Encoding.ASCII.GetBytes("\"ram\":"), KGpu = Encoding.ASCII.GetBytes("\"gpu\":"),
            KGames = Encoding.ASCII.GetBytes("\"games\":[");
        static void Line(byte[] b, int s, int len, FileAgg fa)
        {
            double ts = Num(b, s, len, KTs), tot = Num(b, s, len, KTotal), ram = Num(b, s, len, KRam);
            if (double.IsNaN(ts) || double.IsNaN(tot)) return;
            long k = (long)Math.Floor(ts / Step);
            if (!fa.Steps.TryGetValue(k, out var a)) fa.Steps[k] = a = new Agg();
            a.Sum += tot; a.N++; a.Min = Math.Min(a.Min, tot); a.Max = Math.Max(a.Max, tot); if (tot > Saturated) a.Sat++;
            if (!double.IsNaN(ram)) { a.RamSum += ram; a.RamN++; }
            double gpu = Num(b, s, len, KGpu);
            if (!double.IsNaN(gpu)) { a.GpuSum += gpu; a.GpuN++; }
            int g = Find(b, s, len, KGames);
            if (g >= 0 && g < s + len && b[g] != (byte)']') a.G++;
        }
        // the index just after `key` in the line, -1 when it is not there
        static int Find(byte[] b, int s, int len, byte[] key)
        {
            int end = s + len;
            for (int i = s; i + key.Length < end; i++)
            {
                int j = 0; while (j < key.Length && b[i + j] == key[j]) j++;
                if (j == key.Length) return i + key.Length;
            }
            return -1;
        }
        static double Num(byte[] b, int s, int len, byte[] key)
        {
            int end = s + len;
            for (int i = s; i + key.Length < end; i++)
            {
                int j = 0; while (j < key.Length && b[i + j] == key[j]) j++;
                if (j < key.Length) continue;
                int p = i + key.Length, q = p;
                while (q < end && (b[q] == '-' || b[q] == '.' || b[q] == 'e' || b[q] == 'E' || b[q] == '+' || (b[q] >= '0' && b[q] <= '9'))) q++;
                return q > p && double.TryParse(Encoding.ASCII.GetString(b, p, q - p), NumberStyles.Float, CultureInfo.InvariantCulture, out var v) ? v : double.NaN;
            }
            return double.NaN;
        }

        // [from, to] in steps of `step` seconds: average, low, high and the share over 85% of the samples in each
        // `live`: the engine's own 20 s steps of the last quarter of an hour (status "steps"), for what has not reached the
        // disk yet: the line runs up to now with no hole between the stored part and the live one
        public static List<LoadStep> Range(string dataDir, double from, double to, int step, System.Text.Json.Nodes.JsonArray live = null)
        {
            var stored = Steps(dataDir, from, to);
            long lastKey = stored.Count > 0 ? stored[^1].Key : long.MinValue;
            foreach (var l in (live ?? new()).OfType<System.Text.Json.Nodes.JsonArray>())
            {
                double V(int i) => i < l.Count && l[i] is System.Text.Json.Nodes.JsonValue v && v.TryGetValue<double>(out var x) ? x : double.NaN;
                double t0 = V(0), avg = V(1); int n = double.IsNaN(V(6)) ? 0 : (int)V(6);
                if (double.IsNaN(t0) || double.IsNaN(avg) || n < 1 || t0 < from || t0 > to) continue;
                long k = (long)Math.Floor(t0 / Step);
                // the newest stored step is often half written: the engine's has all of its samples
                if (k < lastKey || k == lastKey && stored[^1].Value.N >= n) continue;
                if (k == lastKey) stored.RemoveAt(stored.Count - 1);
                var a = new Agg { Sum = avg * n, N = n, Min = V(2), Max = V(3), Sat = double.IsNaN(V(7)) ? 0 : (int)V(7) };
                if (!double.IsNaN(V(4))) { a.RamSum = V(4) * n; a.RamN = n; }
                if (!double.IsNaN(V(5))) { a.GpuSum = V(5) * n; a.GpuN = n; }
                stored.Add(new(k, a)); lastKey = k;
            }
            var res = new List<LoadStep>();
            LoadStep cur = null; double sum = 0, ramSum = 0, gpuSum = 0; int sat = 0, ramN = 0, gpuN = 0; long ck = long.MinValue;
            void Close() { cur.Avg = sum / cur.N; cur.SatFrac = (double)sat / cur.N; cur.Ram = ramN > 0 ? ramSum / ramN : double.NaN; cur.Gpu = gpuN > 0 ? gpuSum / gpuN : double.NaN; res.Add(cur); }
            foreach (var kv in stored)
            {
                long k = (long)Math.Floor(kv.Key * (double)Step / step);
                if (k != ck)
                {
                    if (cur != null) Close();
                    cur = new LoadStep { T0 = k * (double)step, Min = double.MaxValue, Max = double.MinValue }; sum = 0; sat = 0; ramSum = 0; ramN = 0; gpuSum = 0; gpuN = 0; ck = k;
                }
                var a = kv.Value; cur.N += a.N; sum += a.Sum; sat += a.Sat; ramSum += a.RamSum; ramN += a.RamN; gpuSum += a.GpuSum; gpuN += a.GpuN; cur.Min = Math.Min(cur.Min, a.Min); cur.Max = Math.Max(cur.Max, a.Max);
            }
            if (cur != null) Close();
            return res;
        }

        // one row per local day for the last `days` days (oldest first): average, busiest hour, minutes over 85%
        public static List<LoadDay> Days(string dataDir, double now, int days)
        {
            var today = DateTimeOffset.FromUnixTimeSeconds((long)now).LocalDateTime.Date;
            var res = Enumerable.Range(0, days).Select(i => new LoadDay { Day = today.AddDays(i - days + 1) }).ToList();
            double from = new DateTimeOffset(res[0].Day).ToUnixTimeSeconds();
            var hours = new Dictionary<(int Day, int Hour), (double Sum, int N, int Steps)>();
            var tot = new double[days]; var n = new int[days]; var maxed = new double[days];
            foreach (var kv in Steps(dataDir, from, now))
            {
                var local = DateTimeOffset.FromUnixTimeSeconds(kv.Key * Step).LocalDateTime;
                int di = (int)(local.Date - res[0].Day).TotalDays;
                if (di < 0 || di >= days) continue;
                var a = kv.Value; tot[di] += a.Sum; n[di] += a.N; maxed[di] += (double)a.Sat / a.N * Step / 60;
                var key = (di, local.Hour); hours.TryGetValue(key, out var h); hours[key] = (h.Sum + a.Sum, h.N + a.N, h.Steps + 1);
            }
            for (int i = 0; i < days; i++)
            {
                if (n[i] == 0) continue;
                res[i].N = n[i]; res[i].Avg = tot[i] / n[i]; res[i].MaxedMin = maxed[i];
                // the busiest hour counts only an hour with samples in at least 5 minutes of it (15 steps of 20 s)
                var best = hours.Where(h => h.Key.Day == i && h.Value.Steps >= 15).OrderByDescending(h => h.Value.Sum / h.Value.N).FirstOrDefault();
                if (best.Value.N > 0) { res[i].BusiestHour = best.Key.Hour; res[i].BusiestHourAvg = best.Value.Sum / best.Value.N; }
            }
            return res;
        }

        // the chart shows the game session too: a game session still running has no sessions row yet
        // (the engine stores one when the game ends). Its time is the newest run of 20 s steps whose samples name a game
        // (the engine's evidence-based detection), started after `after` (the newest stored session's end), with no gap
        // over a minute, and fresh: its last step at most 5 minutes old (the engine writes samples every 2 minutes
        // during a game). Null when there is none.
        public static (double A, double B)? OngoingGame(string dataDir, double now, double after)
        {
            var s = Steps(dataDir, Math.Max(after, now - 86400), now);
            int i = s.Count - 1;
            while (i >= 0 && s[i].Value.G == 0) i--;
            if (i < 0 || now - (s[i].Key + 1) * (double)Step > 300) return null;
            double b = (s[i].Key + 1) * (double)Step; int j = i;
            while (j > 0 && s[j - 1].Value.G > 0 && s[j].Key - s[j - 1].Key <= 3) j--;
            double a = Math.Max(after, s[j].Key * (double)Step);
            return b > a ? (a, Math.Min(now, b)) : null;
        }

        // any sample on disk in the day before `t`, or any older samples file: a gap at the start
        // of a range is then "Paceline was not running", not "no data yet" (gate note)
        public static bool AnyBefore(string dataDir, double t)
        {
            if (Steps(dataDir, t - 86400, t).Count > 0) return true;
            var store = Path.Combine(dataDir ?? "", "store");
            if (!Directory.Exists(store)) return false;
            var day = DateTimeOffset.FromUnixTimeSeconds((long)t).UtcDateTime.Date.AddDays(-1);
            return Directory.GetFiles(store, "samples-*.jsonl").Any(f => DateTime.TryParseExact(Path.GetFileNameWithoutExtension(f).Substring(8), "yyyy-MM-dd", CultureInfo.InvariantCulture, DateTimeStyles.None, out var d) && d < day);
        }

        // the first sample on disk at or after `from` (NaN: none), for the "no data yet" shade
        public static double First(string dataDir, double from, double to)
        {
            var s = Steps(dataDir, from, to);
            return s.Count == 0 ? double.NaN : s[0].Key * (double)Step;
        }
    }
}
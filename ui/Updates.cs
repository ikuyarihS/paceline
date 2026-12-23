// Updates in the hub.
// The Rust side does every check, download and signature check (src/updater.rs); this app reads its
// two files and asks it:
//   <root>\state\update-status.json  what the updater does now: checking, up to date, downloading n%, ready, waiting
//                                    until the game closes, applying, error, no_key (updater::Status)
//   <root>\state\update.json         current, previous (N-1), ready, last check, the owner's switch and channel
// Check now, Restart to update and Go back ask the engine (POST /api/update/check|apply|rollback) when it answers, else
// run `paceline.exe update check|apply|rollback` hidden (the same code). After a version switch (gone back, or a new
// version whose engine has reported healthy) SyncInstall brings the install folder's app, plugin and CLI exes to the
// current version's copies in app\<version>\, and the app starts again. A version still on trial ("pending" in
// update.json) is never copied: when it fails, the launcher goes back and the install folder was never touched.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text.Json.Nodes;
using System.Threading.Tasks;

namespace PacelineApp
{
    internal sealed class UpdateInfo
    {
        public string State = "", Version = "", Notes = "", Error = "", Current = "", Pending = "", Previous = "", Ready = "", Channel = "stable", GivenUp = "";
        public double Progress, Ts, LastCheck;
        public bool AutoOff;
        // a go back that waits until the game closes: the line is shown, but no update is waiting
        public bool GoingBack => State == "waiting_game" && Previous.Length > 0 && Version == Previous;
        public bool IsReady => State == "ready" || State == "waiting_game" && !GoingBack;
        // a above b, in the engine's order (src/updater.rs Version): 0.3.0-beta.1, 0.3.0-beta.2, 0.3.0-beta.10, 0.3.0
        static bool Newer(string a, string b)
        {
            string[] x = a.Split('-', 2), y = b.Split('-', 2);
            if (!System.Version.TryParse(x[0], out var p) || !System.Version.TryParse(y[0], out var q)) return false;
            if (p != q) return p > q;
            if (x.Length < 2 || y.Length < 2) return x.Length < y.Length;
            string[] i = x[1].Split('.'), j = y[1].Split('.');
            for (int k = 0; k < Math.Min(i.Length, j.Length); k++)
            {
                bool n = ulong.TryParse(i[k], out var c) & ulong.TryParse(j[k], out var d);
                int o = n ? c.CompareTo(d) : string.CompareOrdinal(i[k], j[k]);
                if (o != 0) return o > 0;
            }
            return i.Length > j.Length;
        }
        static string S(JsonNode n) => n is JsonValue v && v.TryGetValue<string>(out var s) ? s : "";
        static double D(JsonNode n) => n is JsonValue v && v.TryGetValue<double>(out var x) ? x : 0;

        // status: update-status.json, state: update.json, cfgChannel: the config's update.channel; now: for a stale line
        public static UpdateInfo From(JsonObject status, JsonObject state, string cfgChannel, double now)
        {
            var u = new UpdateInfo
            {
                State = S(status?["state"]), Version = S(status?["version"]), Notes = S(status?["notes"]), Error = S(status?["error"]),
                Progress = D(status?["progress"]), Ts = D(status?["ts"]),
                Current = S(state?["current"]), Pending = S(state?["pending"]), Previous = S(state?["previous"]), Ready = S(state?["ready"]),
                LastCheck = D(state?["last_check"]), AutoOff = state?["auto_off"] is JsonValue a && a.TryGetValue<bool>(out var b) && b,
            };
            if (state?["bad"] is JsonArray bad)
                foreach (var g in bad) if (Newer(S(g), u.Current) && (u.GivenUp.Length == 0 || Newer(S(g), u.GivenUp))) u.GivenUp = S(g);
            string ch = S(state?["channel"]);
            u.Channel = ch == "stable" || ch == "beta" ? ch : cfgChannel == "beta" ? "beta" : "stable";
            // a download waiting (update.json) wins over an older line; a check that never finished says so
            if (u.Ready.Length > 0 && u.State != "waiting_game" && u.State != "applying" && !(u.State is "checking" or "downloading"))
            {
                if (u.Version != u.Ready) u.Notes = S(state?["ready_notes"]);
                u.State = "ready"; u.Version = u.Ready; u.Progress = 100;
            }
            if ((u.State == "checking" || u.State == "downloading") && now - u.Ts > 1200)
            {
                u.State = "error"; u.Error = "The last check did not finish";
            }
            // a line about another version than the one in use (switched while the engine was off) says nothing
            if (u.Ready.Length == 0 && u.IsReady || u.State == "up_to_date" && u.Version.Length > 0 && u.Current.Length > 0 && u.Version != u.Current) u.State = u.Version = u.Notes = "";
            return u;
        }
    }

    internal static class Updates
    {
        // render: the Updates card from a fixture (ui/fixtures/update/<state>.json), never from the disk
        internal static UpdateInfo Fixture;
        static string StateDir => Path.Combine(Engine.Root, "state");
        static JsonObject Obj(string p)
        {
            try
            {
                if (!File.Exists(p)) return null;
                using var fs = new FileStream(p, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
                using var r = new StreamReader(fs);
                return JsonNode.Parse(r.ReadToEnd().TrimStart('\uFEFF')) as JsonObject;
            }
            catch { return null; }
        }
        public static UpdateInfo Read(double now)
        {
            if (Fixture != null) return Fixture;
            var cfg = Obj(Path.Combine(Engine.Root, "data", "config.json"));
            string ch = cfg?["update"]?["channel"] is JsonValue v && v.TryGetValue<string>(out var s) ? s : "stable";
            return UpdateInfo.From(Obj(Path.Combine(StateDir, "update-status.json")), Obj(Path.Combine(StateDir, "update.json")), ch, now);
        }

        // this app's own version (PacelineApp.csproj Version; the release script sets it to Cargo.toml's)
        public static string AppVersion
        {
            get
            {
                // the informational version keeps a prerelease tag (0.3.0-beta.1); the build adds "+<commit>"
                var iv = (System.Reflection.AssemblyInformationalVersionAttribute)Attribute.GetCustomAttribute(typeof(Updates).Assembly, typeof(System.Reflection.AssemblyInformationalVersionAttribute));
                if (iv != null && iv.InformationalVersion.Length > 0) return iv.InformationalVersion.Split('+')[0];
                var v = typeof(Updates).Assembly.GetName().Version;
                return v == null ? "" : $"{v.Major}.{v.Minor}.{v.Build}";
            }
        }

        static string Cli(bool wait, params string[] args)
        {
            var exe = Path.Combine(AppContext.BaseDirectory, "paceline.exe");
            if (!File.Exists(exe)) return "paceline.exe is not next to PacelineApp.exe";
            var psi = new ProcessStartInfo(exe) { UseShellExecute = false, CreateNoWindow = true, WorkingDirectory = AppContext.BaseDirectory };
            foreach (var a in args) psi.ArgumentList.Add(a);
            psi.Environment["PACELINE_ROOT"] = Engine.Root;
            using var p = Process.Start(psi);
            if (p == null) return "could not start paceline.exe";
            if (!wait) return null;
            if (!p.WaitForExit(60000)) return "paceline.exe did not answer";
            return p.ExitCode == 0 ? null : "paceline.exe " + string.Join(" ", args) + " failed";
        }

        // check | apply | rollback: null when asked, else why not
        public static async Task<string> Ask(string what)
        {
            // (another folder's engine on our port is not asked: it would update that folder)
            if (await Task.Run(() => Engine.Asked()) is (true, null)) return await Engine.Post("api/update/" + what) != null ? null : "Paceline did not take that request";
            return await Task.Run(() =>
            {
                // the engine is not running: the CLI does the same, and the next engine start runs the new version
                if (what == "check") return Cli(false, "update", "check");
                string why = Cli(true, "update", what);
                if (why == null && PacelineSwitch.EngineWanted()) { Engine.Want(); _ = Task.Run(() => Engine.Ensure(PacelineSwitch.EngineWanted)); }
                return why;
            });
        }
        public static Task<string> SetAuto(bool on) => Task.Run(() => Cli(true, "update", "auto", on ? "on" : "off"));
        public static Task<string> SetChannel(string ch) => Task.Run(() => Cli(true, "update", "channel", ch));

        // the version whose ready toast was shown (data\app.json "updateNotified"), so it shows once per version
        static string AppJson => Path.Combine(Engine.Root, "data", "app.json");
        public static bool FirstNotice(string version)
        {
            try
            {
                return PacelineApp.AppJson.Update(o =>
                {
                    if (o["updateNotified"] is JsonValue v && v.TryGetValue<string>(out var s) && s == version) return false;
                    o["updateNotified"] = version;
                    return true;
                });
            }
            catch { return false; }
        }

        // the install folder's exes brought to app\<current>\ (only in an install: this app runs from the root, which
        // holds state\update.json and app\<current>\; a dev build copies nothing). A running exe cannot be overwritten
        // but can be renamed: each old copy becomes <name>.old (removed at the next start). Returns the names copied.
        static string LeftMark => Path.Combine(StateDir, "sync-left");
        // never during a trial: the install folder follows a version only when it is proven
        public static bool SyncLeft => File.Exists(LeftMark) && UpdateInfo.From(null, Obj(Path.Combine(StateDir, "update.json")), "", 0).Pending.Length == 0;
        public static List<string> SyncInstall()
        {
            var done = new List<string>();
            try
            {
                string root = Path.GetFullPath(Engine.Root).TrimEnd('\\'), here = Path.GetFullPath(AppContext.BaseDirectory).TrimEnd('\\');
                if (!string.Equals(root, here, StringComparison.OrdinalIgnoreCase)) return done;
                string cur = Obj(Path.Combine(root, "state", "update.json"))?["current"] is JsonValue v && v.TryGetValue<string>(out var s) ? s : "";
                var src = Path.Combine(root, "app", cur);
                if (cur.Length == 0 || cur.Contains("..") || !Directory.Exists(src)) return done;
                bool left = false;
                foreach (var f in Directory.GetFiles(src, "*.exe"))
                {
                    string name = Path.GetFileName(f), dst = Path.Combine(root, name);
                    string part = dst + ".new", moved = null;
                    try
                    {
                        if (File.Exists(dst) && Same(f, dst)) continue;
                        // the whole new file first: a copy that fails (disk full, file locked) leaves the old exe in place
                        File.Copy(f, part, true);
                        if (File.Exists(dst))
                        {
                            string old = dst + ".old";
                            try { if (File.Exists(old)) File.Delete(old); } catch { old = dst + "." + Guid.NewGuid().ToString("N").Substring(0, 6) + ".old"; }
                            File.Move(dst, old);
                            moved = old;
                        }
                        File.Move(part, dst);
                        done.Add(name);
                    }
                    catch (Exception ex)
                    {
                        left = true;
                        Program.Log("update: could not copy " + name + ": " + ex.Message);
                        try { if (moved != null && !File.Exists(dst)) File.Move(moved, dst); } catch (Exception e2) { Program.Log("update: could not put " + name + " back: " + e2.Message); }
                        try { File.Delete(part); } catch { }
                    }
                }
                // a file in use now is copied later (RefreshUpdates, or the next start), so the folder never stays mixed
                if (left) File.WriteAllText(LeftMark, cur); else File.Delete(LeftMark);
                if (done.Count > 0) Program.Log("update: install folder now at " + cur + " (" + string.Join(", ", done) + ")");
            }
            catch (Exception ex) { Program.Log("update: sync failed: " + ex.Message); }
            return done;
        }
        // the current version (state\update.json) is proven and not this app's own: an update was applied, or a rollback,
        // while the app was closed (or by the launcher itself)
        public static bool Switched()
        {
            var u = UpdateInfo.From(null, Obj(Path.Combine(Engine.Root, "state", "update.json")), "", 0);
            return u.Pending.Length == 0 && u.Current.Length > 0 && u.Current != AppVersion;
        }
        // a newer zip unpacked over the install by hand: this app is newer than the version in use, so that one follows
        // (src/updater.rs adopt decides: an older one, or one that was given up, is refused and SyncInstall puts the
        // version in use back)
        static string SayFile => Path.Combine(StateDir, "update-say.txt");
        // one line left for the tray by the start before this one (the app that was put back); null = none
        public static string TakeSay()
        {
            try { if (!File.Exists(SayFile)) return null; var s = File.ReadAllText(SayFile); File.Delete(SayFile); return s.Trim(); } catch { return null; }
        }
        // Why the files put in by hand could not be taken over (a program holds one of them): they stay where they are, the
        // version in use runs on, and the next start tries again. Null = taken over, or nothing to take over.
        public static string AdoptError;
        // app\<version in use>\paceline-engine.exe while AdoptError stands (null: start the install folder's)
        public static string StarterInUse()
        {
            if (AdoptError == null) return null;
            string cur = UpdateInfo.From(null, Obj(Path.Combine(StateDir, "update.json")), "", 0).Current;
            string dir = Path.Combine(Engine.Root, "app", cur);
            return cur.Length > 0 && File.Exists(Path.Combine(dir, "paceline.exe")) && File.Exists(Path.Combine(dir, "paceline-engine.exe")) ? Path.Combine(dir, "paceline-engine.exe") : null;
        }
        public static void Adopt()
        {
            string root = Path.GetFullPath(Engine.Root).TrimEnd('\\'), here = Path.GetFullPath(AppContext.BaseDirectory).TrimEnd('\\');
            if (!string.Equals(root, here, StringComparison.OrdinalIgnoreCase)) return;
            string Cur() => UpdateInfo.From(null, Obj(Path.Combine(root, "state", "update.json")), "", 0).Current;
            if (Cur().Length == 0 || Cur() == AppVersion) return;
            string exe = Path.Combine(here, "paceline.exe");
            if (!File.Exists(exe)) return;
            var until = DateTime.UtcNow.AddSeconds(10);
            for (; ; System.Threading.Thread.Sleep(1000))
            {
                int code = -1; string why;
                try
                {
                    var psi = new ProcessStartInfo(exe) { UseShellExecute = false, CreateNoWindow = true, WorkingDirectory = here, RedirectStandardError = true };
                    foreach (var a in new[] { "update", "adopt", AppVersion }) psi.ArgumentList.Add(a);
                    psi.Environment["PACELINE_ROOT"] = root;
                    using var p = Process.Start(psi);
                    var err = p.StandardError.ReadToEndAsync();
                    if (p.WaitForExit(60000)) { code = p.ExitCode; why = err.Result.Trim(); } else why = "paceline.exe did not answer";
                }
                catch (Exception ex) { why = ex.Message; }
                if (code == 0)
                {
                    try { File.Delete(LeftMark); } catch { }
                    Program.Log("update: version " + AppVersion + " was put in by hand and is now in use");
                    return;
                }
                // 4 = this app is the older one: an update was applied while it was closed
                if (code == 4) return;
                // 3 = refused (src/updater.rs NOT_TAKEN): the version in use is put back, and the app that starts then says why
                if (code == 3)
                {
                    why = why.Substring(why.IndexOf("not taken over: ", StringComparison.Ordinal) + "not taken over: ".Length);
                    Program.Log("update: version " + AppVersion + " was put in by hand and not taken over: " + why);
                    // without a kept copy of the version in use (never installed) nothing can be put back: the files stay as
                    // they are, and whether an engine starts from them is said by the app (Engine.Ensure), not here
                    bool kept = File.Exists(Path.Combine(root, "app", Cur(), "paceline-engine.exe"));
                    try { File.WriteAllText(SayFile, kept ? "Paceline stays on version " + Cur() + ": " + why + "." : "Version " + AppVersion + " is not set up. Unpack the whole zip again, then run paceline.exe install. Reason: " + why + "."); } catch { }
                    return;
                }
                if (DateTime.UtcNow < until) continue;
                AdoptError = why;
                Program.Log("update: version " + AppVersion + " was put in by hand and could not be taken over: " + why);
                return;
            }
        }
        public static void CleanOld()
        {
            try { foreach (var f in Directory.GetFiles(AppContext.BaseDirectory, "*.old")) try { File.Delete(f); } catch { } } catch { }
        }
        static bool Same(string a, string b)
        {
            var fa = new FileInfo(a); var fb = new FileInfo(b);
            if (fa.Length != fb.Length) return false;
            using var sa = File.OpenRead(a); using var sb = File.OpenRead(b);
            return System.Security.Cryptography.SHA256.HashData(sa).AsSpan().SequenceEqual(System.Security.Cryptography.SHA256.HashData(sb));
        }

        // this app again from the install folder, after the current one has quit (Program waits on --after <pid>)
        public static void Relaunch(bool tray)
        {
            var psi = new ProcessStartInfo(Path.Combine(AppContext.BaseDirectory, "PacelineApp.exe")) { UseShellExecute = false, WorkingDirectory = AppContext.BaseDirectory };
            if (tray) psi.ArgumentList.Add("--tray");
            psi.ArgumentList.Add("--after"); psi.ArgumentList.Add(Environment.ProcessId.ToString(System.Globalization.CultureInfo.InvariantCulture));
            using (Process.Start(psi)) { }
        }
    }
}
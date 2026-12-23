// The engine side: its local HTTP view (src/web.rs routes), starting it and asking it to stop.
// Install layout: PacelineApp.exe next to paceline.exe and paceline-engine.exe; the root is that folder
// (or PACELINE_ROOT, as util::install_root reads it).
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net.Http;
using System.Text.Json.Nodes;
using System.Threading;
using System.Threading.Tasks;

namespace PacelineApp
{
    internal static class Engine
    {
        public const int DefaultPort = 47610;
        static HttpClient http;
        public static int Port { get; private set; } = DefaultPort;

        public static string Root
        {
            get
            {
                var r = Environment.GetEnvironmentVariable("PACELINE_ROOT");
                return string.IsNullOrEmpty(r) ? AppContext.BaseDirectory.TrimEnd('\\', '/') : r;
            }
        }
        static string Exe(string name) => Path.Combine(AppContext.BaseDirectory, name);

        // the view port: data/config.json view.port when set (src/config.rs ViewCfg owns it), else 47610
        static int ReadPort()
        {
            try
            {
                var p = Path.Combine(Root, "data", "config.json");
                if (File.Exists(p) && JsonNode.Parse(File.ReadAllText(p))?["view"]?["port"] is JsonValue v && v.TryGetValue<int>(out int port) && port >= 1024 && port <= 65535) return port;
            }
            catch { }
            return DefaultPort;
        }

        static HttpClient Http()
        {
            if (http != null) return http;
            Port = ReadPort();
            http = new HttpClient { BaseAddress = new Uri($"http://127.0.0.1:{Port}/"), Timeout = TimeSpan.FromSeconds(2) };
            return http;
        }

        public static async Task<JsonNode> Status()
        {
            var s = await Http().GetStringAsync("api/status");
            return JsonNode.Parse(s);
        }

        // POST with the X-Paceline header the engine requires; the reply body, null when it refused or is not there
        public static async Task<JsonNode> Post(string path)
        {
            try
            {
                using var req = new HttpRequestMessage(HttpMethod.Post, path.TrimStart('/'));
                req.Headers.Add("X-Paceline", "1");
                using var r = await Http().SendAsync(req);
                if (!r.IsSuccessStatusCode) return null;
                var body = await r.Content.ReadAsStringAsync();
                return JsonNode.Parse(body.Length == 0 ? "{}" : body);
            }
            catch { return null; }
        }

        // an engine process of THIS install: its image is paceline-engine.exe in this folder or under its app\<version>\
        // (the launcher's copies); an engine of another folder (a dev or test root) does not count. A process whose
        // path cannot be read (an elevated engine read from a normal app) counts, so the app never starts a second one;
        // not in another Windows session, where it is another account's.
        public static bool EngineProcessRunning() => Engines().Any(e => e.Ours);
        static List<(bool Ours, string Folder)> Engines()
        {
            string dir = Path.GetFullPath(AppContext.BaseDirectory).TrimEnd('\\') + "\\";
            using var me = Process.GetCurrentProcess();
            var res = new List<(bool, string)>();
            foreach (var p in Process.GetProcessesByName("paceline-engine"))
            {
                using (p)
                {
                    try
                    {
                        var path = p.MainModule?.FileName;
                        res.Add((path == null || path.StartsWith(dir, StringComparison.OrdinalIgnoreCase), path == null ? null : InstallOf(Path.GetDirectoryName(path))));
                    }
                    catch
                    {
                        bool here = true;
                        try { here = p.SessionId == me.SessionId; } catch { }
                        res.Add((here, null));
                    }
                }
            }
            return res;
        }
        // <root>\app\<version> and <root> are both the install <root>
        static string InstallOf(string dir)
        {
            var up = Path.GetDirectoryName(dir);
            return up != null && Path.GetFileName(up).Equals("app", StringComparison.OrdinalIgnoreCase) ? Path.GetDirectoryName(up) : dir;
        }

        public static async Task<bool> Answers()
        {
            try { await Status(); return true; } catch { return false; }
        }
        static bool IsOurs(int pid)
        {
            try
            {
                using var p = Process.GetProcessById(pid);
                return p.MainModule.FileName.StartsWith(Path.GetFullPath(AppContext.BaseDirectory).TrimEnd('\\') + "\\", StringComparison.OrdinalIgnoreCase);
            }
            catch { return false; }
        }
        static bool SameFolder(string a, string b)
        {
            try { return string.Equals(Path.GetFullPath(a).TrimEnd('\\', '/'), Path.GetFullPath(b).TrimEnd('\\', '/'), StringComparison.OrdinalIgnoreCase); } catch { return false; }
        }
        // whose engine sent this /api/status reply: null = this folder's, else the other folder ("" = not known). An engine
        // says its folder itself; one from before that (or one that has no sample yet) is ours when a process of this install runs
        public static string OtherFolder(JsonNode reply)
        {
            if (reply?["status"]?["root"] is JsonValue v && v.TryGetValue<string>(out var root))
                // (one folder can have two names, a junction: then its process tells)
                return SameFolder(root, Root) || reply["status"]["pid"] is JsonValue n && n.TryGetValue<int>(out int pid) && IsOurs(pid) ? null : root;
            var all = Engines();
            return all.Any(e => e.Ours) ? null : all.Select(e => e.Folder).FirstOrDefault(f => f != null) ?? "";
        }
        // what answers on our port now: nothing, this folder's engine, or another folder's
        public static (bool Up, string Other) Asked()
        {
            JsonNode s;
            try { s = Status().GetAwaiter().GetResult(); } catch { return (false, null); }
            return (true, OtherFolder(s));
        }
        // this folder's engine, by its process or by its own answer
        public static bool OursUp() => EngineProcessRunning() || Asked() is (true, null);
        // the folders whose engines run beside this one now, whoever answers on our port: null = none. One whose folder cannot be read
        // is another account's: it changes nothing here
        public static string OtherRunning()
        {
            var dirs = Engines().Where(e => !e.Ours && e.Folder != null).Select(e => e.Folder).Distinct(StringComparer.OrdinalIgnoreCase).ToList();
            return dirs.Count == 0 ? null : string.Join(" and in ", dirs);
        }
        public static string OtherWords(string folder) => string.IsNullOrEmpty(folder) ? "another Paceline" : "another Paceline (in " + folder + ")";

        public const string Missing = "paceline-engine.exe is not next to PacelineApp.exe";
        // starts `paceline-engine.exe run` (GUI subsystem: no console window; it starts the launcher hidden) when no
        // engine process runs; returns null when started, else why not
        static string Start()
        {
            if (EngineProcessRunning()) return "already running";
            // files put in by hand that could not be taken over yet (one is held): the version in use starts from its own copy
            var exe = Updates.StarterInUse() ?? Exe("paceline-engine.exe");
            if (!File.Exists(exe)) return Missing;
            var psi = new ProcessStartInfo(exe, "run") { UseShellExecute = false, CreateNoWindow = true, WorkingDirectory = AppContext.BaseDirectory };
            psi.Environment["PACELINE_ROOT"] = Root;
            using (Process.Start(psi)) { }
            return null;
        }

        static string StateFile(string name) => Path.Combine(Root, "state", name);
        // a stop the engine has not finished yet (it removes the file when its undo is saved)
        public static bool Stopping() => File.Exists(StateFile("stop"));
        // what the last `paceline.exe stop` wrote (src/main.rs: its time and pid, new with every stop). Compared as text, never
        // as a time: a clock set back or a drive with coarse file times changes nothing. Null when it cannot be read now
        static string StopMark()
        {
            try
            {
                using var fs = new FileStream(StateFile("stop-asked"), FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
                using var r = new StreamReader(fs);
                return r.ReadToEnd();
            }
            catch (Exception ex) when (ex is FileNotFoundException or DirectoryNotFoundException) { return ""; }
            catch { return null; }
        }
        // the file's size and time, which Windows tells even while another program locks its text. Compared for "the same
        // file as before", never for older or newer. Null when there is no answer
        static string StopStamp()
        {
            try { var f = new FileInfo(StateFile("stop-asked")); return f.Exists ? f.Length + " " + f.LastWriteTimeUtc.Ticks : ""; }
            catch { return null; }
        }
        static string answered = "";
        // the mark could not be read when the engine was wanted (another program held the file): the first one read after
        // that is the old one, unless the file was written meanwhile (stamp): then it is a new stop
        static bool unread;
        static string stamp;
        static int round, done;   // the newest start, and the newest one that has ended
        static string doneWhy;
        static bool ended;    // this app exits: nothing starts any more
        static readonly object gate = new();
        // the engine is wanted from now on (this app's start, or an On): every stop asked before this is done with
        public static void Want() { lock (gate) { stamp = StopStamp(); var m = StopMark(); unread = m == null; if (m != null) answered = m; } }
        static bool StopAsked()
        {
            lock (gate)
            {
                if (StopMark() is not string m) return false;
                if (unread) { unread = false; answered = stamp == null || stamp == StopStamp() ? m : null; }
                return m != answered;
            }
        }
        // Exit: no start that still waits may go on
        public static void GiveUp() { lock (gate) ended = true; }

        public const string NotWanted = "it was turned off again";
        // Every start goes through here: this app's own, both On switches, an update asked while no engine ran. Null = the
        // engine runs; NotWanted = switched off, stopped, or this app exits meanwhile; else why it does not start. A start that a
        // newer one takes over from waits for that one and gives its answer.
        // It blocks (a few seconds, longer while an undo runs): never called on the window's thread.
        public static string Ensure(Func<bool> wanted, Action starting = null)
        {
            int mine;
            lock (gate) mine = ++round;
            string why = NotWanted;
            try { why = Run(mine, wanted, starting); }
            catch (Exception ex) { why = Reason(ex); Program.Log("the engine did not start: " + ex.Message); }
            finally { lock (gate) { if (mine == round) { done = mine; doneWhy = why; Monitor.PulseAll(gate); } } }
            lock (gate)
            {
                while (mine != round && done != round && !ended) Monitor.Wait(gate, 500);
                return ended ? NotWanted : mine == round ? why : doneWhy;
            }
        }
        // Windows' own sentence, without the two paths .NET puts before it: a tray message is short
        static string Reason(Exception ex) => (ex is System.ComponentModel.Win32Exception w ? new System.ComponentModel.Win32Exception(w.NativeErrorCode).Message : ex.Message).TrimEnd('.');
        static string Run(int mine, Func<bool> wanted, Action starting)
        {
            bool Mine() { lock (gate) return mine == round && !ended; }
            bool Go() => Mine() && wanted() && !StopAsked();
            // an engine that is there already: it stays (it answers twice, 3 s apart, with no stop open), or it is still
            // ending after an Exit or Off just before (undo, then its launcher): wait until it is gone. One that runs and
            // never answers (its port is taken) is left alone after a minute
            // Another folder's engine on our port, with none of ours: said as it is, and nothing is started beside it
            // (it never takes this folder's stop)
            bool once = false;
            var t = Stopwatch.StartNew();
            while (Go())
            {
                var (up, other) = Asked();
                bool ours = EngineProcessRunning(), stopping = ours && Stopping();
                if (!up && !ours) break;
                if (!stopping && (up && once || t.Elapsed.TotalSeconds > 60))
                    return ours || other == null ? null : OtherWords(other) + " runs on this port, so this one is not started; turn that one off first";
                once = up && !stopping;
                Thread.Sleep(once ? 3000 : 300);
            }
            // tried again for half a minute: another program (an antivirus) can hold one of the exes just now
            string why = null, full = null;
            for (int i = 0; i < 10 && Go(); i++)
            {
                // under the lock: an Exit comes before this start (nothing starts) or after it (its stop finds the engine)
                try { lock (gate) { if (!Mine()) break; full = why = Start(); } }
                catch (Exception ex) { full = ex.Message; why = Reason(ex); }
                // (the engine is started by now: a window that cannot say so is no reason that it did not)
                if (why == null) try { starting?.Invoke(); } catch (Exception ex) { Program.Log("engine start: " + ex.Message); }
                Thread.Sleep(3000);
                if (EngineProcessRunning()) return Go() ? null : NotWanted;
                if (why == null) full = why = "it ended at once";
            }
            if (why == null || !Go()) return NotWanted;
            Program.Log("the engine did not start: " + full);
            return why.TrimEnd('.');
        }

        // The engine undoes its changes and stops. The request is what `paceline.exe stop` writes (src/main.rs): stop-asked
        // first, then stop. Written by this app itself, not by that program: a program that a busy PC starts seconds late
        // would stop the session after the next one. Only when an engine of THIS install runs or answers (the starter
        // counts: a stop while the chain starts or the launcher waits to restart is a stop of that session, and its next
        // engine obeys it); another folder's engine never gets it. With none, nothing is written; a stop file written before a
        // session started is dropped by it (engine::stop_is_stale). False when nothing was stopped.
        public static bool Stop()
        {
            if (!OursUp()) return false;
            Directory.CreateDirectory(Path.GetDirectoryName(StateFile("stop")));
            // the file can be held for a moment by another program (an antivirus)
            static bool Put(string name, string text, double secs)
            {
                for (var t = Stopwatch.StartNew(); ; Thread.Sleep(50))
                {
                    try { File.WriteAllText(StateFile(name), text); return true; }
                    catch (Exception ex) { if (t.Elapsed.TotalSeconds >= secs) { Program.Log("stop: " + ex.Message); return false; } }
                }
            }
            string mark = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() + " " + Environment.ProcessId;
            bool said = Put("stop-asked", mark, 0);
            bool ok = Put("stop", "stop", 5);
            if (!said) Put("stop-asked", mark, 3);
            return ok;
        }
    }
}
// The engine side: its local HTTP view (src/web.rs routes), starting it and asking it to stop.
// Install layout: PacelineApp.exe next to paceline.exe and paceline-engine.exe; the root is that folder
// (or PACELINE_ROOT, as util::install_root reads it).
using System;
using System.Diagnostics;
using System.IO;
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
        // path cannot be read (an elevated engine read from a normal app) counts, so the app never starts a second one.
        public static bool EngineProcessRunning()
        {
            string dir = Path.GetFullPath(AppContext.BaseDirectory).TrimEnd('\\') + "\\";
            bool any = false;
            foreach (var p in Process.GetProcessesByName("paceline-engine"))
            {
                using (p)
                {
                    try
                    {
                        var path = p.MainModule?.FileName;
                        if (path == null || path.StartsWith(dir, StringComparison.OrdinalIgnoreCase)) any = true;
                    }
                    catch { any = true; }
                }
            }
            return any;
        }

        public static async Task<bool> Answers()
        {
            try { await Status(); return true; } catch { return false; }
        }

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
        static string answered = "";
        static bool unread;   // the mark could not be read when the engine was wanted: the first one read after that is the old one
        static int round, done;   // the newest start, and the newest one that has ended
        static string doneWhy;
        static bool ended;    // this app exits: nothing starts any more
        static readonly object gate = new();
        // the engine is wanted from now on (this app's start, or an On): every stop asked before this is done with
        public static void Want() { lock (gate) { var m = StopMark(); unread = m == null; if (m != null) answered = m; } }
        static bool StopAsked()
        {
            lock (gate)
            {
                if (StopMark() is not string m) return false;
                if (unread) { unread = false; answered = m; }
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
            finally { lock (gate) { if (mine == round) { done = mine; doneWhy = why; Monitor.PulseAll(gate); } } }
            lock (gate)
            {
                while (mine != round && done != round && !ended) Monitor.Wait(gate, 500);
                return ended ? NotWanted : mine == round ? why : doneWhy;
            }
        }
        static string Run(int mine, Func<bool> wanted, Action starting)
        {
            bool Mine() { lock (gate) return mine == round && !ended; }
            bool Go() => Mine() && wanted() && !StopAsked();
            // an engine that is there already: it stays (it answers twice, 3 s apart, with no stop open), or it is still
            // ending after an Exit or Off just before (undo, then its launcher): wait until it is gone. One that runs and
            // never answers (its port is taken) is left alone after a minute
            bool once = false;
            var t = Stopwatch.StartNew();
            while (Go())
            {
                // (an answer without a process of this install is another folder's engine: it never takes this folder's stop)
                bool up = Answers().GetAwaiter().GetResult(), ours = EngineProcessRunning(), stopping = ours && Stopping();
                if (!up && !ours) break;
                if (!stopping && (up && once || t.Elapsed.TotalSeconds > 60)) return null;
                once = up && !stopping;
                Thread.Sleep(once ? 3000 : 300);
            }
            // tried again for half a minute: another program (an antivirus) can hold one of the exes just now
            string why = null, full = null;
            for (int i = 0; i < 10 && Go(); i++)
            {
                // under the lock: an Exit comes before this start (nothing starts) or after it (its stop finds the engine)
                try { lock (gate) { if (!Mine()) break; full = why = Start(); } }
                catch (Exception ex)
                {
                    full = ex.Message;
                    // Windows' own sentence, without the two paths .NET puts before it: a tray message is short
                    why = ex is System.ComponentModel.Win32Exception w ? new System.ComponentModel.Win32Exception(w.NativeErrorCode).Message : ex.Message;
                }
                if (why == null) starting?.Invoke();
                Thread.Sleep(3000);
                if (EngineProcessRunning()) return Go() ? null : NotWanted;
                if (why == null) full = why = "it ended at once";
            }
            if (why == null || !Go()) return NotWanted;
            Program.Log("the engine did not start: " + full);
            return why.TrimEnd('.');
        }

        // `paceline.exe stop`: the engine undoes its changes and stops (it writes <root>\state\stop). Only when an engine
        // of this install answers or runs (the starter counts: a stop while the chain starts or the launcher waits to
        // restart is a stop of that session, and its next engine obeys it). With none, nothing is written; a stop file
        // written before a session started is dropped by it (engine::stop_is_stale). False when nothing was stopped.
        public static bool Stop()
        {
            if (!Answers().GetAwaiter().GetResult() && !EngineProcessRunning()) return false;
            var exe = Exe("paceline.exe");
            if (!File.Exists(exe)) return false;
            var psi = new ProcessStartInfo(exe, "stop") { UseShellExecute = false, CreateNoWindow = true, WorkingDirectory = AppContext.BaseDirectory };
            using var p = Process.Start(psi);
            p?.WaitForExit(5000);
            return true;
        }
    }
}
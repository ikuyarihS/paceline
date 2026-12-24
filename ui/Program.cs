// PacelineApp: Paceline's desktop app (window and tray). The Rust engine does the work; this app shows its data
// (http://127.0.0.1:<view.port>/api/status), sends its buttons to it, and starts it when it is not running.
//
// PacelineApp.exe            the window (and the tray icon); starts the engine if it is not running
// PacelineApp.exe --tray     tray icon only, no window (the Start with Windows entry: src/startup.rs)
// PacelineApp.exe ... --after <pid>   started by an updated copy of this app: waits for <pid> to quit first
// PacelineApp.exe --switch on|off   Paceline on or off without a window (PacelineSwitch.cs; off undoes every change)
// PacelineApp.exe --sample-procs <file> [--secs N]   what uses the CPU, as JSON (ProcSampler.cs)
// PacelineApp.exe --rule always|never|remove <exe>   a process row's rule action without a window (Rules.cs)
// PacelineApp.exe --render <dir> [--fixture <status.json>]
//                            the window drawn offscreen (never shown) from a saved /api/status reply, light and dark,
//                            at its normal width and a narrow width, at 100% and 150%: one PNG per view into <dir>;
//                            --fixture live reads the running engine instead (no fixture: the not-running view)
using System;
using System.IO;
using System.Linq;
using System.Threading;

namespace PacelineApp
{
    public static class Program
    {
        [STAThread]
        public static int Main(string[] args)
        {
            try { return Run(args); }
            catch (Exception ex)
            {
                Console.Error.WriteLine("error: " + ex.Message);
                // a window program has no console: without this line a failed start left nothing at all behind
                if (step.Length > 0) Log($"start failed at \"{step}\": {ex}");
                return 1;
            }
        }
        // the start step that runs now, one log line each: when the window vanishes again, the last line names where
        static string step = "";
        static void Step(string s) { step = s; Log("start: " + s); }

        static string Arg(string[] a, string name)
        {
            int i = Array.IndexOf(a, name);
            return i >= 0 && i + 1 < a.Length ? a[i + 1] : null;
        }

        static int Run(string[] args)
        {
            // --after <pid>: started by an updated copy of this app (Updates.Relaunch); wait for that one to quit first
            int ai = Array.IndexOf(args, "--after");
            if (ai >= 0)
            {
                if (ai + 1 < args.Length && int.TryParse(args[ai + 1], out int pid))
                    try { using var old = System.Diagnostics.Process.GetProcessById(pid); old.WaitForExit(20000); } catch { }
                args = args.Where((_, i) => i != ai && i != ai + 1).ToArray();
            }
            string mode = args.Length > 0 ? args[0] : "";
            if (mode == "--render")
            {
                string dir = Arg(args, "--render");
                if (string.IsNullOrEmpty(dir)) { Console.Error.WriteLine("usage: PacelineApp.exe --render <dir> [--fixture <status.json>]"); return 2; }
                NewApp();
                return MainWindow.RenderAll(Path.GetFullPath(dir), Arg(args, "--fixture"));
            }
            // the on/off switch without a window (the same path as the header switch): exit 0 when done
            if (mode == "--switch")
            {
                string v = Arg(args, "--switch");
                if (v != "on" && v != "off") { Console.Error.WriteLine("usage: PacelineApp.exe --switch on|off"); return 2; }
                var r = v == "on" ? PacelineSwitch.TurnOn() : PacelineSwitch.TurnOff();
                Console.WriteLine(r.Say);
                return r.Ok ? 0 : 1;
            }
            // a row action without a window: the same Rules calls as the Always prioritize, Never touch and Remove rule
            // buttons (Rules.cs: paceline.exe writes through the validated config apply path); exit 0 when saved
            if (mode == "--rule")
            {
                string verb = Arg(args, "--rule"), exe = args.Length > 2 ? args[2] : null;
                if (verb != "always" && verb != "never" && verb != "remove" || string.IsNullOrEmpty(exe)) { Console.Error.WriteLine("usage: PacelineApp.exe --rule always|never|remove <exe>"); return 2; }
                var r = verb == "always" ? Rules.Always(exe) : verb == "never" ? Rules.Never(exe) : Rules.Remove(exe);
                Console.WriteLine(r.Message);
                return r.Ok ? 0 : 1;
            }
            if (mode == "--sample-procs")
            {
                string file = Arg(args, "--sample-procs");
                if (string.IsNullOrEmpty(file) || !double.TryParse(Arg(args, "--secs") ?? "2", System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var secs) || secs <= 0) { Console.Error.WriteLine("usage: PacelineApp.exe --sample-procs <file> [--secs N]"); return 2; }
                return ProcSampler.Cli(Path.GetFullPath(file), secs);
            }
            bool tray = string.Equals(mode, "--tray", StringComparison.OrdinalIgnoreCase);
            if (mode.Length > 0 && !tray) { Console.Error.WriteLine("unknown option " + mode + ": usage PacelineApp.exe [--tray] | --switch on|off | --rule always|never|remove <exe> | --sample-procs <file> [--secs N] | --render <dir> [--fixture <json>]"); return 2; }
            // one app per install folder (a dev build or the sign-in probe's scratch install is another folder)
            string id = InstanceId();
            using (var mutex = new Mutex(true, @"Local\PacelineApp" + id, out bool first))
            using (var show = new EventWaitHandle(false, EventResetMode.AutoReset, @"Local\PacelineApp" + id + ".Show"))
            {
                // a second launch asks the running copy to show its window, then exits (one tray icon only). A copy that is
                // exiting (its stop is not done yet) shows nothing any more: this launch waits until it is gone, then starts
                if (!first)
                {
                    if (!tray) show.Set();
                    if (!Exiting(TimeSpan.FromMilliseconds(500))) return 0;
                    bool mine;
                    try { mine = mutex.WaitOne(TimeSpan.FromMinutes(2)); } catch (AbandonedMutexException) { mine = true; }
                    if (!mine)
                    {
                        const string stuck = "Paceline is still closing, so it was not started again. If this stays, end PacelineApp.exe in Task Manager and open Paceline again.";
                        Log(stuck);
                        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable("PACELINE_INSTANCE"))) System.Windows.MessageBox.Show(stuck, "Paceline");
                        return 1;
                    }
                    show.Reset();
                }
                Step($"version {Updates.AppVersion}{(tray ? ", to the tray" : "")}, looking for an update to finish");
                // a stop asked from here on is one of this app's time (Engine.Ensure)
                Engine.Want();
                // updates: the install folder follows the current version (an update applied or a rollback while this
                // app was closed); a new PacelineApp.exe starts in this one's place (Updates.cs)
                // (only when this app's version is not the current one: a copy put in by hand at the same version stays)
                Updates.CleanOld();
                Updates.Adopt();
                if (Updates.AdoptError == null && (Updates.Switched() || Updates.SyncLeft) && Updates.SyncInstall().Any(n => n.Equals("PacelineApp.exe", StringComparison.OrdinalIgnoreCase))) { Updates.Relaunch(tray); return 0; }
                // Start with Windows: an "on" choice puts a missing Run value back (ui/Startup.cs)
                // the sign-in check (ui/SigninCheck.cs): was this start the Run value's own, at sign-in? One log line if not
                bool swOn = false;
                try { swOn = Startup.Choice() ?? Startup.IsInstall; } catch { }
                SigninCheck.Run(swOn, tray);
                try { var did = Startup.Heal(); if (did != null) Log("start with windows: " + did); } catch (Exception ex) { Log("start with windows: " + ex.Message); }
                Step("signal bus");
                // the hub's bus first, so the plugins it starts can publish at once
                Bus.Instance.Start(Bus.ReadPort());
                if (!Bus.Instance.Running) Log("bus not started on 127.0.0.1:" + Bus.ReadPort() + ": " + Bus.Instance.Error);
                Step("window and tray icon");
                var app = NewApp();
                app.DispatcherUnhandledException += (s, e) => Log("the window stopped: " + e.Exception);
                var w = new MainWindow(false);
                if (!tray) w.Show();
                Step("engine and plugins");
                // the Process plugin (the engine) unless it is turned off, then the adapters
                // Paceline switched off (data/app.json, PacelineSwitch.cs): stays off, Start with Windows included
                if (PacelineSwitch.EngineWanted()) w.StartEngineIfNeeded();
                Plugins.EnsureAll();
                var listen = new Thread(() =>
                {
                    while (show.WaitOne())
                    {
                        if (w.Dispatcher.HasShutdownStarted) break;
                        w.Dispatcher.BeginInvoke(new Action(w.ShowFromTray));
                    }
                }) { IsBackground = true, Name = "show-signal" };
                listen.Start();
                Step("done");
                return app.Run();
            }
        }

        // set from this copy's Exit until its process ends
        static EventWaitHandle exiting;
        internal static void MarkExiting() => exiting = new EventWaitHandle(true, EventResetMode.ManualReset, @"Local\PacelineApp" + InstanceId() + ".Exiting");
        static bool Exiting(TimeSpan within)
        {
            for (var t = System.Diagnostics.Stopwatch.StartNew(); ; Thread.Sleep(50))
            {
                if (EventWaitHandle.TryOpenExisting(@"Local\PacelineApp" + InstanceId() + ".Exiting", out var e)) { e.Dispose(); return true; }
                if (t.Elapsed >= within) return false;
            }
        }
        // every folder has its own name: a hash of its path
        static string InstanceId()
        {
            string dir = Path.GetFullPath(AppContext.BaseDirectory).TrimEnd('\\').ToLowerInvariant();
            var h = System.Security.Cryptography.SHA256.HashData(System.Text.Encoding.UTF8.GetBytes(dir));
            return "-" + Convert.ToHexString(h, 0, 6);
        }
        // one line per event in <root>\data\app.log (Start with Windows heal, the sign-in check, plugin starts)
        internal static void Log(string line)
        {
            try
            {
                var p = Path.Combine(Engine.Root, "data", "app.log");
                Directory.CreateDirectory(Path.GetDirectoryName(p));
                File.AppendAllText(p, DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss") + " " + line + Environment.NewLine);
            }
            catch { }
        }

        static System.Windows.Application NewApp()
        {
            var app = new System.Windows.Application { ShutdownMode = System.Windows.ShutdownMode.OnExplicitShutdown };
#pragma warning disable WPF0001
            app.ThemeMode = System.Windows.ThemeMode.System;
#pragma warning restore WPF0001
            return app;
        }
    }
}
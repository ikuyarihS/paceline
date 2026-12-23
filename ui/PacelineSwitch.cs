// Paceline on/off. One switch in the window header and in the
// tray menu. Off = the engine undoes every change it made and stops, the same request as `paceline.exe stop`
// (Engine.Stop); the app stays in the tray and keeps showing status from the files on disk. On = the engine starts again
// through the `paceline-engine.exe run` path (Engine.Ensure). The choice is kept in <root>\data\app.json "pacelineOn"
// (on when not stored, next to Startup.cs's "startWithWindows"), so an app start with Off saved, Start with Windows
// included, starts in Off (Program.cs). Exit stays separate: it stops the engine and closes the app.
// PacelineApp.exe --switch on|off runs the same path without a window (probes/s11-on-off-switch.ps1).
using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text.Json.Nodes;
using System.Threading;

namespace PacelineApp
{
    internal static class PacelineSwitch
    {
        static string ChoicePath => Path.Combine(Engine.Root, "data", "app.json");
        static readonly object gate = new();

        // a file another writer holds is retried (AppJson.Read); still unreadable = the last answer, so an Off is never
        // read as "no choice" (on)
        static bool? lastOn;
        public static bool IsOn()
        {
            var o = AppJson.Read();
            if (o == null) return lastOn ?? true;
            bool on = !(o["pacelineOn"] is JsonValue v && v.TryGetValue<bool>(out var b)) || b;
            lastOn = on;
            return on;
        }

        // keeps every other key of app.json (Startup.cs writes "startWithWindows" into the same file)
        public static void Save(bool on)
        {
            lock (gate) AppJson.Set("pacelineOn", on);
        }

        // both switches: Paceline itself, and the Process plugin (the engine)
        public static bool EngineWanted()
        {
            var proc = Plugins.All.FirstOrDefault(p => p.Kind == "engine");
            return IsOn() && (proc == null || Plugins.IsOn(proc));
        }

        // Off: store the choice first (no app start brings it back), then the engine's own stop undoes every change
        public static (bool Ok, string Say) TurnOff()
        {
            Save(false);
            bool was = Engine.OursUp();
            if (was) Engine.Stop();
            var t = Stopwatch.StartNew();
            while (was && t.Elapsed.TotalSeconds < 30 && Engine.OursUp()) Thread.Sleep(300);
            // the Process plugin (the engine) shows Off on the Plugins page too; On switches it back on
            var proc = Plugins.All.FirstOrDefault(p => p.Kind == "engine");
            bool still = Engine.OursUp();
            if (proc != null && Plugins.IsOn(proc) && !still) Plugins.SetOn(proc, false);
            // another folder's engine is not ours to stop, and it goes on: the one on our port, or one beside it
            string other = still ? null : Engine.Asked() is (true, string o) ? o : Engine.OtherRunning();
            if (other != null)
                return (true, "Paceline in this folder is off" + (was ? " and its changes are undone" : "") + ", but " + Engine.OtherWords(other) + " still runs and can change things. Turn it off there.");
            if (!was) return (true, "Paceline is off: nothing is being changed.");
            return still
                ? (false, "Paceline is turning off: it is still undoing its changes. This window shows when it is done.")
                : (true, "Paceline is off: every change it made is undone and nothing is being changed.");
        }

        // On: store the choice, switch the Process plugin back on when it was off, start the engine
        public static (bool Ok, string Say) TurnOn()
        {
            Save(true);
            // a stop still running (Off just before) is waited for (Engine.Ensure), so On never meets an engine that is ending
            var proc = Plugins.All.FirstOrDefault(p => p.Kind == "engine");
            string why;
            if (proc != null && !Plugins.IsOn(proc)) why = Plugins.SetOn(proc, true);
            else { Engine.Want(); why = Engine.Ensure(EngineWanted); }
            if (why == null && Engine.Asked() is (true, string other))
                return (true, "Paceline is on, but " + Engine.OtherWords(other) + " uses the same port, so this window cannot show its data. Turn that one off, or give one of them another view port.");
            if (why == null && Engine.OtherRunning() is string beside)
                return (true, "Paceline is on, but " + Engine.OtherWords(beside) + " runs too, and both can change the same programs. Turn that one off.");
            if (why == null) return (true, "Paceline is on: it watches your PC and acts again. Data shows here in a few seconds.");
            return (false, "Could not turn Paceline on: " + why + ".");
        }

    }
}
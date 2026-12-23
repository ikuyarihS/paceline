// Start with Windows, owned by the app (the hub): one value "Paceline" in the user's Run key, the same way auto-fan-curve
// does it. No scheduled task. The owner's choice is kept in <root>\data\app.json ("startWithWindows"); with no choice
// stored, an install (paceline.exe and paceline-engine.exe next to this exe) counts as on. At every app start (not
// --render) an "on" choice writes the value when it is missing or is this install's old engine-starter form, so an
// install that never wrote it, or a value removed by something else, starts at the next sign-in. A value that starts
// another folder (another install, a dev build) is never overwritten or removed. Off removes only this install's value.
// PACELINE_RUN_KEY (an HKCU\ path) replaces the Run key for the sign-in probe (probes/s7-signin-run-value.ps1);
// src/startup.rs reads the same variable.
// turning it on also marks the value enabled in Explorer's StartupApproved\Run ("Paceline" =
// REG_BINARY 02 + 11 zero bytes, as Task Manager writes it; a 03 the owner set in Task Manager goes back to 02 when
// the owner turns it on here); off removes that entry with this install's value. Heal (every start) writes 02 only
// when there is no entry, so a Task Manager "disabled" stays until the owner turns it on in Paceline. Other values
// are never touched. PACELINE_APPROVED_KEY replaces that key; a test Run key without one uses "<run key>Approved".
using System;
using System.IO;
using System.Text.Json.Nodes;
using Microsoft.Win32;

namespace PacelineApp
{
    internal static class Startup
    {
        public const string Value = "Paceline";
        const string DefaultKey = @"Software\Microsoft\Windows\CurrentVersion\Run";

        static string KeyPath
        {
            get
            {
                var k = Environment.GetEnvironmentVariable("PACELINE_RUN_KEY");
                return !string.IsNullOrEmpty(k) && k.StartsWith(@"HKCU\", StringComparison.OrdinalIgnoreCase) ? k.Substring(5) : DefaultKey;
            }
        }
        const string DefaultApprovedKey = @"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
        // the enabled approval as Task Manager writes it
        static readonly byte[] ApprovedOn = { 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0 };
        static string ApprovedKeyPath
        {
            get
            {
                var k = Environment.GetEnvironmentVariable("PACELINE_APPROVED_KEY");
                if (!string.IsNullOrEmpty(k) && k.StartsWith(@"HKCU\", StringComparison.OrdinalIgnoreCase)) return k.Substring(5);
                return KeyPath == DefaultKey ? DefaultApprovedKey : KeyPath + "Approved";
            }
        }
        // Paceline's approval bytes, null when there is no entry
        public static byte[] Approval()
        {
            using var k = Registry.CurrentUser.OpenSubKey(ApprovedKeyPath);
            return k?.GetValue(Value) as byte[];
        }
        static void Approve()
        {
            using var k = Registry.CurrentUser.CreateSubKey(ApprovedKeyPath);
            k.SetValue(Value, ApprovedOn, RegistryValueKind.Binary);
        }
        static void Unapprove()
        {
            using var k = Registry.CurrentUser.OpenSubKey(ApprovedKeyPath, true);
            if (k?.GetValue(Value) != null) k.DeleteValue(Value, false);
        }
        static string AppExe => Path.Combine(AppContext.BaseDirectory, "PacelineApp.exe");
        static string Dir => Path.GetFullPath(AppContext.BaseDirectory).TrimEnd('\\') + "\\";
        public static string Command => "\"" + AppExe + "\" --tray";
        static string ChoicePath => Path.Combine(Engine.Root, "data", "app.json");
        public static bool IsInstall => File.Exists(Path.Combine(Dir, "paceline.exe")) && File.Exists(Path.Combine(Dir, "paceline-engine.exe"));

        public static string Current()
        {
            using var k = Registry.CurrentUser.OpenSubKey(KeyPath);
            return k?.GetValue(Value) as string;
        }
        // the value starts this folder's app or engine starter (quoted or not, any case)
        public static bool Owns(string cur, string dir)
        {
            if (string.IsNullOrWhiteSpace(cur)) return false;
            var c = cur.Trim().TrimStart('"');
            return c.StartsWith(dir + "PacelineApp.exe", StringComparison.OrdinalIgnoreCase) || c.StartsWith(dir + "paceline-engine.exe", StringComparison.OrdinalIgnoreCase);
        }
        public static bool IsOn() => Owns(Current(), Dir);

        // the stored choice; null when the owner never chose
        // (a file another writer holds is retried; still unreadable = the last answer, never "no choice")
        static bool? lastChoice;
        public static bool? Choice()
        {
            var o = AppJson.Read();
            if (o == null) return lastChoice;
            lastChoice = o["startWithWindows"] is JsonValue v && v.TryGetValue<bool>(out var b) ? b : null;
            return lastChoice;
        }
        static void SaveChoice(bool on) => AppJson.Set("startWithWindows", on);

        // the toggle: stores the choice, writes or removes this install's value; returns the state now
        public static bool Set(bool on)
        {
            SaveChoice(on);
            using var k = Registry.CurrentUser.CreateSubKey(KeyPath);
            if (on)
            {
                var cur = k.GetValue(Value) as string;
                if (cur == null || Owns(cur, Dir)) { k.SetValue(Value, Command, RegistryValueKind.String); Approve(); }
            }
            else
            {
                // the approval goes with this install's value (or when no value is left); another folder's stays
                var cur = k.GetValue(Value);
                if (cur == null) Unapprove();
                else if (Owns(cur as string, Dir)) { k.DeleteValue(Value, false); Unapprove(); }
            }
            return IsOn();
        }

        // at app start: an "on" choice (or no choice, in an install) makes sure the value is there. Returns what it did
        // (for the log line), null when nothing was needed.
        public static string Heal()
        {
            bool on = Choice() ?? IsInstall;
            if (!on) return null;
            using var k = Registry.CurrentUser.CreateSubKey(KeyPath);
            var cur = k.GetValue(Value) as string;
            if (cur != null && !Owns(cur, Dir)) return "left alone: the Run value starts another folder (" + cur + ")";
            string did = null;
            if (!string.Equals(cur, Command, StringComparison.OrdinalIgnoreCase))
            {
                k.SetValue(Value, Command, RegistryValueKind.String);
                did = cur == null ? "written (it was missing)" : "pointed at the app (it started the engine starter)";
            }
            // no approval entry (the 2026-12-20 state): mark it enabled. A 03 (disabled in Task Manager) is the owner's
            // choice there: left as it is, said in the log
            var ap = Approval();
            string ad = ap == null ? "startup approval written (enabled; there was no entry)"
                : ap.Length > 0 && (ap[0] & 1) == 1 ? "disabled in Task Manager (StartupApproved " + ap[0].ToString("X2") + "): left as it is; turn it on in Paceline to enable it" : null;
            if (ap == null) Approve();
            return did == null ? ad : ad == null ? did : did + "; " + ad;
        }
    }
}
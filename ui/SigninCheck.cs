// Sign-in check: the cause of the 2026-12-20 miss (the Run value was there and explorer did not start
// Paceline) is not proven, so every app start checks itself once: when Start with Windows is on and this start was not
// the Run value's own start (PacelineApp.exe --tray, explorer.exe as the parent, within 10 min of sign-in), one line
// goes to <root>\data\app.log saying so. No popup. PACELINE_SIGNIN_AT (a local time) replaces the session's sign-in
// time for the sign-in probe (probes/s7-signin-run-value.ps1).
using System;
using System.Diagnostics;
using System.Globalization;
using System.Runtime.InteropServices;

namespace PacelineApp
{
    internal static class SigninCheck
    {
        public static readonly TimeSpan Window = TimeSpan.FromMinutes(10);

        // null when nothing is to be said; else the one app.log line
        public static string Verdict(bool on, bool tray, string parent, DateTime? signin, DateTime started)
        {
            if (!on) return null;
            bool fromExplorer = string.Equals(parent, "explorer", StringComparison.OrdinalIgnoreCase);
            bool soon = signin.HasValue && started >= signin.Value.AddMinutes(-1) && started - signin.Value <= Window;
            if (tray && fromExplorer && soon) return null;
            var why = !tray ? "it was opened without --tray" : !fromExplorer ? "its parent is " + (parent ?? "unknown") + ", not explorer.exe"
                : !signin.HasValue ? "the sign-in time is unknown" : "it started " + Format(started - signin.Value) + " after sign-in";
            return "sign-in check: Start with Windows is on, but this start was not from the Run value within 10 min of sign-in (" + why
                + "; sign-in " + (signin.HasValue ? signin.Value.ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture) : "unknown")
                + ", started " + started.ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture) + "). Shell-Core/Operational event 9707 after the next sign-in should list PacelineApp.exe";
        }
        static string Format(TimeSpan t) => t.TotalHours >= 1 ? $"{(int)t.TotalHours}h{t.Minutes:00}m" : t.TotalMinutes >= 1 ? $"{(int)t.TotalMinutes}m{t.Seconds:00}s" : $"{Math.Max(0, (int)t.TotalSeconds)}s";

        // runs once per app start (Program.Run); never throws
        public static void Run(bool on, bool tray)
        {
            try
            {
                var me = Process.GetCurrentProcess();
                var line = Verdict(on, tray, ParentName(me), SigninTime(), me.StartTime);
                if (line != null) Program.Log(line);
            }
            catch (Exception ex) { Program.Log("sign-in check: " + ex.Message); }
        }

        // the session's sign-in time (WTSSessionInfo LogonTime), or PACELINE_SIGNIN_AT for the probe
        public static DateTime? SigninTime()
        {
            var o = Environment.GetEnvironmentVariable("PACELINE_SIGNIN_AT");
            if (!string.IsNullOrEmpty(o)) return DateTime.TryParse(o, CultureInfo.InvariantCulture, DateTimeStyles.AssumeLocal, out var t) ? t : null;
            if (!WTSQuerySessionInformationW(IntPtr.Zero, -1, 24, out var buf, out _) || buf == IntPtr.Zero) return null;
            try
            {
                var info = Marshal.PtrToStructure<WTSINFOW>(buf);
                return info.LogonTime > 0 ? DateTime.FromFileTimeUtc(info.LogonTime).ToLocalTime() : null;
            }
            finally { WTSFreeMemory(buf); }
        }

        // the parent's image name (no extension); null when it is gone or its pid was reused after this start
        static string ParentName(Process me)
        {
            var pbi = new PROCESS_BASIC_INFORMATION();
            if (NtQueryInformationProcess(me.Handle, 0, ref pbi, Marshal.SizeOf<PROCESS_BASIC_INFORMATION>(), out _) != 0) return null;
            try
            {
                using var p = Process.GetProcessById((int)pbi.InheritedFromUniqueProcessId);
                return p.StartTime <= me.StartTime ? p.ProcessName : null;
            }
            catch { return null; }
        }

#pragma warning disable 0649, 0169
        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        struct WTSINFOW
        {
            public int State, SessionId, IncomingBytes, OutgoingBytes, IncomingFrames, OutgoingFrames, IncomingCompressedBytes, OutgoingCompressedBytes;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string WinStationName;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 17)] public string Domain;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 21)] public string UserName;
            public long ConnectTime, DisconnectTime, LastInputTime, LogonTime, CurrentTime;
        }
        [StructLayout(LayoutKind.Sequential)]
        struct PROCESS_BASIC_INFORMATION
        {
            public IntPtr ExitStatus, PebBaseAddress, AffinityMask, BasePriority, UniqueProcessId, InheritedFromUniqueProcessId;
        }
#pragma warning restore 0649, 0169
        [DllImport("wtsapi32.dll", SetLastError = true)] static extern bool WTSQuerySessionInformationW(IntPtr server, int session, int infoClass, out IntPtr buffer, out int bytes);
        [DllImport("wtsapi32.dll")] static extern void WTSFreeMemory(IntPtr memory);
        [DllImport("ntdll.dll")] static extern int NtQueryInformationProcess(IntPtr process, int infoClass, ref PROCESS_BASIC_INFORMATION info, int size, out int returned);
    }
}
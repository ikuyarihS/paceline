// What uses the CPU right now.
// Two snapshots of every process through NtQuerySystemInformation
// (SystemProcessInformation: CPU times, base priority and private memory of every process, protected and system ones
// included, with no per-process handle that could fail), the machine's busy share from GetSystemTimes (100 - idle, the
// same as \Processor(_Total)\% Idle Time) and each core's from SystemProcessorPerformanceInformation. Processes are
// grouped by exe name with their count; whatever ran but is not in both snapshots (short-lived compilers, a process that
// ended) is the "Short-lived and ended" row, so the rows add up to the total. A path ("from where") is read with
// query-only rights; Windows hides it for protected processes.
// PacelineApp.exe --sample-procs <file> [--secs N] writes one result as JSON (the probe s12-cpu-breakdown.ps1, fixtures).
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json.Nodes;
using System.Threading;

namespace PacelineApp
{
    internal sealed class ProcGroup
    {
        public string Name, Path, Priority, Cat, PathWhy; public int Count; public double Cores, RamMb;
    }
    internal sealed class ProcResult
    {
        public double Ts, Secs, TotalPct; public int Cores; public double[] CorePct = Array.Empty<double>();
        public List<ProcGroup> Groups = new(); public double OtherCores;
        public double TotalCores => TotalPct * Cores / 100;

        public JsonObject ToJson() => new()
        {
            ["ts"] = Ts, ["secs"] = Math.Round(Secs, 3), ["total_pct"] = Math.Round(TotalPct, 2), ["cores"] = Cores,
            ["core_pct"] = new JsonArray(CorePct.Select(c => (JsonNode)Math.Round(c, 1)).ToArray()),
            ["other_cores"] = Math.Round(OtherCores, 3),
            ["groups"] = new JsonArray(Groups.Select(g => (JsonNode)new JsonObject { ["name"] = g.Name, ["path"] = g.Path, ["path_why"] = g.PathWhy, ["priority"] = g.Priority, ["cat"] = g.Cat, ["count"] = g.Count, ["cores"] = Math.Round(g.Cores, 3), ["ram_mb"] = Math.Round(g.RamMb, 1) }).ToArray()),
        };
        static double D(JsonNode n) => n is JsonValue v && v.TryGetValue<double>(out var x) ? x : 0;
        public static ProcResult FromJson(JsonObject o) => o == null ? null : new ProcResult
        {
            Ts = D(o["ts"]), Secs = D(o["secs"]), TotalPct = D(o["total_pct"]), Cores = (int)D(o["cores"]), OtherCores = D(o["other_cores"]),
            CorePct = (o["core_pct"] as JsonArray ?? new JsonArray()).Select(D).ToArray(),
            Groups = (o["groups"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().Select(g => new ProcGroup { Name = (string)g["name"], Path = (string)g["path"], PathWhy = (string)g["path_why"], Priority = (string)g["priority"], Cat = (string)g["cat"] ?? "apps", Count = (int)D(g["count"]), Cores = D(g["cores"]), RamMb = D(g["ram_mb"]) }).ToList(),
        };
    }

    internal static class ProcSampler
    {
        [DllImport("ntdll.dll")] static extern int NtQuerySystemInformation(int cls, IntPtr buf, int len, out int ret);
        [DllImport("kernel32.dll")] static extern bool GetSystemTimes(out long idle, out long kernel, out long user);
        [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
        [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern bool QueryFullProcessImageNameW(IntPtr h, uint flags, StringBuilder name, ref uint size);

        sealed class P { public uint Pid; public long Create, Cpu; public string Name; public int Base; public double RamMb; }
        sealed class Snap { public long Wall, Idle, Busy; public long[] CoreIdle, CoreTotal; public Dictionary<(uint, long), P> Procs; }
        static Snap prev;
        static readonly Dictionary<(uint, long), string> paths = new();

        static Snap Take()
        {
            var s = new Snap { Wall = DateTime.UtcNow.Ticks, Procs = new() };
            GetSystemTimes(out var idle, out var kern, out var user);
            s.Idle = idle; s.Busy = kern + user - idle;
            int n = Environment.ProcessorCount, sz = 48 * n;
            IntPtr cb = Marshal.AllocHGlobal(sz);
            try
            {
                s.CoreIdle = new long[n]; s.CoreTotal = new long[n];
                if (NtQuerySystemInformation(8, cb, sz, out _) == 0)
                    for (int i = 0; i < n; i++) { long ci = Marshal.ReadInt64(cb, i * 48), ck = Marshal.ReadInt64(cb, i * 48 + 8), cu = Marshal.ReadInt64(cb, i * 48 + 16); s.CoreIdle[i] = ci; s.CoreTotal[i] = ck + cu; }
            }
            finally { Marshal.FreeHGlobal(cb); }
            int len = 1 << 20;
            for (int tries = 0; tries < 6; tries++)
            {
                IntPtr b = Marshal.AllocHGlobal(len);
                try
                {
                    int st = NtQuerySystemInformation(5, b, len, out int need);
                    if (st == unchecked((int)0xC0000004)) { len = Math.Max(len * 2, need + 65536); continue; }
                    if (st != 0) break;
                    int off = 0;
                    while (true)
                    {
                        IntPtr e = b + off;
                        uint pid = (uint)Marshal.ReadInt64(e, 80);
                        if (pid != 0)
                        {
                            ushort nl = (ushort)Marshal.ReadInt16(e, 56); IntPtr nb = Marshal.ReadIntPtr(e, 64);
                            string name = nb == IntPtr.Zero || nl == 0 ? (pid == 4 ? "System" : "pid " + pid) : Marshal.PtrToStringUni(nb, nl / 2);
                            var p = new P { Pid = pid, Create = Marshal.ReadInt64(e, 32), Cpu = Marshal.ReadInt64(e, 40) + Marshal.ReadInt64(e, 48), Name = name, Base = Marshal.ReadInt32(e, 72), RamMb = Marshal.ReadInt64(e, 8) / 1048576.0 };
                            s.Procs[(pid, p.Create)] = p;
                        }
                        int next = Marshal.ReadInt32(e, 0);
                        if (next == 0) break;
                        off += next;
                    }
                    break;
                }
                finally { Marshal.FreeHGlobal(b); }
            }
            return s;
        }

        // the exe path through QueryFullProcessImageName with limited rights (PROCESS_QUERY_LIMITED_INFORMATION, which
        // Windows grants even for most protected and elevated processes); on failure, the Windows error code
        static string PathOf(uint pid, long create) => PathOfErr(pid, create).Path;
        static readonly Dictionary<(uint, long), int> pathErr = new();
        static (string Path, int Err) PathOfErr(uint pid, long create)
        {
            lock (paths) if (paths.TryGetValue((pid, create), out var c)) return (c, pathErr.TryGetValue((pid, create), out var e0) ? e0 : 0);
            string r = null; int err = 0;
            IntPtr h = OpenProcess(0x1000, false, pid); // PROCESS_QUERY_LIMITED_INFORMATION
            if (h == IntPtr.Zero) err = Marshal.GetLastPInvokeError();
            else
            {
                try { var sb = new StringBuilder(1024); uint n = 1024; if (QueryFullProcessImageNameW(h, 0, sb, ref n)) r = sb.ToString(0, (int)n); else { err = Marshal.GetLastPInvokeError(); if (HandleProtected(h) is bool hp) lock (paths) handleProt[(pid, create)] = hp; } }
                finally { CloseHandle(h); }
            }
            lock (paths) { if (paths.Count > 4000) { paths.Clear(); pathErr.Clear(); handleProt.Clear(); } paths[(pid, create)] = r; if (r == null) pathErr[(pid, create)] = err; }
            return (r, err);
        }
        // why a program's path is unknown, in plain words (python.exe is no "protected process")
        // a protected process (Protected Process or Protected Process Light) refuses every outside look
        // whoever asks, administrator included. Whether a process is protected is asked of Windows where it answers:
        // 1. the process itself (NtQueryInformationProcess ProcessProtectionInformation), when Windows gives a handle;
        // 2. the services it hosts: a running service whose launch protection (QueryServiceConfig2
        //    SERVICE_CONFIG_LAUNCH_PROTECTED) is not none runs protected (Defender's MsMpEng.exe, NisSrv.exe,
        //    MpDefenderCoreService.exe, SecurityHealthService.exe, MsSense.exe, a protected svchost.exe, any other vendor's
        //    protected antimalware service), read with connect and query-config rights a standard user has;
        // 3. lsass.exe (LSA protection, not a service): Wininit's event 12 of this boot ("LSASS.exe was started as a
        //    protected process"), else the Lsa key's RunAsPPL or RunAsPPLBoot set to 1 or 2.
        // Only when none of these says protected, the fallback name list (core Windows processes that always run
        // protected and host no service, and Defender's names should the service manager not answer) decides.
        static readonly HashSet<string> ProtectedNames = new(StringComparer.OrdinalIgnoreCase) { "MsMpEng.exe", "NisSrv.exe", "MpDefenderCoreService.exe", "MsSense.exe", "SenseCE.exe", "SenseNdr.exe", "SgrmBroker.exe", "csrss.exe", "smss.exe", "services.exe", "wininit.exe", "LsaIso.exe", "Secure System", "Registry", "Memory Compression" };
        [DllImport("ntdll.dll")] static extern int NtQueryInformationProcess(IntPtr h, int cls, out byte info, int len, out int ret);
        [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern IntPtr OpenSCManagerW(string machine, string db, uint access);
        [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern bool EnumServicesStatusExW(IntPtr scm, int level, uint type, uint state, IntPtr buf, int size, out int needed, out int count, ref int resume, string group);
        [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern IntPtr OpenServiceW(IntPtr scm, string name, uint access);
        [DllImport("advapi32.dll", SetLastError = true)] static extern bool QueryServiceConfig2W(IntPtr svc, uint level, out uint info, int size, out int needed);
        [DllImport("advapi32.dll")] static extern bool CloseServiceHandle(IntPtr h);
        [StructLayout(LayoutKind.Sequential)] struct SvcProc { public IntPtr Name, Display; public uint Type, State, Controls, Exit, SvcExit, Check, Wait, Pid, Flags; }

        // 1: the protection Windows reports for an open handle (PS_PROTECTION, type in bits 0-2: 0 none, 1 light, 2 full); null = no answer
        static bool? HandleProtected(IntPtr h) => NtQueryInformationProcess(h, 61, out byte prot, 1, out _) == 0 ? (prot & 7) != 0 : null;
        static readonly Dictionary<(uint, long), bool> handleProt = new();

        // 2: pids of running services with launch protection; a service's launch protection is kept per name (it changes
        // only when the service is reinstalled); null = the service manager did not answer
        static readonly Dictionary<string, bool> svcLaunchProt = new(StringComparer.OrdinalIgnoreCase);
        internal static HashSet<uint> ProtectedServicePids()
        {
            IntPtr scm = OpenSCManagerW(null, null, 0x0001 | 0x0004); // SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE
            if (scm == IntPtr.Zero) return null;
            try
            {
                var pids = new HashSet<uint>(); int resume = 0, size = 64 * 1024, stride = Marshal.SizeOf<SvcProc>();
                for (int tries = 0; tries < 16; tries++)
                {
                    IntPtr buf = Marshal.AllocHGlobal(size);
                    try
                    {
                        // SC_ENUM_PROCESS_INFO, SERVICE_WIN32 (own and shared process), SERVICE_ACTIVE
                        bool ok = EnumServicesStatusExW(scm, 0, 0x30, 1, buf, size, out int need, out int count, ref resume, null);
                        int err = ok ? 0 : Marshal.GetLastPInvokeError();
                        if (!ok && err != 234) return null; // ERROR_MORE_DATA: the rest comes on the next call
                        for (int i = 0; i < count; i++)
                        {
                            var s = Marshal.PtrToStructure<SvcProc>(buf + i * stride);
                            if (s.Pid == 0 || s.Name == IntPtr.Zero) continue;
                            string name = Marshal.PtrToStringUni(s.Name);
                            bool prot;
                            lock (svcLaunchProt) if (!svcLaunchProt.TryGetValue(name, out prot)) { prot = LaunchProtected(scm, name); svcLaunchProt[name] = prot; }
                            if (prot) pids.Add(s.Pid);
                        }
                        if (ok) return pids;
                        if (count == 0) size = Math.Max(size * 2, need + 4096);
                    }
                    finally { Marshal.FreeHGlobal(buf); }
                }
                return pids;
            }
            finally { CloseServiceHandle(scm); }
        }
        static bool LaunchProtected(IntPtr scm, string name)
        {
            IntPtr svc = OpenServiceW(scm, name, 0x0001); // SERVICE_QUERY_CONFIG
            if (svc == IntPtr.Zero) return false;
            try { return QueryServiceConfig2W(svc, 12, out uint lp, 4, out _) && lp != 0; } // SERVICE_CONFIG_LAUNCH_PROTECTED: 0 none
            finally { CloseServiceHandle(svc); }
        }

        // 3: LSA protection, read once per app run (it is set when Windows starts)
        static bool? lsassPpl;
        internal static bool LsassProtected()
        {
            if (lsassPpl is bool known) return known;
            bool r = false, eventSeen = false;
            try
            {
                long sinceBootMs = Environment.TickCount64 + 60000;
                var q = new System.Diagnostics.Eventing.Reader.EventLogQuery("System", System.Diagnostics.Eventing.Reader.PathType.LogName,
                    $"*[System[Provider[@Name='Microsoft-Windows-Wininit'] and EventID=12 and TimeCreated[timediff(@SystemTime) <= {sinceBootMs}]]]");
                using var rd = new System.Diagnostics.Eventing.Reader.EventLogReader(q);
                using var ev = rd.ReadEvent();
                eventSeen = ev != null;
            }
            catch (Exception) { }
            if (eventSeen) r = true;
            else
            {
                try
                {
                    using var k = Microsoft.Win32.Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Control\Lsa");
                    static bool On(object v) => v is int i && (i == 1 || i == 2);
                    r = k != null && (On(k.GetValue("RunAsPPL")) || On(k.GetValue("RunAsPPLBoot")));
                }
                catch (Exception) { }
            }
            lsassPpl = r;
            return r;
        }

        // whether a process whose look Windows denied runs protected: Windows' own answers first, the name list last
        internal static bool IsProtected(uint pid, long create, string name, HashSet<uint> svcPids)
        {
            lock (paths) if (handleProt.TryGetValue((pid, create), out var hp)) return hp;
            if (svcPids != null && svcPids.Contains(pid)) return true;
            if (string.Equals(name, "lsass.exe", StringComparison.OrdinalIgnoreCase)) return LsassProtected();
            return name != null && ProtectedNames.Contains(name);
        }
        internal static string PathWhyWords(uint pid, int err, bool isProtected) =>
            pid <= 4 ? "Part of Windows itself (no program file)" :
            err == 5 && isProtected ? "Path unknown: a protected Windows process (Windows lets no program look inside it)" :
            err == 5 ? "Path unknown: Windows denied Paceline a look (the program runs as administrator or as another user)" :
            err == 87 || err == 299 ? "Path unknown: the program ended before Paceline could read it" :
            err == 0 ? "Path unknown" : $"Path unknown (Windows error {err})";
        internal static string NoPathWhy(ProcGroup g) => string.IsNullOrEmpty(g.PathWhy) ? "Path unknown" : g.PathWhy;

        public static string PriorityWord(int b) => b <= 4 ? "Low" : b <= 6 ? "Below normal" : b <= 8 ? "Normal" : b <= 10 ? "Above normal" : b <= 15 ? "High" : "Realtime";

        static readonly HashSet<string> Security = new(StringComparer.OrdinalIgnoreCase) { "MsMpEng.exe", "NisSrv.exe", "MpDefenderCoreService.exe", "SecurityHealthService.exe", "SecurityHealthSystray.exe", "smartscreen.exe", "MpCmdRun.exe", "MsSense.exe", "SenseCE.exe", "SenseNdr.exe", "SgrmBroker.exe" };
        static readonly HashSet<string> SystemNames = new(StringComparer.OrdinalIgnoreCase) { "System", "Registry", "Memory Compression", "Secure System", "smss.exe", "csrss.exe", "wininit.exe", "services.exe", "lsass.exe", "svchost.exe", "dwm.exe", "winlogon.exe", "fontdrvhost.exe", "LsaIso.exe", "explorer.exe", "audiodg.exe", "spoolsv.exe", "WmiPrvSE.exe", "conhost.exe", "dllhost.exe", "sihost.exe", "taskhostw.exe", "RuntimeBroker.exe", "SearchIndexer.exe", "TiWorker.exe", "TrustedInstaller.exe", "ctfmon.exe", "rdpclip.exe", "TextInputHost.exe", "StartMenuExperienceHost.exe", "ShellExperienceHost.exe", "SearchHost.exe", "LockApp.exe" };
        // the owner's own jobs: agent, build and script tools (what the game hold pauses through governor2's jobs)
        static readonly HashSet<string> Jobs = new(StringComparer.OrdinalIgnoreCase) { "node.exe", "claude.exe", "python.exe", "pythonw.exe", "cargo.exe", "rustc.exe", "rust-analyzer.exe", "cl.exe", "link.exe", "dotnet.exe", "MSBuild.exe", "VBCSCompiler.exe", "git.exe", "bash.exe", "sh.exe", "powershell.exe", "pwsh.exe", "cmd.exe", "uv.exe", "ffmpeg.exe", "llama-server.exe", "ollama.exe" };
        // governor2 v2.4's own GPU jobs (src/collectors.rs GOV2_NOT_GAME): python in any version (python3-64 too, as
        // not_game_why), py, llama-server, ollama
        static readonly System.Text.RegularExpressions.Regex GpuJobs = new(@"^(python[0-9.]*(-64|-32)?|pythonw[0-9.]*(-64|-32)?|py|llama-server|ollama|ollama_llama_server)(\.exe)?$", System.Text.RegularExpressions.RegexOptions.IgnoreCase | System.Text.RegularExpressions.RegexOptions.CultureInvariant);
        internal static bool IsJob(string name) => Jobs.Contains(name) || GpuJobs.IsMatch(name ?? "");
        public static string Category(string name, string path, ICollection<string> games)
        {
            // our jobs are never "Games", whatever an older engine reported
            if (IsJob(name)) return "jobs";
            if (games != null && games.Contains(name, StringComparer.OrdinalIgnoreCase)) return "games";
            if (Security.Contains(name) || (path != null && path.IndexOf("Windows Defender", StringComparison.OrdinalIgnoreCase) >= 0)) return "security";
            string win = Environment.GetFolderPath(Environment.SpecialFolder.Windows);
            if (SystemNames.Contains(name) || (path != null && path.StartsWith(win + "\\", StringComparison.OrdinalIgnoreCase)) || name.StartsWith("pid ", StringComparison.Ordinal)) return "system";
            return "apps";
        }

        // one result over the time since the last call (the first call waits `firstSecs` for a second snapshot)
        public static ProcResult Sample(double firstSecs, ICollection<string> games)
        {
            var a = prev;
            if (a == null) { a = Take(); Thread.Sleep(TimeSpan.FromSeconds(firstSecs)); }
            var b = Take(); prev = b;
            int n = Environment.ProcessorCount;
            double wall = Math.Max(1, b.Wall - a.Wall);
            long tot = (b.Busy - a.Busy) + (b.Idle - a.Idle);
            var r = new ProcResult { Ts = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() / 1000.0, Secs = wall / 1e7, Cores = n, TotalPct = tot <= 0 ? 0 : Math.Clamp(100.0 * (b.Busy - a.Busy) / tot, 0, 100) };
            r.CorePct = Enumerable.Range(0, Math.Min(b.CoreTotal.Length, a.CoreTotal.Length)).Select(i =>
            {
                long t = b.CoreTotal[i] - a.CoreTotal[i], idl = b.CoreIdle[i] - a.CoreIdle[i];
                return t <= 0 ? 0 : Math.Clamp(100.0 * (t - idl) / t, 0, 100);
            }).ToArray();
            // CPU time per process over the window: a process in both snapshots by its delta, one started inside it by all its time
            var per = new List<(P P, double Cores)>();
            foreach (var kv in b.Procs)
            {
                long d = a.Procs.TryGetValue(kv.Key, out var old) ? kv.Value.Cpu - old.Cpu : kv.Value.Create >= a.Wall - 504911232000000000L ? kv.Value.Cpu : 0;
                per.Add((kv.Value, Math.Max(0, d) / wall));
            }
            double sum = per.Sum(x => x.Cores), totalCores = r.TotalPct * n / 100;
            r.OtherCores = Math.Max(0, totalCores - sum);
            // when the per-process sum runs over the total (rounding between the two clocks), scale it down to the total
            double k = sum > totalCores && sum > 0 ? totalCores / sum : 1;
            // pids of protected services, asked once per sample and only when a path was denied
            HashSet<uint> svcPids = null; bool svcAsked = false;
            r.Groups = per.GroupBy(x => x.P.Name, StringComparer.OrdinalIgnoreCase).Select(g =>
            {
                var top = g.OrderByDescending(x => x.Cores).First().P;
                // the first copy whose path Windows gives (any copy of the same exe name will do for the row)
                var (path, err) = PathOfErr(top.Pid, top.Create);
                foreach (var x in g.OrderByDescending(x => x.Cores).Skip(1).Take(8)) { if (path != null) break; var (p2, _) = PathOfErr(x.P.Pid, x.P.Create); path = p2; }
                string why = null;
                if (path == null)
                {
                    if (err == 5 && !svcAsked) { svcAsked = true; svcPids = ProtectedServicePids(); }
                    why = PathWhyWords(top.Pid, err, err == 5 && IsProtected(top.Pid, top.Create, g.Key, svcPids));
                }
                var prios = g.Select(x => PriorityWord(x.P.Base)).Distinct().ToList();
                return new ProcGroup { Name = g.Key, Path = path, PathWhy = why, Priority = prios.Count == 1 ? prios[0] : "Mixed: " + string.Join(", ", prios), Count = g.Count(), Cores = g.Sum(x => x.Cores) * k, RamMb = g.Sum(x => x.P.RamMb), Cat = Category(g.Key, path, games) };
            }).OrderByDescending(g => g.Cores).ThenByDescending(g => g.RamMb).ToList();
            return r;
        }
        public static void Reset() => prev = null;

        // --sample-procs <file> [--secs N]
        public static int Cli(string file, double secs)
        {
            var r = Sample(secs, null);
            File.WriteAllText(file, r.ToJson().ToJsonString(new System.Text.Json.JsonSerializerOptions { WriteIndented = true }));
            Console.WriteLine($"sampled {r.Groups.Count} exe groups over {r.Secs.ToString("0.00", CultureInfo.InvariantCulture)} s: total {r.TotalPct.ToString("0.0", CultureInfo.InvariantCulture)}%");
            return 0;
        }
    }
}

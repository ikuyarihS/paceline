// Driver for probes/s36-rules-run-handles.ps1: the real ui/Rules.cs (compiled in unmodified), its Run called over and over.
using System; using System.Diagnostics; using System.IO;
namespace PacelineApp {
  internal static class Engine { public static string Root = Path.GetTempPath(); }
  internal static class P {
    static int Handles() { using var p = Process.GetCurrentProcess(); return p.HandleCount; }
    static int Main() {
      string sys = Environment.SystemDirectory;
      // no collection hides a leak while the calls run: only Run itself may close its handles
      GC.TryStartNoGCRegion(200_000_000);
      Environment.SetEnvironmentVariable("PACELINE_CLI", Path.Combine(sys, "hostname.exe"));
      for (int i = 0; i < 5; i++) if (!Rules.Run().Ok) { Console.WriteLine("unmeasured: hostname.exe did not run"); return 2; }
      int before = Handles();
      string last = "";
      for (int i = 0; i < 200; i++) last = Rules.Run().Message;
      int after = Handles();
      Console.WriteLine($"200 calls: {before} handles before, {after} after; the reply still reads \"{(last.Length > 0 ? "<name>" : "")}\"");
      // the path where the CLI does not answer in 20 s and is ended
      Environment.SetEnvironmentVariable("PACELINE_CLI", Path.Combine(sys, "PING.EXE"));
      int b2 = Handles();
      string err = "";
      for (int i = 0; i < 2; i++) err = Rules.Run("-n", "60", "127.0.0.1").Err;
      int a2 = Handles();
      Console.WriteLine($"2 calls that time out: {b2} before, {a2} after; {err}");
      return after - before <= 20 && last.Length > 0 && a2 - b2 <= 3 && err.Contains("20 s") ? 0 : 1;
    }
  }
}

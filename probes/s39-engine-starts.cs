// Driver for probes/s39-engine-starts.ps1: the real ui/Engine.cs and ui/PacelineSwitch.cs (compiled in unmodified) against
// stand-in engines. This same program, copied as paceline-engine.exe, is the stand-in: `run` answers /api/status on the port
// in <root>\data\config.json with its root and ends when <root>\state\stop appears, as the engine does.
using System; using System.Collections.Generic; using System.Diagnostics; using System.IO; using System.Linq; using System.Net; using System.Text; using System.Text.Json.Nodes; using System.Threading;
namespace PacelineApp {
  internal static class Program {
    public static readonly List<string> Said = new();
    public static void Log(string l) { lock (Said) Said.Add(l); }
    static int fails;
    static void Row(bool ok, string what) { Console.WriteLine((ok ? "ok   " : "FAIL ") + what); if (!ok) fails++; }
    static string Root => Engine.Root;
    static string F(string n) => Path.Combine(Root, "state", n);
    static void TypeStop() { File.WriteAllText(F("stop-asked"), DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() + " 1"); File.WriteAllText(F("stop"), "stop"); }
    static bool Gone(double secs) { for (var t = Stopwatch.StartNew(); t.Elapsed.TotalSeconds < secs; Thread.Sleep(100)) if (!Engine.EngineProcessRunning()) return true; return false; }
    static int Port(string root) => (int)JsonNode.Parse(File.ReadAllText(Path.Combine(root, "data", "config.json")))["view"]["port"];

    static int StandIn() {
      string root = Environment.GetEnvironmentVariable("PACELINE_ROOT"), stop = Path.Combine(root, "state", "stop");
      if (File.Exists(stop)) File.Delete(stop); // left from before this session (engine::discard_stale_stop)
      // the port is another engine's: it runs on without one, as the real engine does
      if (File.Exists(Path.Combine(root, "no-port"))) { for (var q = Stopwatch.StartNew(); q.Elapsed.TotalSeconds < 120; Thread.Sleep(50)) if (File.Exists(stop)) { File.Delete(stop); return 0; } return 0; }
      var l = new HttpListener(); l.Prefixes.Add($"http://127.0.0.1:{Port(root)}/"); l.Start();
      var body = Encoding.UTF8.GetBytes(new JsonObject { ["status"] = new JsonObject { ["root"] = root, ["ts"] = 1 } }.ToJsonString());
      new Thread(() => { while (true) try { var c = l.GetContext(); c.Response.OutputStream.Write(body); c.Response.Close(); } catch { return; } }) { IsBackground = true }.Start();
      for (var t = Stopwatch.StartNew(); t.Elapsed.TotalSeconds < 120; Thread.Sleep(50)) if (File.Exists(stop)) { Thread.Sleep(400); l.Stop(); File.Delete(stop); return 0; }
      return 0;
    }
    static Process Other(string root) {
      var psi = new ProcessStartInfo(Path.Combine(root, "paceline-engine.exe"), "run") { UseShellExecute = false, CreateNoWindow = true };
      psi.Environment["PACELINE_ROOT"] = root;
      // (the port can still be taken for a moment by the one that just ended: started again then)
      for (int i = 0; i < 10; i++) { var p = Process.Start(psi); while (!p.HasExited) { if (File.Exists(Path.Combine(root, "no-port")) || Engine.Answers().Result) return p; Thread.Sleep(100); } Thread.Sleep(1000); }
      throw new InvalidOperationException("the other folder's stand-in does not answer");
    }
    static void Off() { Engine.Want(); Engine.Stop(); Row(Gone(60), "  (stopped)"); Thread.Sleep(300); }

    static int Main(string[] a) {
      if (a[0] == "run") return StandIn();
      string other = a[1];
      Directory.CreateDirectory(Path.Combine(Root, "state"));
      // an old stop, from before: never counts
      File.WriteAllText(F("stop-asked"), "1 1");
      Engine.Want();
      Row(Engine.Ensure(() => true) == null && Engine.EngineProcessRunning(), "start: an old stop does not count, the engine runs");
      Off();
      // limit 1: stop-asked locked when the app starts, `paceline.exe stop` typed as it frees, before the app read it once
      foreach (int hold in new[] { 0, 700 }) {
        using (new FileStream(F("stop-asked"), FileMode.Open, FileAccess.ReadWrite, FileShare.None)) { Engine.Want(); Thread.Sleep(hold); }
        TypeStop();
        Row(Engine.Ensure(() => true) == Engine.NotWanted && !Engine.EngineProcessRunning(), $"limit 1: held {hold} ms at the start, stop typed as it frees: stays stopped");
        File.Delete(F("stop"));
      }
      // the same hold with no stop typed: the old text is not a stop
      using (new FileStream(F("stop-asked"), FileMode.Open, FileAccess.ReadWrite, FileShare.None)) Engine.Want();
      Row(Engine.Ensure(() => true) == null && Engine.EngineProcessRunning(), "limit 1: held at the start, no stop typed: the engine runs");
      Off();
      // limit 2: another folder's engine on our port
      var o = Other(other);
      var on = PacelineSwitch.TurnOn();
      Row(!on.Ok && on.Say.Contains(other) && !Engine.EngineProcessRunning(), "limit 2: On with only the other folder's engine: " + on.Say);
      var off = PacelineSwitch.TurnOff();
      Row(off.Ok && off.Say.Contains(other) && !off.Say.Contains("undoing") && !File.Exists(F("stop")), "limit 2: Off then: " + off.Say);
      Row(!o.HasExited, "limit 2: the other engine was not touched");
      File.WriteAllText(Path.Combine(other, "state", "stop"), "stop"); o.WaitForExit();
      on = PacelineSwitch.TurnOn();
      Row(on.Ok && on.Say.StartsWith("Paceline is on") && !on.Say.Contains(other) && Engine.EngineProcessRunning(), "limit 2: the other one gone, On: " + on.Say);
      // (a Paceline installed on this PC runs too and is named: only the stand-in must not be)
      off = PacelineSwitch.TurnOff();
      Row(off.Ok && (off.Say.StartsWith("Paceline is off: every change") || off.Say.Contains("its changes are undone")) && !off.Say.Contains(other) && !Engine.EngineProcessRunning(), "limit 2: Off: " + off.Say);
      // the same with ours on the port and the other one beside it, without a port
      File.WriteAllText(Path.Combine(other, "no-port"), ""); o = Other(other);
      on = PacelineSwitch.TurnOn();
      Row(on.Ok && on.Say.Contains(other) && on.Say.Contains("runs too") && Engine.EngineProcessRunning(), "limit 2: ours on the port, the other one beside it, On: " + on.Say);
      off = PacelineSwitch.TurnOff();
      Row(off.Ok && off.Say.Contains(other) && !off.Say.Contains("nothing is being changed") && !Engine.EngineProcessRunning() && !o.HasExited, "limit 2: Off then: " + off.Say);
      File.WriteAllText(Path.Combine(other, "state", "stop"), "stop"); o.WaitForExit(); File.Delete(Path.Combine(other, "no-port"));
      // limit 3: the stop is done when Stop() returns: nothing of it is left to end the next session, however slow a program starts
      Engine.Want(); Engine.Ensure(() => true);
      File.WriteAllText(Path.Combine(AppContext.BaseDirectory, "paceline.exe"), "not a program"); // would fail if it were still started
      var t = Stopwatch.StartNew(); bool did = Engine.Stop(); double s = t.Elapsed.TotalSeconds;
      Row(did && File.Exists(F("stop")) && s < 5, $"limit 3: Exit's stop is written after {s:0.0} s, by this app itself");
      Engine.Want(); // the app opened again at once
      Row(Engine.Ensure(() => true) == null && Engine.EngineProcessRunning(), "limit 3: opened again at once, the engine runs");
      Thread.Sleep(3000); Row(Engine.EngineProcessRunning(), "limit 3: and still runs 3 s later");
      Off();
      // limit 4: the newest of several starts throws: all of them say why
      Engine.Want();
      var said = new string[3]; var ts = new Thread[3]; int calls = 0;
      for (int i = 0; i < 3; i++) {
        int k = i;
        ts[k] = new Thread(() => { try { said[k] = Engine.Ensure(() => { if (k == 2 && Interlocked.Increment(ref calls) > 1) throw new IOException("the disk is gone"); Thread.Sleep(200); return true; }); } catch (Exception ex) { said[k] = "(thrown) " + ex.Message; } });
        ts[k].Start(); Thread.Sleep(60);
      }
      foreach (var x in ts) x.Join();
      Row(said.All(x => x == "the disk is gone"), "limit 4: the newest throws, the answers are: " + string.Join(" | ", said));
      if (Engine.EngineProcessRunning()) Off();
      // a window that throws when told "Starting" is no failed start
      Engine.Want();
      string cb; try { cb = Engine.Ensure(() => true, () => throw new InvalidOperationException("window closed")); } catch (Exception ex) { cb = ex.Message; }
      Row(cb == null, "a callback that throws: the engine runs and the answer says so");
      Off();
      Console.WriteLine(fails == 0 ? "DRIVER PASS" : $"DRIVER FAIL {fails}");
      return fails == 0 ? 0 : 1;
    }
  }
  // what the two files ask of the rest of the app
  internal static class AppJson {
    static JsonObject o = new();
    public static JsonObject Read() => o;
    public static void Set(string k, bool v) => o[k] = v;
  }
  internal static class Updates { public static string StarterInUse() => null; }
  internal sealed class PluginInfo { public string Kind = "engine"; }
  internal static class Plugins {
    public static readonly List<PluginInfo> All = new() { new PluginInfo() };
    static bool on = true;
    public static bool IsOn(PluginInfo p) => on;
    public static string SetOn(PluginInfo p, bool v) { on = v; if (!v) { Engine.Stop(); return null; } Engine.Want(); return Engine.Ensure(PacelineSwitch.EngineWanted); }
  }
}

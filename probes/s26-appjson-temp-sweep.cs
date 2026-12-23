// Driver for probes/s26-appjson-temp-sweep.ps1: the real ui/AppJson.cs (compiled in unmodified) with a killed
// writer's leftover temp files (2 minutes old) and one fresh temp file (a writer at work) next to app.json.
using System; using System.IO; using System.Linq;
namespace PacelineApp {
  internal static class Engine { public static string Root; }
  internal static class P {
    static int Main(string[] a) {
      Engine.Root = a[0]; var data = Path.Combine(a[0], "data"); Directory.CreateDirectory(data);
      File.WriteAllText(Path.Combine(data, "app.json"), "{\"pacelineOn\":false,\"dismissed\":[\"k\"]}");
      foreach (var n in new[] { "app.json.111.aaa.tmp", "app.json.222.bbb.tmp" }) { var f = Path.Combine(data, n); File.WriteAllText(f, "{}"); File.SetLastWriteTimeUtc(f, DateTime.UtcNow.AddMinutes(-2)); }
      File.WriteAllText(Path.Combine(data, "app.json.333.ccc.tmp"), "{}");
      AppJson.Set("startWithWindows", true);
      var left = Directory.GetFiles(data, "app.json.*.tmp").Select(Path.GetFileName).OrderBy(x => x).ToArray();
      var o = AppJson.Read();
      bool keys = o != null && o["pacelineOn"]?.GetValue<bool>() == false && o["dismissed"] != null && o["startWithWindows"]?.GetValue<bool>() == true;
      Console.WriteLine($"cs   temp files left: {string.Join(", ", left)} | keys kept: {keys}");
      return left.Length == 1 && left[0] == "app.json.333.ccc.tmp" && keys ? 0 : 1;
    }
  }
}
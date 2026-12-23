// The hub's plugins: one manifest per plugin (repo: plugins/), each its own process. Paceline's own manifests are built
// into the app, so a release of exes alone has them; <app folder>\plugins\*.json adds others (the built-in one of a name wins).
// kind "engine" = the Process plugin (the Rust engine chain, started and stopped through Engine.cs: its stop undoes every
// change it made); kind "adapter" = a reader (Fans, RecBox) that changes nothing, started here with PACELINE_BUS_PORT and
// PACELINE_HUB_PID (it ends when this app ends) and stopped by ending the process this app started.
// On/off per plugin: <root>\data\plugins.json {"<name>": true|false}, on when not stored.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text.Json.Nodes;

namespace PacelineApp
{
    internal sealed class PluginInfo
    {
        public string Name, Title, Description, Kind, Exe, Version, Changes, Undo;
        public string[] Args = Array.Empty<string>(), Publishes = Array.Empty<string>(), Reads = Array.Empty<string>();
        static string[] Arr(JsonNode n) => (n as JsonArray)?.Select(x => (string)x).Where(x => x != null).ToArray() ?? Array.Empty<string>();
        public static PluginInfo Parse(string json)
        {
            var o = JsonNode.Parse(json) as JsonObject ?? throw new FormatException("not an object");
            var p = new PluginInfo
            {
                Name = (string)o["name"], Title = (string)o["title"] ?? (string)o["name"], Description = (string)o["description"] ?? "",
                Kind = (string)o["kind"] ?? "adapter", Exe = (string)o["exe"], Version = (string)o["version"] ?? "",
                Changes = (string)o["changes"] ?? "", Undo = (string)o["undo"] ?? "",
                Args = Arr(o["args"]), Publishes = Arr(o["publishes"]), Reads = Arr(o["reads"]),
            };
            if (string.IsNullOrEmpty(p.Name) || string.IsNullOrEmpty(p.Exe) || p.Exe.Contains('\\') || p.Exe.Contains('/')) throw new FormatException("a manifest needs name and an exe in the app folder");
            return p;
        }
    }

    internal static class Plugins
    {
        static readonly Dictionary<string, Process> started = new();
        static List<PluginInfo> all;
        public static string Dir => Path.Combine(AppContext.BaseDirectory, "plugins");
        static string StatePath => Path.Combine(Engine.Root, "data", "plugins.json");

        public static List<PluginInfo> All
        {
            get
            {
                if (all != null) return all;
                var l = new List<PluginInfo>();
                void Add(string from, Func<string> read)
                {
                    try { var p = PluginInfo.Parse(read()); if (!l.Any(x => x.Name == p.Name)) l.Add(p); }
                    catch (Exception ex) { Program.Log("plugin manifest " + from + " skipped: " + ex.Message); }
                }
                var asm = typeof(Plugins).Assembly;
                foreach (var n in asm.GetManifestResourceNames().Where(n => n.StartsWith("plugins/", StringComparison.Ordinal)))
                    Add(n, () => { using var r = new StreamReader(asm.GetManifestResourceStream(n)); return r.ReadToEnd(); });
                if (Directory.Exists(Dir))
                    foreach (var f in Directory.GetFiles(Dir, "*.json").OrderBy(f => f)) Add(Path.GetFileName(f), () => File.ReadAllText(f));
                // the Process plugin first
                return all = l.OrderBy(p => p.Kind == "engine" ? 0 : 1).ThenBy(p => p.Name).ToList();
            }
        }

        static JsonObject State()
        {
            try { if (File.Exists(StatePath)) return JsonNode.Parse(File.ReadAllText(StatePath)) as JsonObject ?? new JsonObject(); } catch { }
            return new JsonObject();
        }
        public static bool IsOn(PluginInfo p) => !(State()[p.Name] is JsonValue v && v.TryGetValue<bool>(out var b) && !b);

        public static bool Running(PluginInfo p)
        {
            if (p.Kind == "engine") return Engine.EngineProcessRunning();
            lock (started) return started.TryGetValue(p.Name, out var pr) && !HasExited(pr);
        }
        static bool HasExited(Process p) { try { return p.HasExited; } catch { return true; } }

        // starts every adapter that is on and not running (the UI tick calls it again: one that died is started again)
        public static void EnsureAll()
        {
            if (!Bus.Instance.Running) return;
            foreach (var p in All) if (IsOn(p) && p.Kind != "engine" && !Running(p)) Start(p);
        }

        public static string Start(PluginInfo p)
        {
            if (p.Kind == "engine") { Engine.Want(); return Engine.Ensure(PacelineSwitch.EngineWanted); }
            var exe = Path.Combine(AppContext.BaseDirectory, p.Exe);
            if (!File.Exists(exe)) return p.Exe + " is not next to PacelineApp.exe";
            var psi = new ProcessStartInfo(exe) { UseShellExecute = false, CreateNoWindow = true, WorkingDirectory = AppContext.BaseDirectory };
            foreach (var a in p.Args) psi.ArgumentList.Add(a);
            psi.Environment["PACELINE_BUS_PORT"] = Bus.Instance.Port.ToString();
            psi.Environment["PACELINE_HUB_PID"] = Environment.ProcessId.ToString();
            try
            {
                var pr = Process.Start(psi);
                lock (started) started[p.Name] = pr;
                Program.Log($"plugin {p.Name} started (pid {pr.Id})");
                return null;
            }
            catch (Exception ex) { return ex.Message; }
        }

        // an adapter: the process this app started ends (it changed nothing); the engine: its stop undoes its changes
        public static void Stop(PluginInfo p)
        {
            if (p.Kind == "engine") { Engine.Stop(); return; }
            Process pr;
            lock (started) { started.TryGetValue(p.Name, out pr); started.Remove(p.Name); }
            if (pr != null) { try { if (!pr.HasExited) pr.Kill(); } catch { } pr.Dispose(); Program.Log($"plugin {p.Name} stopped"); }
        }

        // null = done, else why it did not start
        public static string SetOn(PluginInfo p, bool on)
        {
            var s = State(); s[p.Name] = on;
            Directory.CreateDirectory(Path.GetDirectoryName(StatePath));
            // temp file then move: a crash mid-write never leaves a half file that would turn every plugin back on
            var tmp = StatePath + ".tmp";
            File.WriteAllText(tmp, s.ToJsonString(new System.Text.Json.JsonSerializerOptions { WriteIndented = true }));
            File.Move(tmp, StatePath, true);
            if (on) return Start(p);
            Stop(p);
            return null;
        }

        public static void StopAdapters()
        {
            foreach (var p in All.Where(p => p.Kind != "engine")) Stop(p);
        }
    }
}
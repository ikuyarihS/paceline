// Your rules from the app. Every
// change runs `paceline.exe rules ...` / `goal ...` / `import ... --json`: the CLI builds the new config and writes
// it through ConfigStore::apply (validate, backup, write), the one path hand edits, the MCP server and the
// rules ini import take (src/rules.rs). The engine picks the file up on its config reload; a removed rule is
// undone there. The app never writes config.json itself.
using System;
using System.Diagnostics;
using System.IO;
using System.Text.Json.Nodes;

namespace PacelineApp
{
    internal static class Rules
    {
        internal sealed class Result { public bool Ok; public string Out = "", Err = ""; public string Message => (Ok ? Out : Err.Length > 0 ? Err : Out).Trim(); }

        // paceline.exe next to the app (the install), or PACELINE_CLI (a dev build or a probe)
        public static string Cli
        {
            get
            {
                var c = Environment.GetEnvironmentVariable("PACELINE_CLI");
                return string.IsNullOrEmpty(c) ? Path.Combine(AppContext.BaseDirectory, "paceline.exe") : c;
            }
        }

        public static Result Run(params string[] args)
        {
            if (!File.Exists(Cli)) return new Result { Err = "paceline.exe is not next to PacelineApp.exe" };
            var psi = new ProcessStartInfo(Cli) { UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true, WorkingDirectory = AppContext.BaseDirectory };
            foreach (var a in args) psi.ArgumentList.Add(a);
            psi.Environment["PACELINE_ROOT"] = Engine.Root;
            try
            {
                using var p = Process.Start(psi);
                // Process.Dispose leaves the readers its caller took open: two pipe handles per call
                using var outR = p.StandardOutput; using var errR = p.StandardError;
                var so = outR.ReadToEndAsync(); var se = errR.ReadToEndAsync();
                if (!p.WaitForExit(20000)) { try { p.Kill(); } catch { } return new Result { Err = "paceline.exe did not answer in 20 s" }; }
                p.WaitForExit();
                string err = se.Result.Trim();
                if (err.StartsWith("error: ", StringComparison.Ordinal)) err = err.Substring(7);
                return new Result { Ok = p.ExitCode == 0, Out = so.Result, Err = err };
            }
            catch (Exception e) { return new Result { Err = e.Message }; }
        }

        // the row actions (the same calls from a process row, the Your rules page and PacelineApp.exe --rule)
        public static Result Always(string exe) => Run("rules", "always", exe);
        public static Result Never(string exe) => Run("rules", "never", exe);
        public static Result Remove(string exe) => Run("rules", "remove", exe);
        public static Result Edit(string exe, string priority, string cores, bool neverSlowed) =>
            Run("rules", "edit", exe, "--priority", string.IsNullOrEmpty(priority) ? "none" : priority, "--cores", string.IsNullOrEmpty(cores) ? "none" : cores, "--never-slowed", neverSlowed ? "yes" : "no");
        public static Result Goal(string key, bool on) => Run("goal", key, on ? "on" : "off");
        // the Memory plugin's switch (config.json memory.enabled, through `paceline memory on|off`)
        public static Result Memory(bool on) => Run("memory", on ? "on" : "off");

        public static JsonObject List()
        {
            var r = Run("rules", "--json");
            try { return r.Ok ? JsonNode.Parse(r.Out) as JsonObject : null; } catch { return null; }
        }
        // the Import rules from .ini file preview (dry run) and apply: {rules, never_touch, notes, imported, applied, errors}
        public static (JsonObject Data, string Error) Import(string ini, bool apply)
        {
            var r = apply ? Run("import", ini, "--json", "--apply") : Run("import", ini, "--json");
            JsonObject o = null;
            try { o = JsonNode.Parse(r.Out) as JsonObject; } catch { }
            return (o, r.Ok && o != null ? null : r.Message.Length > 0 ? r.Message : "the import did not answer");
        }

    }
}
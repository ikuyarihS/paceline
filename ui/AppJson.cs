// data\app.json: the hub's own choices (pacelineOn, startWithWindows, updateNotified, dismissed attention items). Every
// writer goes through Update: one read-modify-write under a machine-wide named mutex (the window app, `--switch` and
// `--tray` starts can run at once) plus a process lock, written to a unique temp file and moved over the old one, so
// two writers never lose each other's key (gate note: "app.json concurrent write race").
using System;
using System.IO;
using System.Text.Json.Nodes;
using System.Threading;

namespace PacelineApp
{
    internal static class AppJson
    {
        public static string Path => System.IO.Path.Combine(Engine.Root, "data", "app.json");
        static readonly object gate = new();

        // for readers: retried like Update's read; null when the file is there but stayed unreadable (callers keep what
        // they knew, never read that as "no choice")
        public static JsonObject Read() => ReadStrict();

        // Missing = {}; not JSON = {} (a broken hand edit); there but unreadable for about 1 s = null (caller writes nothing)
        internal static JsonObject ReadStrict()
        {
            for (int i = 0; i < 40; i++)
            {
                string text;
                try
                {
                    if (!File.Exists(Path)) return new JsonObject();
                    // share read, write and delete: a reader never blocks another writer's replace
                    using var fs = new FileStream(Path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
                    using var sr = new StreamReader(fs);
                    text = sr.ReadToEnd();
                }
                catch (FileNotFoundException) { return new JsonObject(); }
                catch (IOException) { Thread.Sleep(25); continue; }
                catch (UnauthorizedAccessException) { Thread.Sleep(25); continue; }
                try { return JsonNode.Parse(text) as JsonObject ?? new JsonObject(); }
                catch { return new JsonObject(); }
            }
            return null;
        }

        // `change` edits the object and returns true to write it; the result is what `change` returned
        public static bool Update(Func<JsonObject, bool> change)
        {
            lock (gate)
            {
                using var m = new Mutex(false, @"Local\PacelineAppJson");
                bool owned = false;
                try
                {
                    try { owned = m.WaitOne(TimeSpan.FromSeconds(5)); } catch (AbandonedMutexException) { owned = true; }
                    // rt gate: a file that is there but cannot be read right now (another writer is replacing it) is
                    // retried and, if still unreadable, nothing is written; never taken as {} (that dropped the other
                    // writer's keys, e.g. the Off switch)
                    SweepStaleTemps();
                    var o = ReadStrict();
                    if (o == null) return false;
                    if (!change(o)) return false;
                    Directory.CreateDirectory(System.IO.Path.GetDirectoryName(Path));
                    var tmp = $"{Path}.{Environment.ProcessId}.{Guid.NewGuid():N}.tmp";
                    File.WriteAllText(tmp, o.ToJsonString(new System.Text.Json.JsonSerializerOptions { WriteIndented = true }));
                    for (int i = 0; ; i++)
                    {
                        try { File.Move(tmp, Path, true); break; }
                        catch (IOException) when (i < 40) { Thread.Sleep(25); }
                        catch (UnauthorizedAccessException) when (i < 40) { Thread.Sleep(25); }
                        catch { try { File.Delete(tmp); } catch { } throw; }
                    }
                    return true;
                }
                finally { if (owned) m.ReleaseMutex(); }
            }
        }
        public static void Set(string key, JsonNode value) => Update(o => { o[key] = value; return true; });

        // a writer killed between its temp write and the move leaves app.json.<pid>.<...>.tmp; every
        // write (under the mutex) removes the ones older than 30 s, a younger one may be a writer at work. Twin of
        // src/startup.rs sweep_stale_temps.
        static void SweepStaleTemps()
        {
            try
            {
                var dir = System.IO.Path.GetDirectoryName(Path);
                if (!Directory.Exists(dir)) return;
                foreach (var f in Directory.GetFiles(dir, "app.json.*.tmp"))
                    try { if (DateTime.UtcNow - File.GetLastWriteTimeUtc(f) >= TimeSpan.FromSeconds(30)) File.Delete(f); } catch { }
            }
            catch { }
        }
    }
}
// The Memory plugin's card on the Plugins page (src/memory.rs).
// It reads data\memory.json (the engine writes it: standby list, free memory, the threshold, the
// helper's purge counts, the plugin's own cost) and talks to the admin helper on 127.0.0.1 for "Free memory now". The
// helper is set up once: "Set up (admin, once)" runs paceline-memsvc.exe install through Windows' admin prompt.
using System;
using System.Diagnostics;
using System.IO;
using System.Net.Http;
using System.Text.Json.Nodes;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;

namespace PacelineApp
{
    public sealed partial class MainWindow
    {
        readonly TextBlock memState = Txt("", Tokens.FsMd, "t1", true), memCost = Txt("", Tokens.FsSm, "t2"), memSay = Txt("", Tokens.FsSm, "t1");
        // design gate J-D6 (DESIGN.md D-9): the Process, Fans and RecBox card's body: "Sees now" rows, Costs, Changes:, Undo:
        readonly StackPanel memSees = new() { Margin = new Thickness(0, 0, 0, Tokens.Sp3) };
        readonly TextBlock memDesc = Txt("", Tokens.FsSm, "t2");
        Button memSetup, memFree;
        // the same head as the Process, Fans and RecBox cards: name, its state word, an on / off switch
        readonly ContentControl memTag = new() { VerticalAlignment = VerticalAlignment.Center };
        ToggleButton memSw;
        JsonObject memData;
        const int MemPort = 47613;

        FrameworkElement BuildMemoryCard()
        {
            // design gate J-D7: one way to write a size (Mb: GB from 1024 MB on), the rule written once (here, from the
            // engine's own numbers), the Now line only what is now
            var desc = memDesc; desc.Margin = new Thickness(0, Tokens.Sp1, 0, Tokens.Sp2);
            desc.Text = MemRule(null);
            memSetup = PrimaryButton("Set up (admin, once)"); memSetup.Margin = new Thickness(0, 0, Tokens.Sp2, 0);
            memSetup.Click += async (s, e) => await MemSetup();
            memFree = SecondaryButton("Free memory now");
            memFree.Click += async (s, e) => await MemFreeNow();
            var btns = new WrapPanel { Margin = new Thickness(0, Tokens.Sp2, 0, Tokens.Sp2) }; btns.Children.Add(memSetup); btns.Children.Add(memFree);
            var timer = Txt("Not copied: the timer resolution switch. Windows 11 ignores a timer request made for the whole PC by a background program, so it would do nothing.", Tokens.FsXs, "t3");
            memSay.Visibility = Visibility.Collapsed;
            memSw = Switch("Memory");
            memSw.Click += async (s, e) => await MemSwitch(memSw.IsChecked == true);
            var head = new Grid();
            head.ColumnDefinitions.Add(new ColumnDefinition()); head.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var title = new StackPanel { Orientation = Orientation.Horizontal };
            var name = Txt("Memory", Tokens.FsMd, "t1", true); name.TextWrapping = TextWrapping.NoWrap; name.Margin = new Thickness(0, 0, Tokens.Sp3, 0); name.VerticalAlignment = VerticalAlignment.Center;
            AutomationProperties.SetHeadingLevel(name, AutomationHeadingLevel.Level2);
            title.Children.Add(name); title.Children.Add(memTag);
            head.Children.Add(title); Grid.SetColumn(memSw, 1); head.Children.Add(memSw);
            memState.FontWeight = FontWeights.Normal; memState.FontSize = Tokens.FsSm; memState.Margin = new Thickness(0, Tokens.Sp1, 0, 0);
            desc.Margin = new Thickness(0, Tokens.Sp1, 0, Tokens.Sp3);
            var seesHead = Txt("Sees now", Tokens.FsSm, "t2", true); seesHead.Margin = new Thickness(0, 0, 0, Tokens.Sp1);
            memCost.Margin = new Thickness(0, 0, 0, Tokens.Sp2);
            var changes = Txt("", Tokens.FsSm, "t2"); Act(changes, "Changes:", "purges Windows' standby list (file data cached in memory) through its helper service, when the rule above is met or you press Free memory now.");
            var undo = Txt("", Tokens.FsSm, "t2"); Act(undo, "Undo:", "nothing to undo: a purge only drops cached file data, which Windows reads from disk again when it is next needed. Switch it off to stop purging."); undo.Margin = new Thickness(0, Tokens.Sp1, 0, 0);
            var card = Card(null, head, memState, desc, seesHead, memSees, memCost, changes, undo, btns, memSay, timer);
            card.Margin = new Thickness(0, 0, 0, Tokens.Sp4);
            return card;
        }

        internal static JsonObject renderMemory; // render: ui/fixtures/memory.json (a saved data\memory.json)
        string MemPath => Path.Combine(ovDataDir ?? Path.Combine(Engine.Root, "data"), "memory.json");
        bool MemoryLive() => MemorySetUp() && !MemoryStale();
        // the engine wrote memory.json with its helper set up (a helper that answered); only false routes to setup
        bool MemorySetUp() => memData?["helper"] is JsonValue v && v.TryGetValue<bool>(out var b) && b;
        // the engine has not written memory.json for 5 minutes (Paceline stopped or its engine is not running): what it
        // last said may be old, and nothing is purged until it runs again; never a reason to set the helper up again
        bool MemoryStale() => memData != null && (Now - (Num(memData["ts"]) ?? 0)) >= 300;
        string StaleWords() => $"Paceline's engine last reported {Format.Ago(Num(memData?["ts"]) ?? 0, Now)}: nothing is purged until it runs again.";

        void RefreshMemory()
        {
            try { memData = headless ? renderMemory : File.Exists(MemPath) ? JsonNode.Parse(File.ReadAllText(MemPath)) as JsonObject : null; } catch { memData = null; }
            var m = memData; bool helper = MemoryLive();
            bool off = m?["enabled_off"] is JsonValue eo && eo.TryGetValue<bool>(out var e0) && e0;
            bool setUp = MemorySetUp(), stale = setUp && MemoryStale();
            memState.Text = m == null ? "Waiting for Paceline's engine." : off ? "Off: it frees nothing." : helper ? "On: watching memory." : stale ? StaleWords() : "Needs one-time admin setup: does nothing until then.";
            // the sibling cards have no state sentence: the tag says Running / Off; the line stays only when it says more
            memState.Visibility = m != null && (off || helper) ? Visibility.Collapsed : Visibility.Visible;
            if (memSw.IsEnabled) memSw.IsChecked = !off;
            memTag.Content = off ? StateTag("watch", "Off") : helper ? StateTag("acc", "Running") : m == null || stale ? StateTag("warn", "Not responding") : StateTag("warn", "Needs setup");
            // an older helper answers but does not measure what it releases: Set up again installs this version (its
            // purge counts are carried over); "Set up." is cleared once the helper answers
            var rel = ReleasedOf(m, Now);
            bool oldHelper = helper && !rel.Measures;
            memSetup.Visibility = (helper && !oldHelper) || stale ? Visibility.Collapsed : Visibility.Visible;
            memSetup.Content = oldHelper ? "Set up again (admin, once)" : "Set up (admin, once)";
            if (helper && memSaySetup && (rel.Measures || memSay.Text != SetupDone)) { memSay.Visibility = Visibility.Collapsed; memSaySetup = false; }
            memFree.IsEnabled = helper;
            double? sb = Num(m?["standby_mb"]), fr = Num(m?["free_mb"]), th = Num(m?["threshold_mb"]), tot = Num(m?["total_mb"]);
            memDesc.Text = MemRule(m);
            var hs = m?["helper_status"] as JsonObject;
            long n = (long)(Num(hs?["purges"]) ?? 0), man = (long)(Num(hs?["manual"]) ?? 0);
            // "Sees now": each reading on its own row, as the sibling cards write theirs (Row2)
            memSees.Children.Clear();
            if (!off && sb is double s0) memSees.Children.Add(Row2("Standby list", Mb(s0)));
            if (!off && fr is double f0) memSees.Children.Add(Row2("Free memory", tot > 0 ? $"{Mb(f0)} of {Mb(tot.Value)}" : Mb(f0)));
            if (!off && helper)
            {
                // by hand only when every purge is told apart (a count taken from the measured purges alone is not)
                memSees.Children.Add(Row2("Purges", rel.CountLost ? "Not known, the count was lost" : $"{n} so far" + (man + (Num(hs?["auto"]) ?? 0) == n ? $" ({man} by hand)" : "")));
                memSees.Children.Add(Row2("Last purge", rel.LastTs > 0 ? Format.Ago(rel.LastTs, Now) : n == 0 && !rel.CountLost ? "None yet" : "Not known"));
                // what the purges released (cached file data dropped, never "memory saved")
                if (rel.Measures)
                {
                    memSees.Children.Add(Row2("Released today", rel.SinceTs > 0 ? $"{Mb(rel.TodayMb)} of cached file data" : "Nothing yet"));
                    memSees.Children.Add(Row2("Released in total", rel.SinceTs > 0 ? $"{Mb(rel.TotalMb)} since {Format.Local(rel.SinceTs).ToString("MMM d", System.Globalization.CultureInfo.CurrentCulture)}" : "Nothing yet"));
                }
                else memSees.Children.Add(Row2("Released", "Not measured by this helper version. Set up again to measure it."));
                if (hs?["last_ok"] is JsonValue lo && lo.TryGetValue<bool>(out var ok) && !ok && !string.IsNullOrEmpty(Str(hs["last_error"]))) memSees.Children.Add(Row2("Last try", "Failed: " + Str(hs["last_error"])));
            }
            if (!off && helper) CleanerRows(ovStatus?["status"] as JsonObject);
            if (memSees.Children.Count == 0) memSees.Children.Add(Txt(off ? "Nothing: it is off." : "Nothing yet.", Tokens.FsSm, "t2"));
            bool paused = m?["paused_by_learner"] is JsonValue pv && pv.TryGetValue<bool>(out var p0) && p0;
            // design gate J-D6: the cost in the Process, Fans and RecBox cards' words (DESIGN.md D-9): its checks in the
            // engine (cost_pct) and the helper service's own memory (helper_status.ram_mb; none while it is not set up)
            memCost.Text = m == null || off ? "" : $"Costs {(Num(m["cost_pct"]) ?? 0).ToString("0.00", System.Globalization.CultureInfo.InvariantCulture)}% CPU and {(helper ? Num(hs?["ram_mb"]) ?? 0 : 0).ToString("0", System.Globalization.CultureInfo.InvariantCulture)} MB of memory. Budget: {(Num(m["budget_pct"]) ?? 0.5).ToString("0.00", System.Globalization.CultureInfo.InvariantCulture)}% CPU; it checks less often if it goes over." + (paused ? " Paused now: Learning is testing this game without it." : "");
        }
        // the rule, in the engine's numbers when it has written them (memory.json), else the defaults
        static string MemRule(JsonObject m)
        {
            double? th = Num(m?["threshold_mb"]);
            string free = th > 0 ? $"under {Mb(th.Value)}" : "under half of your RAM";
            return $"Frees the standby list when it is over {Mb(Num(m?["standby_min_mb"]) ?? 1024)} and free memory is {free}, checked every {(long)(Num(m?["poll_secs"]) ?? 5)} s, so games do not stutter when Windows' file cache fills memory.";
        }
        static string Mb(double mb) => mb >= 1024 ? $"{(mb / 1024).ToString("0.0", System.Globalization.CultureInfo.InvariantCulture)} GB" : $"{Math.Round(mb)} MB";

        async Task MemSetup()
        {
            string exe = Path.Combine(AppContext.BaseDirectory, "paceline-memsvc.exe");
            if (!File.Exists(exe)) { MemSay("paceline-memsvc.exe is not next to PacelineApp.exe."); return; }
            try
            {
                var p = Process.Start(new ProcessStartInfo(exe, "install") { UseShellExecute = true, Verb = "runas", WindowStyle = ProcessWindowStyle.Hidden });
                await Task.Run(() => p?.WaitForExit(60000));
                bool done = p?.ExitCode == 0;
                MemSay(done ? SetupDone : "Setup did not finish.");
                memSaySetup = done;
            }
            catch (System.ComponentModel.Win32Exception) { MemSay("Setup cancelled: Windows asked for admin rights and they were not given."); }
        }

        async Task MemFreeNow()
        {
            memFree.IsEnabled = false;
            try
            {
                using var h = new HttpClient { Timeout = TimeSpan.FromSeconds(15) };
                using var req = new HttpRequestMessage(HttpMethod.Post, $"http://127.0.0.1:{MemPort}/purge?why=manual");
                req.Headers.Add("X-Paceline", "1");
                var r = await h.SendAsync(req);
                var o = JsonNode.Parse(await r.Content.ReadAsStringAsync()) as JsonObject;
                bool ok = o?["last_ok"] is JsonValue v && v.TryGetValue<bool>(out var b) && b;
                MemSay(ok ? $"Standby list freed. {Format.Count((long)(Num(o["purges"]) ?? 0), "purge")} so far." : $"Not freed: {Str(o?["last_error"]) ?? "the helper did not say why"}.");
            }
            catch { MemSay("The memory helper did not answer. Set it up first."); }
            finally { memFree.IsEnabled = MemoryLive(); }
        }
        void MemSay(string t) { memSay.Text = t; memSay.Visibility = Visibility.Visible; memSaySetup = false; }
        const string SetupDone = "Set up. The Memory plugin starts within a few seconds.";
        bool memSaySetup;

        // what the helper's purges released: the helper measures each purge (standby list before minus
        // after) and keeps the amounts per local day and in total (src/memory.rs HelperStatus); an older helper has no
        // "measures" and no amounts
        // LastTs: the last purge that worked, 0 when not known: a helper without last_try_ts moved last_ts on a failed try too
        internal readonly record struct Released(bool Measures, double TodayMb, double TotalMb, double SinceTs, long Purges, double LastTs)
        {
            // released amounts with no purge count: the helper's memsvc.json was lost, its kept amounts were not
            public bool CountLost => Purges == 0 && SinceTs > 0;
        }
        internal static Released ReleasedOf(JsonObject m, double now)
        {
            var hs = m?["helper_status"] as JsonObject;
            bool measures = hs?["measures"] is JsonValue mv && mv.TryGetValue<bool>(out var mb) && mb;
            bool failedTime = hs?["last_ok"] is JsonValue lv && lv.TryGetValue<bool>(out var ok) && !ok && Num(hs["last_try_ts"]) == null;
            string today = Format.Local(now).ToString("yyyy-MM-dd", System.Globalization.CultureInfo.InvariantCulture);
            return new Released(measures, Num((hs?["released_days"] as JsonObject)?[today]) ?? 0, Num(hs?["released_mb"]) ?? 0, Num(hs?["released_since"]) ?? 0, (long)(Num(hs?["purges"]) ?? 0), failedTime ? 0 : Num(hs?["last_ts"]) ?? 0);
        }
        // the dashboard's line about the Memory plugin, under "What uses the memory now": one plain line when it is off,
        // not set up or not heard from (never zeros)
        string MemoryLine()
        {
            var m = memData;
            if (m == null) return "Memory plugin: waiting for Paceline's engine.";
            if (m["enabled_off"] is JsonValue eo && eo.TryGetValue<bool>(out var off) && off) return "Memory plugin is off: it drops no cached file data.";
            if (!MemorySetUp()) return "Memory plugin needs its one-time admin setup (Plugins > Memory): it drops nothing until then.";
            if (MemoryStale()) return "Memory plugin: " + StaleWords();
            var r = ReleasedOf(m, Now);
            // the standby list's size is in the RAM reading above this line, once in the block
            string last = r.LastTs <= 0 ? "" : $", the last {(Now - r.LastTs < 3600 ? "" : "on ")}{Format.Ago(r.LastTs, Now)}";
            string purges = r.CountLost ? "" : r.Purges == 0 ? "No purges yet." : $"{Format.Count(r.Purges, "purge")}{last}.";
            if (!r.Measures) return purges + " How much they released is not measured by this helper version: Set up again on Plugins > Memory.";
            string rel = r.SinceTs > 0 ? $"Released {Mb(r.TodayMb)} today, {Mb(r.TotalMb)} since {Format.Local(r.SinceTs).ToString("MMM d", System.Globalization.CultureInfo.CurrentCulture)} (cached file data dropped). " : "Released: nothing measured yet. ";
            return (rel + purges).TrimEnd();
        }

        async Task MemSwitch(bool on)
        {
            memSw.IsEnabled = false;
            var r = await Task.Run(() => Rules.Memory(on));
            MemSay(r.Ok ? (on ? "Memory turned on." : "Memory turned off: it frees nothing until you turn it on.") : $"Not changed: {r.Message}");
            if (!r.Ok) memSw.IsChecked = !on;
            memSw.IsEnabled = true;
        }
    }
}
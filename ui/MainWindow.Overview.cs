// The Overview, the first tab (what it is doing, what is affected, what needs your action), and
// the Paceline on/off switch in the
// header and the tray (PacelineSwitch.cs). Pictures, not a log: a status card with four counts, Needs your action (each
// with its one-click button where one exists), Needs your attention (warnings, progress bars for health checks), What
// it's doing now (a tile per part and plugin: state chip, the last hour's actions as bars), What's impacted (every
// change in place now, a 24 h timeline of changes and undos) and Health at a glance (Paceline's own CPU and memory).
// Data: the engine's /api/status while it answers, and the files on disk always (OverviewData.cs), so the page says
// what is true while Paceline is off. The raw log stays the last tab. Drawing pieces: MainWindow.OverviewParts.cs.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.Linq;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Shapes;
using WF = System.Windows.Forms;

namespace PacelineApp
{
    public sealed partial class MainWindow
    {
        // Key: an attention item's identity for its dismiss x (kept in data\app.json "dismissed", so a dismissed card stays
        // gone; a new cause has a new key and shows again)
        sealed class OvItem { public string Title, Detail, Button, Key; public Func<Task> Do; public bool Primary; }
        readonly TextBlock learnLine = Txt("", Tokens.FsXs, "t2");
        static int PageOf(string name) => Math.Max(0, Array.IndexOf(PageNames, name));

        JsonNode ovStatus; string ovDataDir; bool? ovSwitch; OverviewData ovData;
        DateTime ovReadAt = DateTime.MinValue; bool ovReading, switchBusy;
        string ovActKey = "", ovAttKey = "", ovImpKey = "", ovKey = "";
        WF.ToolStripMenuItem trayOn;
        readonly ToggleButton onSw = Switch("Paceline on or off");
        readonly TextBlock onWord = Txt("Paceline on", Tokens.FsMd, "t1", true);
        readonly TextBlock offText = Txt("", Tokens.FsMd, "t1");
        readonly Button offBtn = PrimaryButton("Turn Paceline on");
        Border offBanner;
        readonly Ellipse heroDot = new() { Width = 12, Height = 12 };
        readonly TextBlock heroTitle = Txt("", Tokens.FsLg, "t1", true), heroSub = Txt("", Tokens.FsSm, "t2"), ovSay = Txt("", Tokens.FsSm, "t1");
        readonly TileGrid kpis = new() { MinTile = 150 }, featTiles = new() { MinTile = 210 };
        readonly StackPanel actList = new(), attList = new(), impList = new();
        readonly TextBlock impSub = Txt("", Tokens.FsSm, "t2"), daySub = Txt("", Tokens.FsSm, "t2"), healthSub = Txt("", Tokens.FsSm, "t2");
        readonly ColumnChart dayChart = new() { ChartHeight = 150 };
        readonly WrapPanel dayLegend = new();
        readonly LineChart hCpu = new() { Max = Tokens.MeterCpuMax, Budget = Tokens.BudgetCpuPct, LineRole = "acc", ChartHeight = Tokens.ChartHSm, PadL = Tokens.Sp1 };
        readonly LineChart hRam = new() { Max = Tokens.MeterRamMax, Budget = Tokens.BudgetRamMb, LineRole = "acc", ChartHeight = Tokens.ChartHSm, PadL = Tokens.Sp1 };

        // ---------- the switch ----------
        FrameworkElement BuildOnSwitch()
        {
            var sp = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            onWord.TextWrapping = TextWrapping.NoWrap; onWord.VerticalAlignment = VerticalAlignment.Center; onWord.Margin = new Thickness(0, 0, Tokens.Sp3, 0);
            sp.Children.Add(onWord); sp.Children.Add(onSw);
            onSw.Click += async (s, e) => await SetPaceline(onSw.IsChecked == true);
            onSw.ToolTip = "Off undoes every change Paceline made and stops it acting. The app stays in the tray and keeps showing status.";
            AutomationProperties.SetHelpText(onSw, "Off undoes every change Paceline made and stops it acting.");
            var b = new Border { CornerRadius = new CornerRadius(20), Padding = new Thickness(Tokens.Sp4, 0, Tokens.Sp3, 0), Child = sp, MinHeight = 40, BorderThickness = new Thickness(1), HorizontalAlignment = HorizontalAlignment.Right, VerticalAlignment = VerticalAlignment.Center };
            b.SetResourceReference(Border.BackgroundProperty, "c.s1"); b.SetResourceReference(Border.BorderBrushProperty, "c.line");
            offBtn.Click += async (s, e) => await SetPaceline(true);
            offBanner = Banner("ctrl", offText, offBtn);
            return b;
        }
        void SyncSwitch(bool on)
        {
            onSw.IsChecked = on; onWord.Text = on ? "Paceline on" : "Paceline off";
            if (trayOn != null) { trayOn.Checked = on; trayOn.Text = on ? "Paceline on (click to turn off)" : "Paceline off (click to turn on)"; }
        }
        internal async Task SetPaceline(bool on)
        {
            if (switchBusy) return;
            switchBusy = true; onSw.IsEnabled = false; offBtn.IsEnabled = false; if (trayOn != null) trayOn.Enabled = false;
            onSw.IsChecked = on; onWord.Text = on ? "Turning on" : "Turning off";
            OvSay(on ? "Turning Paceline on." : "Turning Paceline off: it undoes every change it made.");
            (bool Ok, string Say) r;
            try { r = await Task.Run(() => on ? PacelineSwitch.TurnOn() : PacelineSwitch.TurnOff()); }
            catch (Exception ex) { r = (false, "Could not turn Paceline " + (on ? "on" : "off") + ": " + ex.Message); }
            switchBusy = false; onSw.IsEnabled = true; offBtn.IsEnabled = true; if (trayOn != null) trayOn.Enabled = true;
            OvSay(r.Say); Say(r.Say);
            if (!IsVisible) Balloon(r.Say);
            ovReadAt = DateTime.MinValue;
            await Tick();
        }
        // the Off banner on every page but the Overview, whose status card says it already
        bool offOn = true;
        internal void OffBanner() { if (offBanner != null) offBanner.Visibility = offOn || pageIdx == 0 ? Visibility.Collapsed : Visibility.Visible; }
        void OvSay(string t) { ovSay.Text = t; ovSay.Visibility = string.IsNullOrEmpty(t) ? Visibility.Collapsed : Visibility.Visible; }

        // Off: the banner says so on every page; the Details lead and the tray say the same
        void ApplyOffState(bool on, bool up)
        {
            offOn = on; OffBanner();
            if (on) return;
            lostBanner.Visibility = Visibility.Collapsed;
            offText.Text = up ? "Paceline is turning off: it is undoing its changes." : "Paceline is off: nothing is being changed. Turn it on here or with the switch at the top.";
            connDot.SetResourceReference(Shape.FillProperty, "c.ctrl");
            connText.Text = up ? "Turning off" : "Off";
            if (!up)
            {
                leadTitle.Text = "Paceline is off";
                leadSub.Text = "Nothing on your PC is watched or changed. Every change Paceline made was undone when it was turned off.";
                Controls(false, "These settings work while Paceline is on.");
            }
            if (tray != null) tray.Text = "Paceline: off, nothing is changed";
        }

        // ---------- the page ----------
        FrameworkElement BuildOverviewPage()
        {
            var page = new StackPanel();
            var head = new DockPanel { Margin = new Thickness(0, 0, 0, Tokens.Sp1), LastChildFill = true };
            heroDot.VerticalAlignment = VerticalAlignment.Center; heroDot.Margin = new Thickness(0, 0, Tokens.Sp3, 0);
            DockPanel.SetDock(heroDot, Dock.Left);
            head.Children.Add(heroDot); head.Children.Add(heroTitle);
            AutomationProperties.SetHeadingLevel(heroTitle, AutomationHeadingLevel.Level1);
            AutomationProperties.SetLiveSetting(ovSay, AutomationLiveSetting.Polite);
            heroSub.Margin = new Thickness(0, 0, 0, Tokens.Sp2); ovSay.Margin = new Thickness(0, 0, 0, Tokens.Sp2); ovSay.Visibility = Visibility.Collapsed;
            kpis.Margin = new Thickness(0, Tokens.Sp3, 0, 0);
            page.Children.Add(Gap(Card(null, head, heroSub, ovSay, kpis)));
            page.Children.Add(BuildChokeCard());
            pausedCard = Gap(Card("Paused right now", pausedList)); pausedCard.Visibility = Visibility.Collapsed;
            page.Children.Add(pausedCard);

            var row1 = new TwoCol { Ratio = 0.5, Margin = new Thickness(0, 0, 0, Tokens.Sp4) };
            row1.Children.Add(Card("Needs your action", actList));
            learnLine.Margin = new Thickness(0, Tokens.Sp2, 0, 0);
            row1.Children.Add(Card("Needs your attention", attList, learnLine));
            page.Children.Add(row1);
            page.Children.Add(Gap((Border)BuildBusyCard()));
            page.Children.Add(BuildRulesCard());

            var watchNote = Txt("", Tokens.FsSm, "t2"); Act(watchNote, "Watching only:", Format.WatchHint);
            watchNote.Margin = new Thickness(0, Tokens.Sp3, 0, 0);
            page.Children.Add(Gap(Card("What it's doing now", featTiles, watchNote)));

            impSub.Margin = new Thickness(0, -Tokens.Sp2, 0, Tokens.Sp3); daySub.Margin = new Thickness(0, -Tokens.Sp2, 0, Tokens.Sp3);
            dayLegend.Margin = new Thickness(0, Tokens.Sp2, 0, 0);
            var row2 = new TwoCol { Ratio = 0.5, Margin = new Thickness(0, 0, 0, Tokens.Sp4) };
            row2.Children.Add(Card("What's impacted now", impSub, impList));
            row2.Children.Add(Card("Changes and undos, last 24 h", daySub, dayChart, dayLegend));
            page.Children.Add(row2);

            healthSub.Margin = new Thickness(0, -Tokens.Sp2, 0, Tokens.Sp3);
            hCpu.Label = v => v.ToString("0.00", CultureInfo.InvariantCulture) + "%";
            hRam.Label = v => Math.Round(v).ToString(CultureInfo.InvariantCulture) + " MB";
            AutomationProperties.SetName(hCpu, "Paceline's own CPU, 1-minute average, last hour, against its 0.5 percent budget");
            AutomationProperties.SetName(hRam, "Paceline's own memory, last hour, against its 80 MB budget");
            var hc = new StackPanel(); hc.Children.Add(Txt("CPU, 1-minute average", Tokens.FsSm, "t2")); hc.Children.Add(hCpu);
            var hr = new StackPanel(); hr.Children.Add(Txt("Memory", Tokens.FsSm, "t2")); hr.Children.Add(hRam);
            var hrow = new TwoCol { Ratio = 0.5, StackUnder = 520 }; hrow.Children.Add(hc); hrow.Children.Add(hr);
            page.Children.Add(Gap(Card("Health at a glance", healthSub, hrow)));
            page.Children.Add(BuildLegendCard());
            return page;
        }
        static Border Gap(Border b) { b.Margin = new Thickness(0, 0, 0, Tokens.Sp4); return b; }

        // your background jobs that are paused now: what, why, since when, and when they run again (the engine's
        // hold_state.paused, src/jobs.rs). No card while nothing is paused, so a PC without job patterns never sees it
        readonly StackPanel pausedList = new(); Border pausedCard; string pausedKey = "";
        static string PausedApps(JsonObject g) => string.Join(", ", (g["apps"] as JsonObject ?? new JsonObject()).Select(kv => (N: Num(kv.Value) ?? 1, kv.Key)).OrderByDescending(x => x.N).ThenBy(x => x.Key, StringComparer.Ordinal).Select(x => x.N > 1 ? $"{x.Key} ({x.N})" : x.Key));
        static string PausedWhy(JsonObject g) { var w = (Str(g["why"]) ?? "").StartsWith("quiet window", StringComparison.Ordinal) ? "what it waited for has ended, and a quiet minute comes first" : Format.PlainWhy(Str(g["part"]), Str(g["why"])).Replace("a game was running", "a game is running").Replace("a recording was on", "a recording is on"); return char.ToUpperInvariant(w[0]) + w[1..] + "."; }
        static List<JsonObject> PausedGroups(JsonObject status) => (status?["hold_state"]?["paused"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().ToList();
        void DrawPaused(JsonObject status, double now)
        {
            var groups = PausedGroups(status);
            pausedCard.Visibility = groups.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
            string key = string.Join("|", groups.Select(g => g.ToJsonString())) + Math.Floor(now / 5);
            if (key == pausedKey) return;
            pausedKey = key;
            pausedList.Children.Clear();
            foreach (var g in groups)
            {
                string part = Str(g["part"]) ?? "hold", when = Since(Num(g["since"]) ?? now, now);
                string again = part == "hold-disk" ? "They run again after 30 seconds at the latest, sooner when the disk has caught up."
                    : part == "hold-choke" ? "They run again a few at a time once the PC has room, and after a minute at the latest."
                    : part == "hold-memory" ? "They run again one by one once 3 GB of RAM is free."
                    : (Str(g["why"]) ?? "").Contains("pause file", StringComparison.Ordinal) ? "They run again a minute or more after that file is gone, a few at a time." : "They run again a minute or more after the game or recording ends, a few at a time.";
                var sp = new StackPanel { Margin = new Thickness(0, 0, 0, g == groups[^1] ? 0 : Tokens.Sp4) };
                sp.Children.Add(Txt($"{Format.Count((long)(Num(g["count"]) ?? 0), "job")} paused {when}", Tokens.FsMd, "t1", true));
                sp.Children.Add(Txt(PausedWhy(g), Tokens.FsSm, "t1"));
                sp.Children.Add(Txt(PausedApps(g), Tokens.FsSm, "t2"));
                sp.Children.Add(Txt(again, Tokens.FsSm, "t2"));
                pausedList.Children.Add(sp);
            }
        }

        // ---------- each tick ----------
        internal async Task OverviewTick()
        {
            bool on = ovSwitch ?? PacelineSwitch.IsOn();
            if (!switchBusy) SyncSwitch(on);
            bool up = headless ? ovStatus != null : everOk && (DateTime.UtcNow - lastOk).TotalMilliseconds <= Tokens.LostMs;
            ApplyOffState(on, up);
            string dir = ovDataDir ?? System.IO.Path.Combine(Engine.Root, "data"), root = headless ? null : Engine.Root;
            double now = Now;
            if (headless) ovData = OverviewData.Read(dir, root, now);
            else if (!OnScreen) return; // hidden: nothing is read or drawn, the tray needs only the status
            // the engine's files are read again when one of them changed (the meter reaches the disk once a minute), not on
            // every look: parsing an hour of them every 5 s was half of the hidden app's CPU time
            else if (!ovReading && (DateTime.UtcNow - ovReadAt).TotalSeconds >= 5 && (StoreStamp(dir) != ovStamp || (DateTime.UtcNow - ovReadAt).TotalSeconds >= 60))
            {
                ovReading = true; ovStamp = StoreStamp(dir);
                try { ovData = await Task.Run(() => OverviewData.Read(dir, root, now)); }
                catch { }
                finally { ovReading = false; ovReadAt = DateTime.UtcNow; }
            }
            // only the page in front is drawn, and only when something it shows changed
            bool here = headless || pageIdx == PageOf("Overview");
            if (here) await BusyLoad(dir, now);
            await RulesTick();
            await GamesTick();
            if (!here) return;
            string key = OverviewKey(on, up, now);
            // a click blanks its list's key (Dismiss, a button that acted): drawn at once then
            if (key != ovKey || ovActKey == "" || ovAttKey == "") { ovKey = key; DrawOverview(on, up); }
            else DrawChoke(up ? ovStatus?["status"] as JsonObject : null, on, up, now);
            DrawBusy(now, on, up);
        }
        string ovStamp = "";
        static string StoreStamp(string dir)
        {
            try { return string.Join("|", new System.IO.DirectoryInfo(System.IO.Path.Combine(dir, "store")).EnumerateFiles().Where(f => !f.Name.StartsWith("samples-", StringComparison.Ordinal) && !f.Name.StartsWith("events-", StringComparison.Ordinal)).OrderByDescending(f => f.LastWriteTimeUtc).Take(4).Select(f => f.Name + f.Length)); }
            catch { return ""; }
        }
        string OverviewKey(bool on, bool up, double now)
        {
            var s = up ? ovStatus?["status"] as JsonObject : null; var d = ovData;
            return string.Join("|", on, up, Narrow, Math.Floor(now / 15), otherFolder, bootOn, rulesStamp, Str(s?["game"]), Str(s?["foreground"]), s?["modes"]?.ToJsonString(), Bool(s?["over_budget"]), Bool(s?["learning_off"]),
                (s?["could_not_undo"] as JsonArray)?.Count, s?["hold_state"]?["paused"]?.ToJsonString(), d?.Rows.Count, d?.Rows.Count > 0 ? d.Rows[^1].Id : 0, d?.Open.Count, d?.Meter.Count, upNow?.State, upNow?.Version);
        }
        static string Since(double ts, double now) =>
            now - ts < 86400 ? $"since {Format.Local(ts).ToString("HH:mm", CultureInfo.CurrentCulture)} ({Format.Dur(now - ts)})" : $"since {Format.Local(ts).ToString("MMM d, HH:mm", CultureInfo.CurrentCulture)}";
        static string AppName(JRow r) => r.Pid == 0 && r.Exe == "system" ? "Whole PC" : r.Exe;
        static List<(string Fill, int N)> MixJ(IEnumerable<JRow> rows)
        {
            var c = rows.GroupBy(r => r.Kind).ToDictionary(g => g.Key, g => g.Count());
            return Format.OutcomeOrder.Concat(c.Keys.Where(k => !Format.OutcomeOrder.Contains(k))).Where(c.ContainsKey).Select(k => (Format.Fill(k), c[k])).ToList();
        }
        static readonly string[] DayKinds = { "live", "undo", "failed", "unrestorable" };

        void DrawOverview(bool on, bool up)
        {
            var d = ovData ?? new OverviewData();
            double now = Now;
            // with no engine a pause made by handle is over, though its row is closed only at the next start
            if (!up) d.Open = d.Open.Where(r => !r.ByHandle).ToList();
            var s = up ? ovStatus?["status"] as JsonObject : null;
            var modes = s?["modes"] as JsonObject;
            var snap = headless ? renderBus : Bus.Instance.Snapshot();
            var sigs = snap?["signals"] as JsonObject; var plugs = snap?["plugins"] as JsonObject;
            var hour = d.Rows.Where(r => r.Ts > now - 3600).ToList();
            var day = d.Rows.Where(r => r.Ts > now - 86400 && DayKinds.Contains(r.Kind)).ToList();
            var acts = new List<OvItem>(); var notes = new List<OvItem>();
            DrawPaused(s, now);
            DrawChoke(s, on, up, now);
            var adapters = Plugins.All.Where(p => p.Kind != "engine").ToList();
            bool PlugLive(PluginInfo p) => plugs?[p.Name] is JsonObject me && (Num(me["age_s"]) ?? double.MaxValue) < 15;

            // needs your action: only the owner can do these
            if (!on) acts.Add(new OvItem { Title = "Paceline is off", Detail = "Nothing on your PC is watched or changed until you turn it on.", Button = "Turn Paceline on", Do = () => SetPaceline(true), Primary = true });
            else if (!up && otherFolder != null) acts.Add(new OvItem { Title = "Another Paceline runs on this PC", Detail = "This one shares its port with " + Engine.OtherWords(otherFolder) + ", so it shows no data. Turn that one off, then start this one.", Button = "Start Paceline", Do = () => SetPaceline(true), Primary = true });
            else if (!up) acts.Add(new OvItem { Title = "Paceline is on, but its engine is not running", Detail = "Nothing is watched or changed until it starts.", Button = "Start Paceline", Do = () => SetPaceline(true), Primary = true });
            var stuckRows = s != null
                ? (s["could_not_undo"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().Select(o => (Exe: Str(o["exe"]) ?? "-", Fix: Str(o["fix"]) ?? "")).ToList()
                : d.Rows.Where(r => r.Kind == "unrestorable").Select(r => (r.Exe, Fix: r.Reason.Split("; ").Last())).ToList();
            if (stuckRows.Count > 0)
                acts.Add(new OvItem { Title = $"{Format.Count(stuckRows.Count, "change")} Paceline could not undo", Detail = $"{stuckRows[^1].Exe}: {stuckRows[^1].Fix}" + (stuckRows.Count > 1 ? $" And {stuckRows.Count - 1} more on Details." : ""), Button = "See how to fix", Do = () => { ShowPage(PageOf("Details")); return Task.CompletedTask; } });
            if (bootOn == false)
                acts.Add(new OvItem { Title = "Start with Windows is off", Detail = "Paceline does not start when you sign in, so nothing is watched until you open it.", Button = "Turn on Start with Windows", Do = () => SetBoot(true) });
            foreach (var p in adapters.Where(p => Plugins.IsOn(p) && !PlugLive(p)))
            {
                var pp = p;
                acts.Add(new OvItem { Title = $"{p.Title} is not responding", Detail = "It is switched on but has sent nothing for a while.", Button = $"Restart {p.Title}", Do = () => Task.Run(() => { Plugins.Stop(pp); Plugins.Start(pp); }) });
            }
            // a downloaded update (Updates.cs: the same reading as Settings > Updates)
            var upd = Updates.Read(Now);
            if (upd.IsReady)
                acts.Add(new OvItem { Title = upd.State == "waiting_game" ? $"Update {upd.Version} waits until your game closes" : $"Update {upd.Version} is ready", Detail = "Downloaded and checked. It installs on Restart to update, or by itself the next time Paceline starts.", Button = upd.State == "ready" ? "Restart to update" : null, Do = () => AskUpdate("apply") });
            if (modes != null && Str(modes["hold"]) == "shadow")
                acts.Add(new OvItem { Title = "Game hold is watching only", Detail = "It is turned off in Paceline's settings file (hold, enabled), so our own jobs keep running while you play.", Button = "Open the settings file", Do = OpenConfig });
            var prom = s?["promotion"] as JsonObject;
            var conds = (prom?["conditions"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().ToList();
            int metN = conds.Count(c => Bool(c["met"]));
            if (modes != null && Str(modes["restraint"]) == "shadow")
            {
                if (prom != null && !Bool(prom["auto"]) && !Bool(prom["forced_live"]))
                    acts.Add(new OvItem { Title = "Background calming is watching only", Detail = "It is turned off in the settings file (enforce), so it only logs which apps it would slow (watch mode, nothing done).", Button = "Open the settings file", Do = OpenConfig });
            }
            // design gate J-D5: waiting for the health checks is nothing to act on, so it is no card: it is said on the
            // one small progress line below (learnLine)
            bool calmWaits = modes != null && Str(modes["restraint"]) == "shadow" && !(prom != null && !Bool(prom["auto"]) && !Bool(prom["forced_live"])) && conds.Count > 0;

            // needs your attention: only items you can act on, each with its
            // button; an item is rebuilt from its cause on every read, so it clears when the cause is gone; each has a
            // dismiss x. Old game sessions stay in history (the Games view, the Decisions log), never here. The health
            // checks are one small progress line under the card, not cards.
            var daysC = conds.FirstOrDefault(c => Str(c["key"]) == "days") ?? conds.FirstOrDefault(c => (Str(c["label"]) ?? "").Contains("day", StringComparison.OrdinalIgnoreCase));
            var dm = Regex.Match(Str(daysC?["detail"]) ?? "", @"(\d+) of (\d+)");
            learnLine.Text = (dm.Success ? $"Learning: {dm.Groups[1].Value} of {dm.Groups[2].Value} days" + (conds.Count > 0 ? $" ({metN} of {conds.Count} health checks met)" : "") : conds.Count > 0 ? $"Learning: {metN} of {conds.Count} health checks met" : "")
                + (calmWaits && metN < conds.Count ? ". Background calming turns on by itself once all are met." : "");
            learnLine.Visibility = learnLine.Text.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
            if (s != null && Bool(s["over_budget"]))
                notes.Add(new OvItem { Key = "budget", Title = "Paceline is over its own budget now", Detail = "It already samples less often to get back under.", Button = "See what Paceline costs", Do = () => { ShowPage(PageOf("Details")); return Task.CompletedTask; } });
            // the game hold paused your jobs for a program that is not a game: mark it Never a game (gone once marked)
            var never = new HashSet<string>((gamesData?["never"] as JsonArray ?? new JsonArray()).Select(x => (Str(x) ?? "").Replace(".exe", "", StringComparison.OrdinalIgnoreCase)), StringComparer.OrdinalIgnoreCase);
            foreach (var ss in d.Sessions.Where(x => (Num(x["end"]) ?? 0) >= now - 86400))
            {
                double a = Num(ss["start"]) ?? 0, b = Num(ss["end"]) ?? 0;
                int holds = d.Rows.Count(r => r.Feature == "hold" && r.Ts >= a && r.Ts <= b && r.Kind == "live");
                var ours = (ss["ours"] as JsonArray ?? new JsonArray()).Select(Str).Where(x => x != null && !never.Contains(x.Replace(".exe", "", StringComparison.OrdinalIgnoreCase))).ToList();
                if (holds == 0 || ours.Count == 0) continue;
                string exe = ours[0];
                string when = Format.Local(a).ToString("MMM d, HH:mm", CultureInfo.CurrentCulture);
                notes.Add(new OvItem { Key = $"session:{exe}:{(long)a}", Title = $"Your jobs were paused for {exe}", Detail = $"{when}, {Format.Dur(b - a)}: Paceline took {exe} as a game. If it is not one, mark it so and it never pauses your jobs again.", Button = $"{exe} is not a game", Do = () => GameAct(exe, "never") });
            }
            if (!up && on && d.Open.Count > 0)
                notes.Add(new OvItem { Key = "open-from-last-run", Title = $"{Format.Count(d.Open.Count, "change")} from the last run still in place", Detail = "Paceline's engine stopped before it undid them. It undoes them as soon as it runs.", Button = "Start Paceline", Do = () => SetPaceline(true) });
            // the memory rule: a job shell that keeps growing, one that was ended, RAM low with nothing to pause (the newest per program)
            foreach (var g in d.Rows.Where(r => r.Feature == "hold-memory" && r.Ts >= now - 86400 && r.Kind is "reported" or "ended").GroupBy(r => r.Pid == 0 ? "" : r.Exe))
            {
                var r = g.Last();
                notes.Add(new OvItem { Key = $"memory:{r.Kind}:{r.Exe}:{r.Id}", Title = r.Kind == "ended" ? $"Paceline ended {r.Exe}" : r.Pid == 0 ? "RAM is running out" : $"{r.Exe} keeps growing", Detail = $"{Format.Local(r.Ts).ToString("MMM d, HH:mm", CultureInfo.CurrentCulture)}: {Format.PlainWhy(r.Feature, r.Reason)}.", Button = "See the Decisions log", Do = () => { ShowPage(PageOf("Decisions log")); return Task.CompletedTask; } });
            }
            if (sigs?["fans.warnings"]?["value"] is JsonArray fw)
                foreach (var w in fw.OfType<JsonObject>().Select(x => Str(x["message"])).Where(x => x != null))
                    notes.Add(new OvItem { Key = "fans:" + w, Title = "Fans", Detail = w, Button = "Open Plugins", Do = () => { ShowPage(PageOf("Plugins")); return Task.CompletedTask; } });
            // the standby list cleaner of old is not needed once Paceline's Memory plugin runs
            if (MemoryLive() && RunningNames().Any(n => n.StartsWith("Intelligent standby list cleaner", StringComparison.OrdinalIgnoreCase) || n.Equals("ISLC.exe", StringComparison.OrdinalIgnoreCase)))
                notes.Add(new OvItem { Key = "islc", Title = "ISLC still running", Detail = "Paceline's Memory plugin now does its job. To retire it: untick \"Start ISLC minimized and auto-Start\" in ISLC, close it from its tray icon, then delete its folder.", Button = "Open Plugins", Do = () => { ShowPage(PageOf("Plugins")); return Task.CompletedTask; } });
            var dismissed = Dismissed();
            notes = notes.Where(n => n.Key == null || !dismissed.Contains(n.Key) && !(headless && renderDismissAll)).ToList();

            // status card
            bool anyLive = modes != null && modes.Any(kv => Str(kv.Value) == "live");
            string dotRole = !on ? "ctrl" : !up ? "bad" : modes == null ? "warn" : anyLive ? "acc" : "pc";
            heroDot.SetResourceReference(Shape.FillProperty, "c." + dotRole);
            heroTitle.Text = !on ? (up ? "Paceline is turning off" : "Paceline is off: nothing is being changed")
                : !up ? "Paceline is on, but its engine is not running"
                : modes == null ? "Paceline is starting"
                : anyLive ? "Paceline is on and acting" : "Paceline is on, watching only: nothing is changed";
            if (on && up && modes != null)
            {
                var partsNow = Format.PartsNow(modes);
                int acting = partsNow.Count(k => Str(modes[k]) == "live" && !(k == "learner" && Bool(s["learning_off"])));
                var acs = (s["kernel_anti_cheat"] as JsonArray ?? new JsonArray()).Select(Str).Where(x => x != null).ToList();
                heroSub.Text = (acting == partsNow.Length ? $"All {acting} parts acting." : acting == 0 ? "Every part is watching only." : $"{acting} of {partsNow.Length} parts acting, the rest watching only.") + $" Game in front: {Str(s["game"]) ?? "none"}. App in front: {Str(s["foreground"]) ?? "-"}." + (acs.Count > 0 ? $" Anti-cheat running ({string.Join(", ", acs)}): games are left untouched." : "");
                if (FanControl(sigs?["fans.control"]?["value"]) is string fan) heroSub.Text += " Fan speed set by " + char.ToLowerInvariant(fan[0]) + fan[1..];
            }
            else heroSub.Text = !on ? "Every change Paceline made is undone when it turns off. It stays in the tray and keeps this page up to date."
                : !up ? "No live data: what shows below comes from what Paceline saved on disk." : "The first sample arrives within a few seconds.";
            kpis.Children.Clear();
            int undone = day.Count(r => r.Kind == "undo");
            // calmed apps are changed as a whole, all their processes together
            int apps = d.Open.GroupBy(r => (r.Exe, r.Feature == "calm" ? 0 : r.Pid)).Count();
            kpis.Children.Add(Kpi(d.Open.Count, "Changes in place now", d.Open.Count > 0 ? "acc" : "t1", d.Open.Count == 0 ? "nothing changed right now" : $"on {Format.Count(apps, "app")}"));
            kpis.Children.Add(Kpi(acts.Count, "Need your action", acts.Count > 0 ? "warn" : "t1", acts.Count == 0 ? "nothing to do" : acts[0].Title));
            kpis.Children.Add(Kpi(notes.Count, "Need your attention", "t1", notes.Count == 0 ? "all clear" : notes[0].Title));
            // how often it stepped in, not how many processes that took: one slow-down of a browser is a hundred changes
            if (s?["choke"]?["today"] is JsonObject ct)
            {
                int games = (int)(Num(ct["games"]) ?? 0), slowed = (int)(Num(ct["acted"]) ?? 0) + games, full = (int)(Num(ct["times"]) ?? 0);
                string played = games == 0 ? "" : games == 1 ? ", a game ran once" : $", a game ran {games} times";
                kpis.Children.Add(Kpi(slowed, "Times it acted today", "t1", (full == 0 ? "nothing choked your PC" : $"your PC choked {(full == 1 ? "once" : full + " times")}") + played));
            }
            else kpis.Children.Add(Kpi(day.Count(r => r.Kind == "live"), "Changes in the last 24 h", "t1", $"{undone} undone"));

            // action and attention lists (rebuilt only when they change, so a button under the pointer stays put)
            string ak = string.Join("|", acts.Select(a => a.Title + a.Detail + a.Button)) + Narrow;
            if (ak != ovActKey) { ovActKey = ak; Items(actList, acts, "warn", "Nothing needs your action. Paceline handles the rest."); }
            string nk = string.Join("|", notes.Select(a => a.Title + a.Detail + a.Button)) + Narrow;
            if (nk != ovAttKey) { ovAttKey = nk; Items(attList, notes, "pc", "Nothing needs your attention."); }
            // what it's doing now: a tile per part and plugin
            featTiles.Children.Clear();
            foreach (var k in Format.PartsNow(modes))
            {
                var rows = hour.Where(r => r.Feature == k || (k == "learner" && r.Feature == "learner-kept")).ToList();
                int live = rows.Count(r => r.Kind == "live"), would = rows.Count(r => r.Kind == "shadow");
                string mode = Str(modes?[k]);
                // the rules part acts only on the owner's rules, and only with "Prioritize my games and listed apps" on
                bool noRules = k == "rules" && rulesData?["rules"] is JsonArray ra && ra.Count == 0;
                bool goalOff = k == "rules" && (rulesData?["goals"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault(x => Str(x["key"]) == "prioritize")?["on"]?.GetValue<bool>() == false;
                (string Role, string Word) st = !on ? ("ctrl", "Off") : !up ? ("warn", "Not running") : mode == null ? ("warn", "Starting")
                    : goalOff || mode == "off" ? ("ctrl", "Off") : noRules ? ("ctrl", "No rules yet")
                    : k == "learner" && Bool(s["learning_off"]) ? ("ctrl", "Off") : mode == "live" ? ("acc", "Acting") : ("watch", "Watching only");
                string line = live > 0 ? $"{live} done in the last hour" + (would > 0 ? $", {would} only logged" : "")
                    : would > 0 ? $"{would} only logged in the last hour (watch mode), nothing done" : "No actions in the last hour";
                string extra = null;
                if (k == "learner" && d.Learner?["models"] is JsonObject models)
                {
                    int games = models.Select(kv => kv.Key.Split('|')[0]).Distinct(StringComparer.OrdinalIgnoreCase).Count();
                    int kept = models.Count(kv => kv.Value?["kept"] is JsonNode kn && kn.GetValueKind() != System.Text.Json.JsonValueKind.Null);
                    extra = $"Learning on {Format.Count(games, "game")}, {Format.Count(kept, "setting")} kept";
                }
                var slots = Enumerable.Range(0, 12).Select(i => rows.Count(r => r.Ts > now - 3600 + i * 300 && r.Ts <= now - 3600 + (i + 1) * 300 && (r.Kind == "live" || r.Kind == "shadow"))).ToArray();
                featTiles.Children.Add(FeatTile(Format.Part[k].Name, Format.Part[k].Desc, st, line, extra, slots, st.Role == "acc" ? "acc" : "pc"));
            }
            foreach (var p in adapters)
            {
                bool pon = Plugins.IsOn(p), plive = PlugLive(p);
                (string Role, string Word) st = !pon ? ("ctrl", "Off") : plive ? ("watch", "Watching only") : ("warn", "Not responding");
                int n = sigs == null ? 0 : sigs.Count(kv => Str(kv.Value?["from"]) == p.Name);
                string desc = p.Description.Split(". ")[0].TrimEnd('.');
                featTiles.Children.Add(FeatTile(p.Title, desc, st, plive ? $"{Format.Count(n, "reading")} on the bus, changes nothing" : "Changes nothing", null, null, "Plugin: reads only"));
            }

            // what's impacted now
            var groups = d.Open.GroupBy(r => (r.Exe, Pid: r.Feature == "calm" ? 0 : r.Pid)).OrderByDescending(g => g.Max(r => r.Ts)).ToList();
            string ik = string.Join("|", groups.Select(g => g.Key.Exe + g.Key.Pid + g.Count())) + on + up + Narrow + Math.Floor(now / 60) + "r" + rulesStamp;
            if (ik != ovImpKey)
            {
                ovImpKey = ik;
                impList.Children.Clear();
                if (groups.Count == 0)
                {
                    impSub.Text = !on ? "Nothing: Paceline is off and every change it made is undone." : "Nothing is changed right now. Your apps run as Windows sets them.";
                    impList.Children.Add(EmptyState("No changes in place", on ? "When Paceline changes an app, it shows here with what and since when." : "Turn Paceline on to let it act again."));
                }
                else
                {
                    impSub.Text = up ? $"{Format.Count(groups.Count, "app")} changed right now. Each change is undone when Paceline turns off or the app closes."
                        : $"{Format.Count(groups.Count, "app")} still changed from the last run. Paceline undoes them the next time it runs.";
                    var shown = groups.Take(8).ToList();
                    for (int i = 0; i < shown.Count; i++) impList.Children.Add(ImpRow(shown[i].ToList(), now, i == shown.Count - 1));
                    if (groups.Count > 8) impList.Children.Add(Txt($"{Format.Count(groups.Count - 8, "more app")} on the Decisions log.", Tokens.FsSm, "t2"));
                }
            }

            // changes and undos, last 24 h: one column per hour
            if (day.Count == 0) { dayChart.Buckets = new(); daySub.Text = "No changes or undos in the last 24 h."; }
            else
            {
                dayChart.Buckets = Enumerable.Range(0, 24).Select(i => MixJ(day.Where(r => r.Ts > now - 86400 + i * 3600 && r.Ts <= now - 86400 + (i + 1) * 3600))).ToList();
                int unr = day.Count(r => r.Kind == "unrestorable" || r.Kind == "failed");
                daySub.Text = $"{Format.Count(day.Count(r => r.Kind == "live"), "change")} and {undone} undone in the last 24 h, one for each process and setting{(unr > 0 ? $", {unr} failed or could not be undone" : "")}. One column per hour.";
            }
            dayChart.Span = 86400;
            dayChart.InvalidateMeasure(); dayChart.InvalidateVisual();
            AutomationProperties.SetName(dayChart, "Changes and undos per hour over the last 24 hours: " + daySub.Text);
            dayLegend.Children.Clear();
            foreach (var k in DayKinds.Where(k => day.Any(r => r.Kind == k))) dayLegend.Children.Add(LegendItem(Format.Fill(k), OutWord(k)));

            // health at a glance: Paceline's own cost, the last hour of the self-meter
            hCpu.Points = d.Meter.Select(m => (m.T, m.Cpu)).ToList(); hRam.Points = d.Meter.Select(m => (m.T, m.Ram)).ToList();
            string empty = on ? "No readings in the last hour yet." : "No readings: Paceline is off.";
            hCpu.Empty = empty; hRam.Empty = empty;
            foreach (var c in new[] { hCpu, hRam }) { c.InvalidateMeasure(); c.InvalidateVisual(); }
            if (d.Meter.Count > 0)
            {
                var last = d.Meter[^1];
                healthSub.Text = $"Paceline itself uses {last.Cpu.ToString("0.00", CultureInfo.InvariantCulture)}% CPU and {Math.Round(last.Ram).ToString(CultureInfo.InvariantCulture)} MB, against a budget of {Tokens.BudgetCpuPct.ToString(CultureInfo.InvariantCulture)}% and {Tokens.BudgetRamMb.ToString(CultureInfo.InvariantCulture)} MB. "
                    + (d.Meter.Count(x => x.Over) is var overs && overs == 0 ? "Inside its budget for the last hour." : $"Over budget in {Format.Count(overs, "reading")} of the last hour.");
            }
            else healthSub.Text = on ? "Paceline's own cost shows here once it has run for a minute." : "Paceline is off, so it costs nothing.";
        }

        static Task OpenConfig()
        {
            try { Process.Start(new ProcessStartInfo("notepad.exe", "\"" + System.IO.Path.Combine(Engine.Root, "data", "config.json") + "\"") { UseShellExecute = false }); } catch { }
            return Task.CompletedTask;
        }
    }
}
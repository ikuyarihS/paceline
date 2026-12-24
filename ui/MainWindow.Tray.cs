// The tray icon (the only Paceline icon: the engine draws none), the buttons' actions, exit, and the offscreen render.
using System;
using System.ComponentModel;
using System.IO;
using System.Linq;
using System.Text.Json.Nodes;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using WF = System.Windows.Forms;
using SD = System.Drawing;

namespace PacelineApp
{
    public sealed partial class MainWindow
    {
        void Say(string t)
        {
            say.Text = t; say.Visibility = string.IsNullOrEmpty(t) ? Visibility.Collapsed : Visibility.Visible;
        }
        async Task FeltWorse()
        {
            feltBtn.IsEnabled = false;
            var r = await Engine.Post("api/felt-worse");
            string msg = r != null ? "Asked Paceline to undo its last change on the app in front." : "Paceline did not take that request. Check that it is running, then try again.";
            Say(msg);
            if (!IsVisible) Balloon(msg);
            await Tick();
        }
        async Task SetLearning(bool on)
        {
            var r = await Engine.Post(on ? "api/learning/on" : "api/learning/off");
            string msg = r != null ? (on ? "Learning turned on." : "Learning turned off: running trials stop and are undone.") : "Paceline did not take that request. Check that it is running, then try again.";
            Say(msg);
            if (!IsVisible) Balloon(msg);
            if (r != null) learningOff = !on;
            learnSw.IsChecked = !learningOff;
            if (trayLearn != null) trayLearn.Checked = !learningOff;
            await Tick();
        }
        async Task ReadBoot()
        {
            bootOn = await Task.Run(() => { try { return (bool?)Startup.IsOn(); } catch { return null; } });
            bootSw.IsChecked = bootOn == true;
            if (trayBoot != null) trayBoot.Checked = bootOn == true;
        }
        async Task SetBoot(bool on)
        {
            // the app writes the Run value itself: works while the engine is stopped too
            bool? r = await Task.Run(() => { try { return (bool?)Startup.Set(on); } catch { return null; } });
            string msg;
            if (r is bool b)
            {
                bootOn = b;
                msg = b == on ? (b ? "Paceline now opens in the tray when you sign in to Windows." : "Paceline no longer starts with Windows.")
                    : "Start with Windows is set by another Paceline folder; this one left it alone.";
            }
            else { msg = "Could not change Start with Windows: the Run key could not be written."; await ReadBoot(); }
            Say(msg);
            if (!IsVisible) Balloon(msg);
            bootSw.IsChecked = bootOn == true;
            if (trayBoot != null) trayBoot.Checked = bootOn == true;
        }

        // at app start: the engine is started when it does not answer and no engine process runs
        public void StartEngineIfNeeded()
        {
            _ = Task.Run(async () =>
            {
                string why = Engine.Ensure(PacelineSwitch.EngineWanted, () => Dispatcher.BeginInvoke(new Action(() => SetConn("wait", "Starting"))));
                if (why == null || why == Engine.NotWanted) return;
                string say = why == Engine.Missing
                    ? "Paceline is not running: its engine is missing (not unpacked, or removed by an antivirus). Unpack the whole zip again, then run paceline.exe install."
                    : "Paceline is not running: its engine did not start. Exit Paceline and open it again. Reason: " + why + ".";
                await Dispatcher.InvokeAsync(() => Balloon(say));
            });
        }

        // the exe's own icon (ui/app.ico, built by ui/build-icon.mjs) for the window, the header mark and the tray
        public static SD.Icon MakeIcon()
        {
            try { var ic = SD.Icon.ExtractAssociatedIcon(Environment.ProcessPath); if (ic != null) return ic; } catch { }
            return (SD.Icon)SD.SystemIcons.Application.Clone();
        }
        void BuildTray()
        {
            tray = new WF.NotifyIcon { Icon = MakeIcon(), Text = "Paceline", Visible = true };
            tray.ContextMenuStrip = BuildTrayMenu();
            tray.MouseClick += (s, e) => { if (e.Button == WF.MouseButtons.Left) ShowFromTray(); };
        }
        WF.ContextMenuStrip BuildTrayMenu()
        {
            var menu = new WF.ContextMenuStrip();
            // an update ready: first in the menu, with a dot on the icon (MainWindow.Updates.cs RefreshUpdates)
            trayUpdate = new WF.ToolStripMenuItem("Update ready: restart", null, async (s, e) => await AskUpdate("apply")) { Visible = false };
            trayUpdate.Font = new SD.Font(trayUpdate.Font, SD.FontStyle.Bold);
            menu.Items.Add(trayUpdate);
            menu.Items.Add("Open Paceline", null, (s, e) => ShowFromTray());
            trayOn = new WF.ToolStripMenuItem("Paceline on", null, async (s, e) => await SetPaceline(!PacelineSwitch.IsOn()));
            menu.Items.Add(trayOn);
            menu.Items.Add("Felt worse: undo the last change", null, async (s, e) => await FeltWorse());
            trayLearn = new WF.ToolStripMenuItem("Learning", null, async (s, e) => await SetLearning(learningOff));
            trayBoot = new WF.ToolStripMenuItem("Start with Windows", null, async (s, e) => await SetBoot(bootOn != true));
            menu.Items.Add(trayLearn); menu.Items.Add(trayBoot);
            menu.Items.Add(new WF.ToolStripSeparator());
            menu.Items.Add("Exit Paceline", null, (s, e) => ExitApp());
            menu.Opening += (s, e) => { trayLearn.Checked = !learningOff; trayBoot.Checked = bootOn == true; if (!switchBusy) SyncSwitch(PacelineSwitch.IsOn()); };
            return menu;
        }
        void UpdateTray(JsonObject modes)
        {
            if (tray == null) return;
            string st = modes == null ? "not running" : modes.Any(kv => Str(kv.Value) == "live") ? "acting" : "watching only";
            tray.Text = "Paceline: " + st + (upNow != null && upNow.IsReady ? ", update ready" : "");
            trayLearn.Checked = !learningOff;
        }
        void Balloon(string text)
        {
            // a test copy (PACELINE_INSTANCE set, as the probes do) never shows its messages on the owner's screen
            if (!string.IsNullOrEmpty(Environment.GetEnvironmentVariable("PACELINE_INSTANCE"))) { Program.Log("tray message: " + text); return; }
            // Windows cuts a tray message at 255 characters, in the middle of a word
            if (text.Length > 255) text = text[..text.LastIndexOf(' ', 251)] + " ...";
            tray?.ShowBalloonTip(Tokens.BalloonMs, "Paceline", text, WF.ToolTipIcon.None);
        }
        public void ShowFromTray()
        {
            Show();
            if (WindowState == WindowState.Minimized) WindowState = WindowState.Normal;
            Activate();
            _ = ReadBoot();
        }
        // Exit: the engine undoes its changes and stops (Engine.Stop), then this app quits. Paceline opened again meanwhile
        // waits for that (Program.cs), so this stop is never one of the next session
        void ExitApp()
        {
            if (exiting) return;
            exiting = true;
            Program.MarkExiting();
            Engine.GiveUp();
            timer.Stop();
            Plugins.StopAdapters();
            if (tray != null) { tray.Visible = false; tray.Dispose(); tray = null; }
            Hide();
            Task.Run(() => { try { Engine.Stop(); } catch { } })
                .ContinueWith(_ => Dispatcher.BeginInvoke(new Action(() => { Close(); Application.Current?.Shutdown(); })));
        }
        protected override void OnClosing(CancelEventArgs e)
        {
            if (!exiting && !headless)
            {
                e.Cancel = true;
                Hide();
                if (!hintShown) { Balloon("Still running in the tray. Right-click the icon for Exit Paceline."); hintShown = true; }
                return;
            }
            base.OnClosing(e);
        }

        // ---------- offscreen render (design receipt): never shown, never activated ----------
        // the page's width in the smallest window: WindowMinW less the frame (16) and the scroll bar (17)
        const double SmallestPage = Tokens.WindowMinW - 34;
        public static int RenderAll(string dir, string fixture)
        {
            Directory.CreateDirectory(dir);
            // --fixture live: the running engine's reply now (a smoke test of the HTTP read); a file: a saved reply
            JsonNode data = fixture == "live" ? Engine.Status().GetAwaiter().GetResult() : fixture != null ? JsonNode.Parse(File.ReadAllText(fixture)) : null;
            renderBus = fixture == "live" ? LiveBus() : fixture != null ? BusFixture(fixture) : null;
            // the Overview's files: ui/fixtures/data next to the status fixture (a slice of a real install's data folder)
            renderData = fixture != null && fixture != "live" && Directory.Exists(Path.Combine(Path.GetDirectoryName(Path.GetFullPath(fixture)), "data")) ? Path.Combine(Path.GetDirectoryName(Path.GetFullPath(fixture)), "data") : null;
            string stem = data == null ? "offline" : fixture == "live" ? "live" : Path.GetFileNameWithoutExtension(fixture);
            // what uses the CPU: live = a 2 s look at this PC now; a fixture = ui/fixtures/procs.json (PacelineApp.exe --sample-procs)
            string procFile = fixture != null && fixture != "live" ? Path.Combine(Path.GetDirectoryName(Path.GetFullPath(fixture)), "procs.json") : null;
            renderProcs = fixture == "live" ? ProcSampler.Sample(2, null) : procFile != null && File.Exists(procFile) ? ProcResult.FromJson(JsonNode.Parse(File.ReadAllText(procFile)) as JsonObject) : null;
            // Your rules: live = paceline.exe rules --json now; a fixture = ui/fixtures/rules.json and import-preview.json
            string fdir = fixture != null && fixture != "live" ? Path.GetDirectoryName(Path.GetFullPath(fixture)) : null;
            renderMemory = fdir != null && fixture != "live" && File.Exists(Path.Combine(fdir, "memory.json")) ? JsonNode.Parse(File.ReadAllText(Path.Combine(fdir, "memory.json"))) as JsonObject : null;
            renderGames = fixture == "live" ? (Rules.Run("games", "--json") is var gr && gr.Ok ? JsonNode.Parse(gr.Out) as JsonObject : null) : fdir != null && File.Exists(Path.Combine(fdir, "games.json")) ? JsonNode.Parse(File.ReadAllText(Path.Combine(fdir, "games.json"))) as JsonObject : null;
            renderRules = fixture == "live" ? Rules.List() : fdir != null && File.Exists(Path.Combine(fdir, "rules.json")) ? JsonNode.Parse(File.ReadAllText(Path.Combine(fdir, "rules.json"))) as JsonObject : null;
            renderImport = fdir != null && File.Exists(Path.Combine(fdir, "import-preview.json")) ? JsonNode.Parse(File.ReadAllText(Path.Combine(fdir, "import-preview.json"))) as JsonObject : null;
            // something paused: the smallest window too, and the Details page (its Right now card)
            if (stem == "status-jobs")
                foreach (int p in new[] { 0, Array.IndexOf(PageNames, "Details") })
                    foreach (var w in p == 0 ? new[] { SmallestPage } : new[] { Tokens.WindowW, SmallestPage })
                        RenderOne(data, false, w, 96, p, Path.Combine(dir, $"{stem}-{PageNames[p].ToLowerInvariant()}-light-{w}.png"));
            // every page of a fixture: the Overview in every variant; the Settings and the Decisions log (its first group
            // opened) light and dark at both widths; the not-running and could-not-undo states on the Overview only
            int n = 0;
            var variants = new[] { (Tokens.WindowW, 96.0), (Tokens.NarrowW, 96.0), (Tokens.WindowW, 144.0) };
            bool allPages = data != null && stem == "status" || stem == "live";
            for (int page = 0; page < (allPages ? PageNames.Length : 1); page++)
                foreach (var theme in new[] { "light", "dark" })
                    foreach (var (w, dpi) in page == 0 ? variants : variants.Take(2).ToArray())
                    {
                        string pname = PageNames[page].ToLowerInvariant().Replace(' ', '-');
                        RenderOne(data, theme == "dark", w, dpi, page, Path.Combine(dir, $"{stem}-{pname}-{theme}-{w}{(dpi > 96 ? "@150" : "")}.png")); n++;
                    }            // the Off state (switch off, engine stopped): the Overview at both widths, light and dark
            if (data != null && fixture != "live" && stem == "status-day")
                foreach (var theme in new[] { "light", "dark" })
                    foreach (var w in new[] { Tokens.WindowW, Tokens.NarrowW })
                    { RenderOne(data, theme == "dark", w, 96, 0, Path.Combine(dir, $"{stem}-overview-off-{theme}-{w}.png"), true); n++; }
            // the RAM value on the CPU line: ui/fixtures/status-ram-close.json
            // (CPU and RAM a few points apart at the end, the first samples with no RAM reading) on the Live range, where
            // the two named end labels must not touch, light and dark at both widths
            if (data != null && stem == "status-ram-close")
                foreach (var theme in new[] { "light", "dark" })
                    foreach (var w in new[] { Tokens.WindowW, Tokens.NarrowW })
                    { RenderOne(data, theme == "dark", w, 96, 0, Path.Combine(dir, $"{stem}-overview-live6m-{theme}-{w}.png"), false, 0); n++; }
            // the widths between the two sizes above, where the program names were cut
            if (data != null && stem == "status-ram-close")
                foreach (var w in new[] { 640.0, 700, 760, 820, 860, 900, 940 })
                { RenderOne(data, false, w, 96, 0, Path.Combine(dir, $"{stem}-widths-light-{w}.png")); n++; }
            // the memory released so far: the Memory plugin's line under "What uses the
            // memory now" and the Memory card, with a helper that measures (ui/fixtures/ram-close/memory.json), an older
            // helper (the same without its amounts), not set up and off; light at both widths
            if (data != null && stem == "status-ram-close" && renderMemory != null)
            {
                var memFull = renderMemory;
                var older = JsonNode.Parse(memFull.ToJsonString()) as JsonObject;
                if (older["helper_status"] is JsonObject ohs) foreach (var k in new[] { "measures", "released_mb", "released_days", "released_since", "measured_purges", "last_released_mb" }) ohs.Remove(k);
                var setup = JsonNode.Parse(memFull.ToJsonString()) as JsonObject; setup["helper"] = false; setup.Remove("helper_status");
                var memOff = new JsonObject { ["ts"] = memFull["ts"]?.GetValue<double>(), ["enabled_off"] = true };
                // set up, but the engine has not written memory.json for 15 minutes: not a reason to set up again
                var stale = JsonNode.Parse(memFull.ToJsonString()) as JsonObject; stale["ts"] = (memFull["ts"]?.GetValue<double>() ?? 0) - 900;
                // the purge count lost, the released amounts kept; an older helper whose last try failed 2 minutes ago
                var lost = JsonNode.Parse(memFull.ToJsonString()) as JsonObject;
                if (lost["helper_status"] is JsonObject lhs) foreach (var k in new[] { "purges", "auto", "manual", "last_ts" }) lhs[k] = 0;
                var failed = JsonNode.Parse(older.ToJsonString()) as JsonObject;
                if (failed["helper_status"] is JsonObject fhs) { fhs["last_ok"] = false; fhs["last_error"] = "refused"; fhs["last_ts"] = (memFull["ts"]?.GetValue<double>() ?? 0) - 120; }
                try
                {
                    foreach (var (state, mo) in new[] { ("measuring", memFull), ("older-helper", older), ("setup", setup), ("off", memOff), ("stale", stale), ("lost", lost), ("failed", failed) })
                        foreach (var w in new[] { Tokens.WindowW, Tokens.NarrowW })
                        {
                            renderMemory = mo;
                            RenderOne(data, false, w, 96, 0, Path.Combine(dir, $"{stem}-memory-{state}-overview-light-{w}.png")); n++;
                            RenderOne(data, false, w, 96, Array.IndexOf(PageNames, "Plugins"), Path.Combine(dir, $"{stem}-memory-{state}-plugins-light-{w}.png")); n++;
                        }
                    // "Set up. The Memory plugin starts within a few seconds." just said, then the next refresh: gone once the
                    // helper answers (measuring), still shown while it does not (not set up yet)
                    foreach (var (state, mo) in new[] { ("measuring", memFull), ("setup", setup) })
                    {
                        renderMemory = mo;
                        RenderOne(data, false, Tokens.WindowW, 96, Array.IndexOf(PageNames, "Plugins"), Path.Combine(dir, $"{stem}-memory-{state}-after-setup-plugins-light-{Tokens.WindowW}.png"), tweak: x => { x.MemSay(SetupDone); x.memSaySetup = true; x.RefreshMemory(); }); n++;
                    }
                }
                finally { renderMemory = memFull; }
            }
            // "Did your PC choke today?" in each of its states (ui/fixtures/choke.json, laid over the day's status)
            string chokeFile = fdir != null ? Path.Combine(fdir, "choke.json") : "";
            if (data != null && stem == "status-day" && File.Exists(chokeFile))
                foreach (var st in JsonNode.Parse(File.ReadAllText(chokeFile)) as JsonObject)
                {
                    var d = data.DeepClone(); double t = d["status"]?["ts"]?.GetValue<double>() ?? 0;
                    foreach (var kv in st.Value as JsonObject) d["status"][kv.Key] = kv.Value?.DeepClone();
                    // times in that file count back from the status's own
                    void Shift(JsonNode e) { if (e is JsonObject o) foreach (var k in new[] { "ts", "end" }) if (Num(o[k]) is double v) o[k] = t + v; }
                    var ck = d["status"]["choke"] as JsonObject; Shift(ck?["now"]); foreach (var e in ck?["past"] as JsonArray ?? new JsonArray()) Shift(e);
                    foreach (var theme in new[] { "light", "dark" })
                        foreach (var (w, dpi) in variants)
                        { if (theme == "dark" && st.Key != "now") continue; RenderOne(d, theme == "dark", w, dpi, 0, Path.Combine(dir, $"{stem}-choke-{st.Key}-{theme}-{w}{(dpi > 96 ? "@150" : "")}.png")); n++; }
                    if (st.Key == "now" && Path.Combine(fdir, "ram-close", "memory.json") is var mf && File.Exists(mf)) { var was = renderMemory; renderMemory = JsonNode.Parse(File.ReadAllText(mf)) as JsonObject; renderMemory["ts"] = t; RenderOne(d, false, Tokens.WindowW, 96, Array.IndexOf(PageNames, "Plugins"), Path.Combine(dir, $"{stem}-choke-cleaner-plugins-light-{Tokens.WindowW}.png")); renderMemory = was; n++; }
                }
            // the end labels when the newest stored sample is 1, 3 and 10 minutes old, on every stored range; and with no live
            // reading at all
            if (data != null && stem == "status-day")
                foreach (int age in new[] { 60, 180, 600 })
                    foreach (var live in new[] { true, false })
                    {
                        var d = data.DeepClone(); double t = (d["status"]?["ts"]?.GetValue<double>() ?? 0) + age; var s = d["status"] as JsonObject;
                        s["ts"] = t;
                        if (live)
                        {
                            s["gpu"] = 7; s["ram"]["pct"] = 85.4; s["cpu_total"] = 40.2;
                            var steps = new JsonArray(); for (int i = 44; i >= 0; i--) { double t0 = Math.Floor(t / 20) * 20 - i * 20; steps.Add(new JsonArray(t0, 40 + i % 5, 30, 55, 85, 7, 10, 0)); }
                            s["steps"] = steps;
                        }
                        else { s.Remove("cpu_total"); s.Remove("ram"); }
                        d = JsonNode.Parse(d.ToJsonString()); // numbers as the engine's reply has them
                        foreach (var range in live ? new[] { 1, 2, 3 } : new[] { 1 }) { RenderOne(d, false, Tokens.WindowW, 96, 0, Path.Combine(dir, $"{stem}-labels-{age}s-old-{(live ? "live" : "none")}-{Ranges[range].Word}.png"), false, range); n++; }
                    }
            // the busy card's other ranges (Live 6m, 24h, 7d; 1h is the default above), light and dark at both widths
            if (data != null && (stem == "status-day" || stem == "live"))
                foreach (var range in new[] { 0, 2, 3 })
                    foreach (var theme in new[] { "light", "dark" })
                        foreach (var w in new[] { Tokens.WindowW, Tokens.NarrowW })
                        { RenderOne(data, theme == "dark", w, 96, 0, Path.Combine(dir, $"{stem}-overview-{Ranges[range].Word.Replace(" ", "").ToLowerInvariant()}-{theme}-{w}.png"), false, range); n++; }
            // a process row opened (the first one no protection keeps from rules): Always prioritize and Never touch; the
            // What's impacted row of an app with a rule: Never touch and Remove rule. Light and dark at both widths
            if (data != null && stem == "status")
                foreach (var theme in new[] { "light", "dark" })
                    foreach (var w in new[] { Tokens.WindowW, Tokens.NarrowW })
                    { RenderOne(data, theme == "dark", w, 96, 0, Path.Combine(dir, $"{stem}-overview-row-open-{theme}-{w}.png"), false, 1, true); n++; }
            // the Your rules states besides the filled one: no rules yet (the page and the Overview card, from
            // ui/fixtures/rules-empty.json, the CLI's reply on an empty install) and a refused add (ui/fixtures/rule-refused.json,
            // the CLI's refusal of a protected name, shown in the page's own words)
            if (data != null && stem == "status" && fdir != null && File.Exists(Path.Combine(fdir, "rules-empty.json")))
            {
                var (full, imp, fullData) = (renderRules, renderImport, renderData);
                renderRules = JsonNode.Parse(File.ReadAllText(Path.Combine(fdir, "rules-empty.json"))) as JsonObject; renderImport = null;
                // no rules means no rule ever acted: the same data without the rule journal rows (probes/s17)
                string bare = renderData == null ? null : Path.Combine(dir, ".data-rules-empty");
                try
                {
                    if (bare != null) { CopyWithoutRules(renderData, bare); renderData = bare; }
                    foreach (var theme in new[] { "light", "dark" })
                        foreach (var w in new[] { Tokens.WindowW, Tokens.NarrowW })
                        {
                            RenderOne(data, theme == "dark", w, 96, 1, Path.Combine(dir, $"{stem}-your-rules-empty-{theme}-{w}.png")); n++;
                            RenderOne(data, theme == "dark", w, 96, 0, Path.Combine(dir, $"{stem}-overview-rules-empty-{theme}-{w}.png")); n++;
                        }
                }
                finally
                {
                    (renderRules, renderImport, renderData) = (full, imp, fullData);
                    if (bare != null && Directory.Exists(bare)) Directory.Delete(bare, true);
                }
            }
            if (data != null && stem == "status" && fdir != null && File.Exists(Path.Combine(fdir, "rule-refused.json")))
            {
                var no = JsonNode.Parse(File.ReadAllText(Path.Combine(fdir, "rule-refused.json"))) as JsonObject;
                var imp = renderImport; renderImport = null;
                foreach (var theme in new[] { "light", "dark" })
                    foreach (var w in new[] { Tokens.WindowW, Tokens.NarrowW })
                    {
                        RenderOne(data, theme == "dark", w, 96, 1, Path.Combine(dir, $"{stem}-your-rules-refused-{theme}-{w}.png"), tweak: x =>
                        { x.addName.Text = Str(no["exe"]); x.SayRules(RuleSay(Str(no["verb"]), Str(no["exe"]), false, Str(no["message"]))); }); n++;
                    }
                renderImport = imp;
            }
            // the CPU list with one program's timeline open (what Paceline did to it), all actions and changes only
            if (data != null && stem == "status-day")
                foreach (var only in new[] { false, true })
                    foreach (var theme in new[] { "light", "dark" })
                        foreach (var w in new[] { Tokens.WindowW, Tokens.NarrowW })
                        {
                            if (only && theme == "dark") continue;
                            RenderOne(data, theme == "dark", w, 96, 0, Path.Combine(dir, $"{stem}-overview-cpu-node{(only ? "-changes" : "")}-{theme}-{w}.png"), false, 1, openProc: "node.exe", changesOnly: only); n++;
                        }
            // Settings > Updates in every state, from ui/fixtures/update/<state>.json next to the status fixture (a saved
            // state\update-status.json and state\update.json pair): light and dark at both widths, light at 150%
            string upDir = fixture != null && fixture != "live" ? Path.Combine(Path.GetDirectoryName(Path.GetFullPath(fixture)), "update") : null;
            if (data != null && stem == "status" && Directory.Exists(upDir))
            {
                foreach (var f in Directory.GetFiles(upDir, "*.json").OrderBy(x => x, StringComparer.Ordinal))
                {
                    var o = JsonNode.Parse(File.ReadAllText(f)) as JsonObject;
                    Updates.Fixture = UpdateInfo.From(o?["status"] as JsonObject, o?["state"] as JsonObject, "stable", Num(data["status"]?["ts"]) ?? 0);
                    string uname = Path.GetFileNameWithoutExtension(f);
                    // the tray in this state: its menu items as shown, and the icon (with the ready dot when ready)
                    {
                        var tw = new MainWindow(true); var menu = tw.BuildTrayMenu(); tw.upNow = Updates.Fixture; tw.TrayUpdate(Updates.Fixture);
                        var lines = menu.Items.OfType<WF.ToolStripItem>().Where(i => i.Available).Select(i => i is WF.ToolStripSeparator ? "----" : i.Text + (i.Enabled ? "" : " (disabled)")).ToList();
                        lines.Insert(0, "icon: " + (Updates.Fixture.IsReady ? "with the update dot" : "plain"));
                        File.WriteAllLines(Path.Combine(dir, $"{stem}-update-{uname}-tray.txt"), lines);
                        using var plain = MakeIcon(); using var ic = Updates.Fixture.IsReady ? DotIcon(plain) : (SD.Icon)plain.Clone();
                        using var bmp = ic.ToBitmap(); bmp.Save(Path.Combine(dir, $"{stem}-update-{uname}-tray.png"), SD.Imaging.ImageFormat.Png);
                        // the tray menu itself as drawn by Windows Forms (laid out offscreen, never shown)
                        TrayMenuPng(menu, Path.Combine(dir, $"{stem}-update-{uname}-tray-menu.png")); n++;
                        menu.Dispose(); tw.Close();
                    }
                    foreach (var theme in new[] { "light", "dark" })
                        foreach (var (w, dpi) in variants)
                        {
                            if (dpi > 96 && theme == "dark") continue;
                            RenderOne(data, theme == "dark", w, dpi, Array.IndexOf(PageNames, "Settings"), Path.Combine(dir, $"{stem}-update-{uname}-{theme}-{w}{(dpi > 96 ? "@150" : "")}.png")); n++;
                        }
                    // the smallest window (its page, without the frame and the scroll bar), and notes longer than the short form
                    // with Show all pressed
                    RenderOne(data, false, SmallestPage, 96, Array.IndexOf(PageNames, "Settings"), Path.Combine(dir, $"{stem}-update-{uname}-light-{SmallestPage}.png")); n++;
                    if (FirstLines(Updates.Fixture.Notes).Length < Updates.Fixture.Notes.Length)
                        foreach (var (theme, w) in new[] { ("light", Tokens.WindowW), ("dark", SmallestPage) })
                        { RenderOne(data, theme == "dark", w, 96, Array.IndexOf(PageNames, "Settings"), Path.Combine(dir, $"{stem}-update-{uname}-all-{theme}-{w}.png"), tweak: x => { x.upNotesAll = true; x.DrawNotes(x.upNow.Notes); }); n++; }
                }
                Updates.Fixture = null;
            }
            // the Games view's other states (design gate J-D2): no game seen yet (ui/fixtures/games-empty.json, the CLI's
            // reply on an empty install), the list not read yet (no reply), a refused choice (ui/fixtures/games-refused.json,
            // the CLI's refusal when config.json is unreadable); and the Overview with every attention card dismissed
            if (data != null && stem == "status" && fdir != null)
            {
                var gfull = renderGames;
                var refused = File.Exists(Path.Combine(fdir, "games-refused.json")) ? JsonNode.Parse(File.ReadAllText(Path.Combine(fdir, "games-refused.json"))) as JsonObject : null;
                try
                {
                    foreach (var theme in new[] { "light", "dark" })
                        foreach (var w in new[] { Tokens.WindowW, Tokens.NarrowW })
                        {
                            int gp = Array.IndexOf(PageNames, "Games");
                            if (File.Exists(Path.Combine(fdir, "games-empty.json")))
                            {
                                renderGames = JsonNode.Parse(File.ReadAllText(Path.Combine(fdir, "games-empty.json"))) as JsonObject;
                                RenderOne(data, theme == "dark", w, 96, gp, Path.Combine(dir, $"{stem}-games-empty-{theme}-{w}.png")); n++;
                            }
                            renderGames = null;
                            RenderOne(data, theme == "dark", w, 96, gp, Path.Combine(dir, $"{stem}-games-unread-{theme}-{w}.png")); n++;
                            renderGames = gfull;
                            if (refused != null)
                            { RenderOne(data, theme == "dark", w, 96, gp, Path.Combine(dir, $"{stem}-games-refused-{theme}-{w}.png"), tweak: x => x.SayGames(false, Str(refused["how"]), Str(refused["exe"]), Str(refused["message"]))); n++; }
                            renderDismissAll = true;
                            try { RenderOne(data, theme == "dark", w, 96, 0, Path.Combine(dir, $"{stem}-overview-attention-clear-{theme}-{w}.png")); n++; }
                            finally { renderDismissAll = false; }
                        }
                }
                finally { renderGames = gfull; }
            }
            // the owner-named states the views above do not reach (design gate J-D3/J-D9), light and dark at both widths
            if (data != null && stem == "status")
            {
                var mem = renderMemory;
                foreach (var theme in new[] { "light", "dark" })
                    foreach (var w in new[] { Tokens.WindowW, Tokens.NarrowW })
                    {
                        // the CPU list with python.exe opened: its "Your jobs" chip, the path-why text and its timeline
                        RenderOne(data, theme == "dark", w, 96, 0, Path.Combine(dir, $"{stem}-overview-cpu-python-{theme}-{w}.png"), false, 1, openProc: "python.exe"); n++;
                        // the range pills in their four looks at once (hover, focus, selected, plain), rotated over four renders so
                        // every pill is drawn in every look; each pill's box in each look goes to a .sizes.txt with the verdict
                        var sizes = new System.Collections.Generic.List<(string Pill, string Look, double W, double H)>();
                        for (int r = 0; r < Ranges.Length; r++)
                        {
                            RenderOne(data, theme == "dark", w, 96, 0, Path.Combine(dir, $"{stem}-overview-pills-{Ranges[r].Word.Replace(" ", "").ToLowerInvariant()}-{theme}-{w}.png"), false, r, tweak: x => PillLooks(x, r), after: x => sizes.AddRange(PillSizes(x, r))); n++;
                        }
                        var same = sizes.GroupBy(s => s.Pill).Select(g => (g.Key, Looks: g.Select(s => s.Look).Distinct().Count(), One: g.Select(s => $"{s.W:0.##}x{s.H:0.##}").Distinct().Count() == 1)).ToList();
                        File.WriteAllLines(Path.Combine(dir, $"{stem}-overview-pills-{theme}-{w}.sizes.txt"), sizes.Select(s => $"{s.Pill}\t{s.Look}\t{s.W:0.##} x {s.H:0.##}")
                            .Append(same.All(s => s.One && s.Looks == 4) ? "every pill keeps one box in all 4 looks" : "BOX CHANGES: " + string.Join(", ", same.Where(s => !s.One || s.Looks < 4).Select(s => s.Key))));
                        // Memory before its one-time admin setup (the helper not installed)
                        if (mem != null)
                        {
                            renderMemory = JsonNode.Parse(mem.ToJsonString()) as JsonObject; renderMemory["helper"] = false; renderMemory.Remove("helper_status");
                            RenderOne(data, theme == "dark", w, 96, Array.IndexOf(PageNames, "Plugins"), Path.Combine(dir, $"{stem}-plugins-memory-setup-{theme}-{w}.png")); n++;
                            renderMemory = mem;
                        }
                    }
            }
            Console.WriteLine($"rendered {n} views into {dir}");
            return 0;
        }
        // render: the range pills shown in each look their template gives (hover border, keyboard focus ring), set by hand
        // because an offscreen render has no mouse or keyboard
        // the look of pill i when range r is selected: r selected, r+1 hover, r+2 focus, r+3 plain
        static string PillLook(int i, int r) => ((i - r + Ranges.Length) % Ranges.Length) switch { 0 => "selected", 1 => "hover", 2 => "focus", _ => "plain" };
        static void PillLooks(MainWindow x, int r)
        {
            var pills = RangePills(x);
            for (int i = 0; i < pills.Count; i++)
            {
                pills[i].ApplyTemplate();
                string look = PillLook(Array.FindIndex(Ranges, z => z.Word == pills[i].Content as string), r);
                if (look == "hover" && pills[i].Template.FindName("b", pills[i]) is System.Windows.Controls.Border hb) hb.BorderBrush = (Brush)x.FindResource("c.t2");
                if (look == "focus" && pills[i].Template.FindName("ring", pills[i]) is System.Windows.Controls.Border fr) fr.BorderBrush = (Brush)x.FindResource("c.acc");
            }
        }
        static System.Collections.Generic.List<System.Windows.Controls.Primitives.ToggleButton> RangePills(MainWindow x) =>
            Descendants<System.Windows.Controls.Primitives.ToggleButton>(x.page).Where(b => b.Template == segT && Ranges.Any(r => r.Word == b.Content as string)).ToList();
        static System.Collections.Generic.IEnumerable<(string, string, double, double)> PillSizes(MainWindow x, int r) =>
            RangePills(x).Select(b => ((string)b.Content, PillLook(Array.FindIndex(Ranges, z => z.Word == b.Content as string), r), b.ActualWidth, b.ActualHeight)).ToList();
        // the tray menu drawn to a PNG: laid out at its natural size and painted offscreen (never shown)
        static void TrayMenuPng(WF.ContextMenuStrip menu, string png)
        {
            menu.PerformLayout();
            var sz = menu.GetPreferredSize(SD.Size.Empty);
            menu.Size = sz;
            using var bmp = new SD.Bitmap(Math.Max(1, sz.Width), Math.Max(1, sz.Height));
            menu.DrawToBitmap(bmp, new SD.Rectangle(0, 0, bmp.Width, bmp.Height));
            bmp.Save(png, SD.Imaging.ImageFormat.Png);
            Console.WriteLine($"rendered {png} {bmp.Width}x{bmp.Height}");
        }
        // render check (PACELINE_RENDER_TEXT=1): every shown text with its box, CUT when a one-line text is wider than its box
        // or its box runs past the right edge of any element it sits in (a line in a horizontal
        // StackPanel was as wide as its text and ran past the card's edge; its own box fit its text, so the old check
        // passed). Every share bar: BAR with its track colour, the colour it is drawn on (the nearest filled ancestor) and
        // their contrast, LOST under 1.15 (the track vanished into an opened row's fill).
        internal static double Lum(Color c)
        {
            static double ch(byte v) { double s = v / 255.0; return s <= 0.03928 ? s / 12.92 : Math.Pow((s + 0.055) / 1.055, 2.4); }
            return 0.2126 * ch(c.R) + 0.7152 * ch(c.G) + 0.0722 * ch(c.B);
        }
        internal static double Contrast(Color a, Color b) { double x = Lum(a), y = Lum(b); return (Math.Max(x, y) + 0.05) / (Math.Min(x, y) + 0.05); }
        static Color? Fill(DependencyObject d) => (d switch { System.Windows.Controls.Border b => b.Background, System.Windows.Controls.Panel p => p.Background, System.Windows.Controls.Control c => c.Background, _ => null }) is SolidColorBrush s && s.Color.A > 0 && s.Opacity > 0 ? s.Color : null;
        static void TextDump(FrameworkElement root, string path)
        {
            var sb = new System.Text.StringBuilder();
            // the right edge of the tightest ancestor box (root coordinates) a text sits in
            double Edge(FrameworkElement t)
            {
                double e = root.ActualWidth;
                for (var a = VisualTreeHelper.GetParent(t); a != null && a != root; a = VisualTreeHelper.GetParent(a))
                    if (a is FrameworkElement fe && fe.ActualWidth > 0 && fe is not System.Windows.Controls.ScrollContentPresenter)
                        e = Math.Min(e, fe.TranslatePoint(new Point(fe.ActualWidth, 0), root).X);
                return e;
            }
            static string t0(DependencyObject d) => d is System.Windows.Controls.TextBlock tb ? (!string.IsNullOrEmpty(tb.Text) ? tb.Text : string.Concat(tb.Inlines.OfType<System.Windows.Documents.Run>().Select(r => r.Text))) : null;
            void Walk(DependencyObject d)
            {
                if (d is UIElement u && u.Visibility != Visibility.Visible) return;
                // a text built from runs (Inlines) has an empty Text: its runs' text instead
                string tx = t0(d);
                if (d is System.Windows.Controls.TextBlock t && t.ActualWidth > 0 && !string.IsNullOrEmpty(tx))
                {
                    var p = t.TranslatePoint(new Point(0, 0), root);
                    var ft = new FormattedText(tx, System.Globalization.CultureInfo.CurrentCulture, FlowDirection.LeftToRight, new Typeface(t.FontFamily, t.FontStyle, t.FontWeight, t.FontStretch), t.FontSize, Brushes.Black, 1.0);
                    bool cut = t.TextWrapping == TextWrapping.NoWrap && ft.WidthIncludingTrailingWhitespace > t.ActualWidth + 0.5
                        || p.X + t.ActualWidth > Edge(t) + 0.5;
                    sb.AppendLine($"{(cut ? "CUT " : "")}{p.X:0},{p.Y:0} w{t.ActualWidth:0} | {tx}");
                }
                if (d is ShareBar bar && bar.ActualWidth > 0 && bar.TrackBrush is SolidColorBrush tk)
                {
                    Color bg = Colors.White;
                    for (var a = VisualTreeHelper.GetParent(bar); a != null; a = VisualTreeHelper.GetParent(a)) if (Fill(a) is Color c) { bg = c; break; }
                    double k = Contrast(tk.Color, bg);
                    var p = bar.TranslatePoint(new Point(0, 0), root);
                    sb.AppendLine($"BAR{(k < 1.15 ? " LOST" : "")} {p.X:0},{p.Y:0} w{bar.ActualWidth:0} track={tk.Color} on={bg} contrast={k.ToString("0.00", System.Globalization.CultureInfo.InvariantCulture)}");
                }
                // the busy chart's end labels (CPU and RAM now): OVERLAP when two boxes touch, CUT when one runs out of the chart
                if (d is RangeChart rc && rc.ActualWidth > 0)
                {
                    var p0 = rc.TranslatePoint(new Point(0, 0), root);
                    for (int i = 0; i < rc.EndLabels.Count; i++)
                    {
                        var b = rc.EndLabels[i].Box;
                        bool over = rc.EndLabels.Where((o, j) => j != i).Any(o => o.Box.IntersectsWith(b));
                        bool outside = b.Right > rc.ActualWidth + 0.5 || b.Top < -0.5 || b.Bottom > rc.ActualHeight + 0.5;
                        sb.AppendLine($"CHART-LABEL{(over ? " OVERLAP" : "")}{(outside ? " CUT" : "")} {p0.X + b.X:0},{p0.Y + b.Y:0} w{b.Width:0} h{b.Height:0} | {rc.EndLabels[i].Text}");
                    }
                }
                // its gaps' labels, inside the plot
                if (d is RangeChart gc && gc.ActualWidth > 0)
                {
                    var p2 = gc.TranslatePoint(new Point(0, 0), root);
                    foreach (var (text, b, ga, gb) in gc.GapLabels) sb.AppendLine($"CHART-GAP{(b.X < ga - 0.5 || b.Right > gb + 0.5 ? " OUTSIDE" : "")} {p2.X + b.X:0},{p2.Y + b.Y:0} w{b.Width:0} h{b.Height:0} | {text}");
                }
                // a tagged box ("dump:<name>"): where it is and the height its content asks for
                if (d is FrameworkElement tf && tf.Tag is string tg && tg.StartsWith("dump:", StringComparison.Ordinal) && tf.ActualWidth > 0)
                {
                    var p1 = tf.TranslatePoint(new Point(0, 0), root);
                    sb.AppendLine($"BOX {tg.Substring(5)} {p1.X:0},{p1.Y:0} w{tf.ActualWidth:0} h{tf.DesiredSize.Height:0}");
                }
                for (int i = 0; i < VisualTreeHelper.GetChildrenCount(d); i++) Walk(VisualTreeHelper.GetChild(d, i));
            }
            Walk(root);
            File.WriteAllText(path, sb.ToString());
        }
        // render: ui/fixtures/bus.json next to the status fixture (a saved GET /signals reply)
        static JsonObject renderBus; static string renderData;

        // a copy of a data dir whose journal holds no row from the rules part (render only)
        static void CopyWithoutRules(string from, string to)
        {
            Directory.CreateDirectory(to);
            foreach (var f in Directory.GetFiles(from))
            {
                string dest = Path.Combine(to, Path.GetFileName(f));
                if (!f.EndsWith(".jsonl", StringComparison.OrdinalIgnoreCase)) { File.Copy(f, dest, true); continue; }
                File.WriteAllLines(dest, File.ReadLines(f).Where(l =>
                {
                    try { return Str(JsonNode.Parse(l)?["feature"]) != "rules"; } catch (System.Text.Json.JsonException) { return true; }
                }));
            }
            foreach (var d in Directory.GetDirectories(from)) CopyWithoutRules(d, Path.Combine(to, Path.GetFileName(d)));
        }
        // render --fixture live: the running hub's bus now (GET /signals), so the plugins show what they really do
        static JsonObject LiveBus()
        {
            try { using var h = new System.Net.Http.HttpClient { Timeout = TimeSpan.FromSeconds(2) }; return JsonNode.Parse(h.GetStringAsync($"http://127.0.0.1:{Bus.ReadPort()}/signals").GetAwaiter().GetResult()) as JsonObject; }
            catch { return null; }
        }
        static JsonObject BusFixture(string fixture)
        {
            try { var p = Path.Combine(Path.GetDirectoryName(Path.GetFullPath(fixture)), "bus.json"); return File.Exists(p) ? JsonNode.Parse(File.ReadAllText(p)) as JsonObject : null; } catch { return null; }
        }
        static void RenderOne(JsonNode data, bool dark, double width, double dpi, int page, string png, bool off = false, int range = 1, bool openRow = false, Action<MainWindow> tweak = null, string openProc = null, bool changesOnly = false, Action<MainWindow> after = null)
        {
#pragma warning disable WPF0001
            Application.Current.ThemeMode = dark ? ThemeMode.Dark : ThemeMode.Light;
#pragma warning restore WPF0001
            var w = new MainWindow(true);
            w.ApplyTheme(dark);
            var root = w.page;
            void Layout()
            {
                root.Measure(new Size(width, double.PositiveInfinity));
                root.Arrange(new Rect(0, 0, width, root.DesiredSize.Height));
                root.UpdateLayout();
            }
            Layout();
            w.ovDataDir = renderData; w.ovSwitch = !off; w.SetRange(range);
            if (openProc != null) { w.openProcs.Add(openProc); w.procChangesOnly = changesOnly; }
            if (data != null && !off)
            {
                w.nowOverride = Num(data["status"]?["ts"]); w.everOk = true; w.lastOk = DateTime.UtcNow;
                w.Apply(data); w.bootOn = true; w.bootSw.IsChecked = true; w.ovStatus = data;
                w.DrawUpdates(Updates.Read(w.Now)); // "Last checked" against the fixture's clock
                w.ageText.Text = "updated 1s ago";
            }
            else { w.Offline(true); if (data != null) { w.nowOverride = Num(data["status"]?["ts"]); w.bootOn = true; } }
            w.ShowPage(page);
            if (data != null) w.RefreshPlugins(renderBus, true);
            // the busy list's first process opened (what Paceline did to it, and its rule actions)
            var guarded = (renderRules?["protected"] as JsonArray)?.Select(x => Str(x)).ToHashSet(StringComparer.OrdinalIgnoreCase) ?? new System.Collections.Generic.HashSet<string>();
            if (openRow && renderProcs?.Groups.FirstOrDefault(g => g.Name.Contains('.') && !guarded.Contains(g.Name)) is ProcGroup g0) w.openProcs.Add(g0.Name);
            w.OverviewTick().GetAwaiter().GetResult(); // headless: reads its files at once, never awaits
            tweak?.Invoke(w);
            if (page == PageNames.Length - 1) { Layout(); var first = Descendants<System.Windows.Controls.Primitives.ToggleButton>(w.log).FirstOrDefault(); if (first != null) { first.IsChecked = true; first.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent)); } }
            Layout(); Layout();
            after?.Invoke(w);
            double h = Math.Ceiling(root.ActualHeight);
            var rtb = new RenderTargetBitmap((int)Math.Ceiling(width * dpi / 96), (int)Math.Ceiling(h * dpi / 96), dpi, dpi, PixelFormats.Pbgra32);
            rtb.Render(root);
            var enc = new PngBitmapEncoder(); enc.Frames.Add(BitmapFrame.Create(rtb));
            using (var fs = File.Create(png)) enc.Save(fs);
            Console.WriteLine($"rendered {png} {rtb.PixelWidth}x{rtb.PixelHeight}");
            if (Environment.GetEnvironmentVariable("PACELINE_RENDER_TEXT") == "1") TextDump(root, png + ".txt");
            w.Close();
        }
    }
}
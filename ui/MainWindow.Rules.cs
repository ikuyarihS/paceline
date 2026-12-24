// Your rules.
// The page has the owner's three goals as three
// switches with what each did in the last hour, the rules as plain rows (app, what it gets, since when, last applied,
// running now) with add, edit and remove, and the rules import from an .ini file with a dry-run preview. Process rows on the
// Overview (the busy list and What's impacted) carry the same one-click actions: Always prioritize, Never touch,
// Remove rule. Every change goes through paceline.exe (Rules.cs), so the engine's validated config apply path writes it.
using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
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
        // render: ui/fixtures/rules.json (a saved `paceline rules --json`) and import-preview.json (`paceline import --json`)
        internal static JsonObject renderRules, renderImport;
        JsonObject rulesData; DateTime rulesReadAt = DateTime.MinValue; bool rulesReading, rulesBusy; int rulesStamp;
        string rulesKey = "", editing;
        readonly StackPanel goalRows = new(), ruleList = new(), iniBox = new(), ovRules = new();
        readonly TextBlock goalsSub = Txt("", Tokens.FsSm, "t2"), rulesSub = Txt("", Tokens.FsSm, "t2"), rulesSay = Txt("", Tokens.FsSm, "t1", true), iniSub = Txt("", Tokens.FsSm, "t2");
        readonly TextBox iniPath = new() { MinHeight = 32, VerticalContentAlignment = VerticalAlignment.Center };
        readonly ComboBox addName = new() { IsEditable = true, MinHeight = 32, VerticalContentAlignment = VerticalAlignment.Center };
        readonly Dictionary<string, ToggleButton> goalSw = new();
        readonly Dictionary<string, TextBlock> goalDid = new();
        JsonObject iniPreview; string iniError;

        static readonly (string Key, string Name, string Desc)[] Goals =
        {
            ("smooth", "Keep the app in front smooth", "When the PC is busy, Paceline calms the busiest background apps a little, and undoes it on its own when they settle or come to the front."),
            ("cores", "Use cores efficiently", "Your prioritized apps run on the fast cores; when the CPU has two kinds of cores, calmed background apps run on the efficiency cores."),
            ("prioritize", "Prioritize my games and listed apps", "Your rules below act: High priority, the best cores and never slowed. Off undoes them at once."),
        };
        Button addAlways;
        // one primary action per screen: the add button is filled unless an import preview's "Add N rules" is
        void OnePrimary(bool previewOpen) { if (addAlways != null) addAlways.Template = (previewOpen ? SecondaryButton("") : PrimaryButton("")).Template; }
        // what the page says after a row or add action: one place for the words, the render of a refused add uses it too
        internal static string RuleSay(string verb, string exe, bool ok, string message) =>
            !ok ? $"Not saved: {message}"
            : verb == "always" ? $"{exe} is always prioritized: High priority, the best cores, never slowed. It applies within seconds."
            : verb == "never" ? $"No rule changes {exe} from now on, and Paceline never slows it."
            : $"Rule for {exe} removed. Paceline undoes what the rule set.";
        static string OriginWord(string from) => from switch { "imported" => "imported", "app" => "added here", "list" => "Never touch list", _ => "from config.json" };

        FrameworkElement BuildRulesPage()
        {
            var page = new StackPanel();
            goalsSub.Margin = new Thickness(0, -Tokens.Sp2, 0, Tokens.Sp3);
            goalsSub.Text = "Each switch acts at once. Off undoes what it changed.";
            foreach (var (key, name, desc) in Goals)
            {
                var sw = Switch(name); string k = key;
                sw.Click += async (s, e) => await SetGoal(k, sw.IsChecked == true);
                var did = Txt("", Tokens.FsSm, "t1"); did.Margin = new Thickness(0, Tokens.Sp1, 0, 0);
                AutomationProperties.SetLiveSetting(did, AutomationLiveSetting.Polite);
                goalSw[key] = sw; goalDid[key] = did;
                var g = new Grid { Margin = new Thickness(0, 0, 0, Tokens.Sp4) };
                g.ColumnDefinitions.Add(new ColumnDefinition()); g.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
                var sp = new StackPanel { Margin = new Thickness(0, 0, Tokens.Sp4, 0) };
                sp.Children.Add(Txt(name, Tokens.FsMd, "t1", true)); sp.Children.Add(Txt(desc, Tokens.FsSm, "t2")); sp.Children.Add(did);
                g.Children.Add(sp); Grid.SetColumn(sw, 1); sw.VerticalAlignment = VerticalAlignment.Top; g.Children.Add(sw);
                goalRows.Children.Add(g);
            }
            page.Children.Add(Gap(Card("Your three goals", goalsSub, goalRows)));

            // add by exe name, with the running processes as the picker (game launchers and anti-cheat services included)
            rulesSub.Margin = new Thickness(0, -Tokens.Sp2, 0, Tokens.Sp3);
            AutomationProperties.SetName(addName, "App to add: type its exe name or pick a running process");
            // the one filled button of the page: Always prioritize, or "Add N rules" while an import preview is open (DrawIni)
            addAlways = PrimaryButton("Always prioritize"); addAlways.Click += async (s, e) => await RuleAct("always", addName.Text);
            var addNever = SecondaryButton("Never touch"); addNever.Click += async (s, e) => await RuleAct("never", addName.Text);
            // the name box on its own line, the two actions under it (one left edge at every width)
            var add = new StackPanel();
            var addBtns = new WrapPanel { Margin = new Thickness(0, Tokens.Sp2, 0, 0) };
            addNever.Margin = new Thickness(Tokens.Sp2, 0, 0, 0);
            addBtns.Children.Add(addAlways); addBtns.Children.Add(addNever);
            add.Children.Add(addName); add.Children.Add(addBtns);
            var addLabel = Txt("Add an app", Tokens.FsSm, "t1", true); addLabel.Margin = new Thickness(0, 0, 0, Tokens.Sp1);
            var addHint = Txt("Type its exe name (game.exe) or pick one that runs now; game launchers and their services count too. Protected Windows and anti-cheat processes are refused, with the reason.", Tokens.FsXs, "t2");
            addHint.Margin = new Thickness(0, Tokens.Sp1, 0, Tokens.Sp3);
            rulesSay.Margin = new Thickness(0, 0, 0, Tokens.Sp3); rulesSay.Visibility = Visibility.Collapsed;
            AutomationProperties.SetLiveSetting(rulesSay, AutomationLiveSetting.Polite);
            page.Children.Add(Gap(Card("Your rules", rulesSub, addLabel, add, addHint, rulesSay, ruleList)));

            // rules import: pick an .ini file of process control rules, preview (dry run), then apply
            iniSub.Margin = new Thickness(0, -Tokens.Sp2, 0, Tokens.Sp3);
            iniSub.Text = "Reads process control rules from an .ini file and shows the rules it would add. Nothing changes until you add them.";
            AutomationProperties.SetName(iniPath, "Rules file (.ini)");
            var choose = SecondaryButton("Choose file"); choose.Click += (s, e) => IniChoose();
            var preview = SecondaryButton("Preview"); preview.Click += async (s, e) => await IniRun(false);
            var row = new StackPanel();
            var pathLabel = Txt("Rules file (.ini)", Tokens.FsSm, "t1", true); pathLabel.Margin = new Thickness(0, 0, 0, Tokens.Sp1);
            var iniBtns = new WrapPanel { Margin = new Thickness(0, Tokens.Sp2, 0, 0) };
            choose.Margin = new Thickness(Tokens.Sp2, 0, 0, 0);
            iniBtns.Children.Add(preview); iniBtns.Children.Add(choose);
            row.Children.Add(pathLabel); row.Children.Add(iniPath); row.Children.Add(iniBtns);
            iniBox.Margin = new Thickness(0, Tokens.Sp3, 0, 0);
            page.Children.Add(Gap(Card("Import rules from .ini file", iniSub, row, iniBox)));
            return page;
        }

        // the Overview's card: the three goals in one line each and the rules count, with the way to the page
        Border BuildRulesCard()
        {
            var open = SecondaryButton("Open Your rules"); open.Click += (s, e) => ShowPage(1); open.Margin = new Thickness(0, Tokens.Sp3, 0, 0);
            return Gap(Card("Your rules and goals", ovRules, open));
        }

        // ---------- data ----------
        // each read starts paceline.exe: at once when a settings file changed, else every 30 s
        string rulesOf = "", gamesOf = "";
        static string SettingsStamp() => string.Join("|", new[] { "config.json", "goals.json", "state.json" }.Select(f => { try { return System.IO.File.GetLastWriteTimeUtc(System.IO.Path.Combine(Engine.Root, "data", f)).Ticks; } catch { return 0L; } }));
        async Task RulesTick(bool force = false)
        {
            if (headless) { rulesData = renderRules; iniPreview ??= renderImport; }
            // the CLI read runs only while the window is on screen (never from the tray), or when forced
            else if (force || !rulesReading && IsVisible && WindowState != WindowState.Minimized && (DateTime.UtcNow - rulesReadAt).TotalSeconds >= (SettingsStamp() != rulesOf ? 1 : 30))
            {
                rulesReading = true; rulesOf = SettingsStamp();
                try { var d = await Task.Run(Rules.List); if (d != null) rulesData = d; }
                catch { }
                finally { rulesReading = false; rulesReadAt = DateTime.UtcNow; }
            }
            DrawRules();
        }
        JsonObject RuleFor(string exe) =>
            (rulesData?["rules"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault(r => string.Equals(Str(r["name"]), exe, StringComparison.OrdinalIgnoreCase));

        void SayRules(string t)
        {
            rulesSay.Text = t; rulesSay.Visibility = string.IsNullOrEmpty(t) ? Visibility.Collapsed : Visibility.Visible;
            OvSay(t);
        }

        async Task RuleAct(string verb, string raw)
        {
            string exe = (raw ?? "").Trim();
            if (exe.Length == 0) { SayRules("Type an app name or pick one first."); return; }
            if (rulesBusy) return;
            rulesBusy = true;
            try
            {
                var r = await Task.Run(() => verb == "always" ? Rules.Always(exe) : verb == "never" ? Rules.Never(exe) : Rules.Remove(exe));
                SayRules(RuleSay(verb, exe, r.Ok, r.Message));
                if (r.Ok && verb != "remove") addName.Text = "";
                await RulesTick(true);
            }
            finally { rulesBusy = false; }
        }
        async Task SetGoal(string key, bool on)
        {
            if (rulesBusy) return;
            rulesBusy = true;
            try
            {
                var r = await Task.Run(() => Rules.Goal(key, on));
                string name = Goals.First(g => g.Key == key).Name;
                SayRules(r.Ok ? $"{name}: {(on ? "on" : "off, and what it changed is undone")}." : $"Not saved: {r.Message}");
                await RulesTick(true);
            }
            finally { rulesBusy = false; }
        }
        async Task SaveEdit(string exe, string priority, bool fast, bool neverSlowed)
        {
            if (rulesBusy) return;
            rulesBusy = true;
            try
            {
                string cores = fast ? Str(rulesData?["best_cpu_set"]) ?? "ALL" : "";
                var r = await Task.Run(() => Rules.Edit(exe, priority, cores, neverSlowed));
                SayRules(r.Ok ? $"Rule for {exe} saved." : $"Not saved: {r.Message}");
                if (r.Ok) editing = null;
                await RulesTick(true);
            }
            finally { rulesBusy = false; }
        }

        void IniChoose()
        {
            string cur = iniPath.Text?.Trim() ?? "";
            var dlg = new Microsoft.Win32.OpenFileDialog { Title = "Import rules from .ini file", Filter = "Rules file (*.ini)|*.ini|All files|*.*", FileName = Path.GetFileName(cur) };
            try { var dir = Path.GetDirectoryName(cur); if (!string.IsNullOrEmpty(dir) && Directory.Exists(dir)) dlg.InitialDirectory = dir; } catch { }
            if (dlg.ShowDialog(this) == true) { iniPath.Text = dlg.FileName; iniPreview = null; iniError = null; DrawIni(); }
        }
        async Task IniRun(bool apply)
        {
            string ini = iniPath.Text?.Trim() ?? "";
            if (!File.Exists(ini)) { iniPreview = null; iniError = $"No file at {ini}. Choose your rules .ini file."; DrawIni(); return; }
            if (rulesBusy) return;
            rulesBusy = true;
            try
            {
                var (d, err) = await Task.Run(() => Rules.Import(ini, apply));
                iniError = err;
                if (apply && err == null)
                {
                    int n = (d?["rules"] as JsonArray)?.Count ?? 0, x = (d?["never_touch"] as JsonArray)?.Count ?? 0;
                    SayRules($"Imported from the .ini file: {Format.Count(n, "rule")}{(x > 0 ? $" and {Format.Count(x, "Never touch entry")}" : "")}. They are on your list, labeled imported.");
                    iniPreview = null;
                    await RulesTick(true);
                }
                else iniPreview = d;
                DrawIni();
            }
            finally { rulesBusy = false; }
        }

        // ---------- drawing ----------
        void DrawRules()
        {
            var d = rulesData;
            string key = d?.ToJsonString() + editing + Narrow;
            if (key == rulesKey) return;
            rulesKey = key; rulesStamp++; ovImpKey = "";
            double now = Now;
            // goals; an unreadable goals.json keeps the last good goals and says so (never silently on)
            string gw = Str(d?["goals_warning"]);
            bool firstGoal = true;
            foreach (var (k, name, _) in Goals)
            {
                var g = (d?["goals"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault(x => Str(x["key"]) == k);
                goalSw[k].IsEnabled = g != null;
                goalSw[k].IsChecked = g?["on"]?.GetValue<bool>() ?? false;
                AutomationProperties.SetName(goalSw[k], $"{name}: {(goalSw[k].IsChecked == true ? "on" : "off")}");
                Act(goalDid[k], g == null ? "" : goalSw[k].IsChecked == true ? "On." : "Off.", (g == null ? "Waiting for paceline.exe to read your settings." : Str(g["did"])) + (gw != null && firstGoal ? $" Warning: {Cap(gw)}." : ""));
                firstGoal = false;
            }
            // rules
            ruleList.Children.Clear();
            var rows = (d?["rules"] as JsonArray)?.OfType<JsonObject>().ToList() ?? new List<JsonObject>();
            addName.ItemsSource = (d?["running"] as JsonArray)?.Select(x => Str(x)).Where(x => x != null).ToList();
            if (d == null)
            {
                rulesSub.Text = "Your rules could not be read: paceline.exe did not answer.";
                ruleList.Children.Add(EmptyState("Rules not read yet", "They show here once paceline.exe answers."));
            }
            else if (rows.Count == 0)
            {
                rulesSub.Text = "No rules yet. Add an app, use Always prioritize on a process on the Overview, or import rules from an .ini file.";
                ruleList.Children.Add(EmptyState("No rules yet", "An app you always prioritize gets High priority, the best cores and is never slowed."));
            }
            else
            {
                int run = rows.Count(r => r["running"]?.GetValue<bool>() == true), imported = rows.Count(r => Str(r["from"]) == "imported");
                rulesSub.Text = $"{Format.Count(rows.Count, "rule")}, {run} running now{(imported > 0 ? $", {imported} imported" : "")}. Best cores on this PC: {Str(d["best_cores"])}.";
                for (int i = 0; i < rows.Count; i++) ruleList.Children.Add(RuleRow(rows[i], now, i == rows.Count - 1));
            }
            // the Overview card
            ovRules.Children.Clear();
            foreach (var (k, name, _) in Goals)
            {
                var g = (d?["goals"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault(x => Str(x["key"]) == k);
                bool on = g?["on"]?.GetValue<bool>() ?? false;
                var line = new DockPanel { Margin = new Thickness(0, 0, 0, Tokens.Sp2) };
                var tag = StateTag(g == null ? "warn" : on ? "acc" : "ctrl", g == null ? "Unknown" : on ? "On" : "Off");
                ((FrameworkElement)tag).Width = 72; DockPanel.SetDock(tag, Dock.Left); line.Children.Add(tag);
                var t = Txt("", Tokens.FsSm, "t1"); Act(t, name + ":", g == null ? "not read yet." : Str(g["did"])); line.Children.Add(t);
                ovRules.Children.Add(line);
            }
            if (d != null)
            {
                int run = rows.Count(r => r["running"]?.GetValue<bool>() == true);
                var c = Txt(rows.Count == 0 ? "No rules yet. Open a process in the list above and pick Always prioritize." : $"{Format.Count(rows.Count, "rule")}: {string.Join(", ", rows.Take(4).Select(r => Str(r["name"])))}{(rows.Count > 4 ? " and more" : "")}. {run} of these apps run now.", Tokens.FsSm, "t2");
                c.Margin = new Thickness(0, Tokens.Sp1, 0, 0); ovRules.Children.Add(c);
            }
            DrawIni();
        }

        static string Cap(string s) => string.IsNullOrEmpty(s) ? s : char.ToUpperInvariant(s[0]) + s.Substring(1);
        FrameworkElement RuleRow(JsonObject r, double now, bool last)
        {
            string name = Str(r["name"]), kind = Str(r["kind"]), from = Str(r["from"]), added = Str(r["added"]);
            bool running = r["running"]?.GetValue<bool>() == true;
            double? lastTs = Num(r["last_applied"]);
            var gets = (r["gets"] as JsonArray)?.Select(x => Str(x)).Where(x => x != null).ToList() ?? new List<string>();
            var sp = new StackPanel();
            var top = new DockPanel();
            // the legend's words: acc = acting (a rule on a running app), pc = watched only, ctrl = off (not running)
            var runTag = StateTag(!running ? "ctrl" : kind == "never" ? "pc" : "acc", running ? "Running now" : "Not running"); DockPanel.SetDock(runTag, Dock.Right); top.Children.Add(runTag);
            var head = new WrapPanel();
            var n = Txt(name, Tokens.FsMd, "t1", true); n.TextWrapping = TextWrapping.NoWrap; n.TextTrimming = TextTrimming.CharacterEllipsis; n.VerticalAlignment = VerticalAlignment.Center;
            head.Children.Add(n); head.Children.Add(Chip(from == "imported" ? "pc" : "ctrl", OriginWord(from)));
            top.Children.Add(head);
            sp.Children.Add(top);
            string what = kind == "never" ? "Never touch: no rule changes it and Paceline never slows it" : gets.Count == 0 ? "Nothing set yet" : Cap(string.Join(", ", gets));
            var w = Txt(what, Tokens.FsSm, "t1"); w.Margin = new Thickness(0, Tokens.Sp1, 0, 0); sp.Children.Add(w);
            string since = added != null && DateTime.TryParseExact(added, "yyyy-MM-dd", CultureInfo.InvariantCulture, DateTimeStyles.None, out var day) ? $"Since {day.ToString("MMM d, yyyy", CultureInfo.CurrentCulture)}" : from == "list" ? "On the Never touch list" : "Written in config.json";
            string applied = kind == "never" ? "" : lastTs is double ts ? $"  |  Last applied {Format.Ago(ts, now)}" : "  |  Not applied yet: it acts when the app starts";
            var meta = Txt(since + applied, Tokens.FsXs, "t2"); meta.Margin = new Thickness(0, Tokens.Sp1, 0, 0); sp.Children.Add(meta);
            var acts = new WrapPanel { Margin = new Thickness(0, Tokens.Sp2, 0, 0) };
            if (kind != "never")
            {
                var edit = LinkButton(editing == name ? "Close editor" : "Edit"); edit.Click += (s, e) => { editing = editing == name ? null : name; DrawRules(); };
                acts.Children.Add(edit);
            }
            var rm = LinkButton("Remove rule"); rm.Click += async (s, e) => await RuleAct("remove", name);
            AutomationProperties.SetName(rm, $"Remove the rule for {name}");
            acts.Children.Add(rm);
            sp.Children.Add(acts);
            if (editing == name && kind != "never") sp.Children.Add(RuleEditor(r));
            var b = new Border { BorderThickness = new Thickness(0, 0, 0, last ? 0 : 1), Padding = new Thickness(0, Tokens.Sp3, 0, Tokens.Sp3), Child = sp };
            b.SetResourceReference(Border.BorderBrushProperty, "c.line");
            AutomationProperties.SetName(b, $"{name}, {OriginWord(from)}: {what}. {since}. {(running ? "Running now" : "Not running")}");
            return b;
        }
        FrameworkElement RuleEditor(JsonObject r)
        {
            string name = Str(r["name"]), pr = Str(r["priority"]) ?? "", cpu = Str(r["cpu_set"]) ?? "";
            var sp = new StackPanel { Margin = new Thickness(0, Tokens.Sp3, 0, 0) };
            var opts = new (string Key, string Word)[] { ("", "As Windows sets it"), ("normal", "Normal"), ("above_normal", "Above normal"), ("high", "High") };
            var prio = new ComboBox { MinWidth = 200, MinHeight = 32, HorizontalAlignment = HorizontalAlignment.Left };
            foreach (var o in opts) prio.Items.Add(o.Word);
            int sel = Array.FindIndex(opts, o => o.Key == pr); prio.SelectedIndex = sel >= 0 ? sel : 0;
            if (sel < 0 && pr.Length > 0) { prio.Items.Add(pr.Replace('_', ' ')); prio.SelectedIndex = prio.Items.Count - 1; }
            AutomationProperties.SetName(prio, $"Priority for {name}");
            var pl = Txt("Priority", Tokens.FsSm, "t1", true); pl.Margin = new Thickness(0, 0, 0, Tokens.Sp1);
            sp.Children.Add(pl); sp.Children.Add(prio);
            var fast = new CheckBox { Content = $"Run on the best cores ({Str(rulesData?["best_cores"]) ?? "all cores"})", IsChecked = cpu.Length > 0, Margin = new Thickness(0, Tokens.Sp3, 0, 0) };
            var calm = new CheckBox { Content = "Never slowed by background calming", IsChecked = r["never_slowed"]?.GetValue<bool>() == true, Margin = new Thickness(0, Tokens.Sp2, 0, 0) };
            sp.Children.Add(fast); sp.Children.Add(calm);
            var btns = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(0, Tokens.Sp3, 0, 0) };
            var save = PrimaryButton("Save"); var cancel = SecondaryButton("Cancel"); cancel.Margin = new Thickness(Tokens.Sp2, 0, 0, 0); cancel.IsCancel = true;
            save.Click += async (s, e) =>
            {
                string p = prio.SelectedIndex >= 0 && prio.SelectedIndex < opts.Length ? opts[prio.SelectedIndex].Key : pr;
                // a cpu set other than the best one (an imported LIST:) is kept when the box stays ticked
                bool keepOwn = fast.IsChecked == true && cpu.Length > 0;
                if (keepOwn) { var res = await Task.Run(() => Rules.Edit(name, p, cpu, calm.IsChecked == true)); SayRules(res.Ok ? $"Rule for {name} saved." : $"Not saved: {res.Message}"); if (res.Ok) editing = null; await RulesTick(true); }
                else await SaveEdit(name, p, fast.IsChecked == true, calm.IsChecked == true);
            };
            cancel.Click += (s, e) => { editing = null; DrawRules(); };
            btns.Children.Add(save); btns.Children.Add(cancel);
            sp.Children.Add(btns);
            var b = new Border { CornerRadius = new CornerRadius(Tokens.RMd), Padding = new Thickness(Tokens.Sp4), Child = sp, Margin = new Thickness(0, Tokens.Sp2, 0, 0) };
            b.SetResourceReference(Border.BackgroundProperty, "c.s2");
            return b;
        }

        void DrawIni()
        {
            iniBox.Children.Clear();
            bool canAdd = iniError == null && iniPreview != null && (((iniPreview["rules"] as JsonArray)?.Count ?? 0) > 0 || ((iniPreview["never_touch"] as JsonArray)?.Count ?? 0) > 0);
            OnePrimary(canAdd);
            if (iniError != null) { iniBox.Children.Add(Banner2("bad", iniError)); return; }
            if (iniPreview == null)
            {
                string p = iniPath.Text ?? "";
                iniBox.Children.Add(Txt(p.Length == 0 ? "Choose an .ini file of process control rules, then Preview shows what would be added." : File.Exists(p) ? "Preview shows what would be added." : "No file at this path. Choose the .ini file.", Tokens.FsSm, "t2"));
                return;
            }
            var rules = (iniPreview["rules"] as JsonArray)?.OfType<JsonObject>().ToList() ?? new List<JsonObject>();
            var never = (iniPreview["never_touch"] as JsonArray)?.Select(x => Str(x)).Where(x => x != null).ToList() ?? new List<string>();
            var notes = (iniPreview["notes"] as JsonArray)?.Select(x => Str(x)).Where(x => x != null).ToList() ?? new List<string>();
            // an import never overrides Never touch: each such name is named
            var keptNever = (iniPreview["skipped_never_touch"] as JsonArray)?.Select(x => Str(x)).Where(x => x != null).ToList() ?? new List<string>();
            var twice = (iniPreview["listed_twice"] as JsonArray)?.Select(x => Str(x)).Where(x => x != null).ToList() ?? new List<string>();
            var head = Txt("", Tokens.FsSm, "t1");
            if (rules.Count == 0 && never.Count == 0) Act(head, "Nothing to import.", "The file has no process rules Paceline can use, or they are all on your list already.");
            else Act(head, "Preview, nothing changed yet:", $"would add or change {Format.Count(rules.Count, "rule")}{(never.Count > 0 ? $" and {Format.Count(never.Count, "Never touch entry")}" : "")}.");
            iniBox.Children.Add(head);
            var list = new StackPanel { Margin = new Thickness(0, Tokens.Sp2, 0, 0) };
            foreach (var r in rules.Take(30))
            {
                var line = new DockPanel { Margin = new Thickness(0, 0, 0, Tokens.Sp1) };
                var tag = Chip(r["new"]?.GetValue<bool>() == true ? "acc" : "warn", r["new"]?.GetValue<bool>() == true ? "New" : "Changes"); DockPanel.SetDock(tag, Dock.Right); line.Children.Add(tag);
                var t = Txt("", Tokens.FsSm, "t1"); Act(t, Str(r["name"]) + ":", Cap(string.Join(", ", (r["gets"] as JsonArray)?.Select(x => Str(x)) ?? Array.Empty<string>())));
                line.Children.Add(t); list.Children.Add(line);
            }
            if (rules.Count > 30) list.Children.Add(Txt($"{Format.Count(rules.Count - 30, "more rule")}.", Tokens.FsSm, "t2"));
            if (never.Count > 0) { var t = Txt("", Tokens.FsSm, "t1"); Act(t, "Never touch:", string.Join(", ", never)); list.Children.Add(t); }
            foreach (var x in keptNever.Take(20)) { var t = Txt("", Tokens.FsSm, "t1"); Act(t, x + ":", "Skipped: you set Never touch"); list.Children.Add(t); }
            foreach (var x in twice.Take(20)) { var t = Txt("", Tokens.FsSm, "t2"); Act(t, x + ":", "listed twice, last one used"); list.Children.Add(t); }
            iniBox.Children.Add(list);
            if (notes.Count > 0)
            {
                var nh = Txt("Skipped, with the reason:", Tokens.FsXs, "t2", true); nh.Margin = new Thickness(0, Tokens.Sp2, 0, 0); iniBox.Children.Add(nh);
                foreach (var x in notes.Take(8)) iniBox.Children.Add(Txt(x, Tokens.FsXs, "t2"));
            }
            if (rules.Count > 0 || never.Count > 0)
            {
                var btns = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(0, Tokens.Sp3, 0, 0) };
                var ok = PrimaryButton(rules.Count > 0 ? $"Add {Format.Count(rules.Count, "rule")}" : "Add to Never touch"); ok.Click += async (s, e) => await IniRun(true);
                var no = SecondaryButton("Cancel"); no.Margin = new Thickness(Tokens.Sp2, 0, 0, 0); no.Click += (s, e) => { iniPreview = null; DrawIni(); };
                btns.Children.Add(ok); btns.Children.Add(no); iniBox.Children.Add(btns);
            }
        }
        static FrameworkElement Banner2(string role, string text)
        {
            var t = Txt(text, Tokens.FsSm, "t1");
            var b = new Border { CornerRadius = new CornerRadius(Tokens.RMd), Padding = new Thickness(Tokens.Sp3), BorderThickness = new Thickness(1), Child = new StackPanel { Children = { StateTag(role, role == "bad" ? "Could not read it" : "Note"), t } } };
            t.Margin = new Thickness(0, Tokens.Sp1, 0, 0);
            b.SetResourceReference(Border.BackgroundProperty, "c.s1"); b.SetResourceReference(Border.BorderBrushProperty, "c." + role);
            return b;
        }

        // the one-click actions on a process row (the busy list's open row, What's impacted)
        FrameworkElement RuleActions(string exe)
        {
            var wp = new WrapPanel { Margin = new Thickness(0, Tokens.Sp2, 0, 0) };
            if (string.IsNullOrEmpty(exe) || !exe.Contains('.')) return wp;
            var r = RuleFor(exe);
            string kind = r == null ? null : Str(r["kind"]);
            if (r == null && (rulesData?["protected"] as JsonArray)?.Any(x => string.Equals(Str(x), exe, StringComparison.OrdinalIgnoreCase)) == true)
            {
                var p = Txt("", Tokens.FsXs, "t2"); Act(p, "Protected:", "Windows or anti-cheat protects this process, so Paceline never changes it and no rule can name it.");
                wp.Children.Add(p); return wp;
            }
            if (r != null)
            {
                var t = Txt("", Tokens.FsXs, "t1");
                Act(t, "Your rule:", kind == "never" ? "no rule changes it, never slowed." : Cap(string.Join(", ", (r["gets"] as JsonArray)?.Select(x => Str(x)) ?? Array.Empty<string>())) + ".");
                t.VerticalAlignment = VerticalAlignment.Center; t.Margin = new Thickness(0, 0, Tokens.Sp3, 0);
                wp.Children.Add(t);
            }
            if (kind != "always") { var b = LinkButton("Always prioritize"); b.Click += async (s, e) => await RuleAct("always", exe); AutomationProperties.SetName(b, $"Always prioritize {exe}"); wp.Children.Add(b); }
            if (kind != "never") { var b = LinkButton("Never touch"); b.Click += async (s, e) => await RuleAct("never", exe); AutomationProperties.SetName(b, $"Never touch {exe}"); wp.Children.Add(b); }
            if (r != null) { var b = LinkButton("Remove rule"); b.Click += async (s, e) => await RuleAct("remove", exe); AutomationProperties.SetName(b, $"Remove the rule for {exe}"); wp.Children.Add(b); }
            return wp;
        }
        static ControlTemplate linkT;
        // a compact text button for row actions (accent text, underline on hover, focus ring), 28 px high
        static Button LinkButton(string text)
        {
            linkT ??= Tpl($@"<ControlTemplate {Ns} TargetType=""Button""><Border x:Name=""b"" Background=""Transparent"" BorderBrush=""Transparent"" BorderThickness=""1"" CornerRadius=""4"" Padding=""8,0"" MinHeight=""28""><TextBlock x:Name=""t"" Text=""{{TemplateBinding Content}}"" VerticalAlignment=""Center"" Foreground=""{{DynamicResource c.acc}}"" FontWeight=""SemiBold""/></Border><ControlTemplate.Triggers><Trigger Property=""IsMouseOver"" Value=""True""><Setter TargetName=""b"" Property=""Background"" Value=""{{DynamicResource c.s2}}""/><Setter TargetName=""t"" Property=""TextDecorations"" Value=""Underline""/></Trigger><Trigger Property=""IsKeyboardFocused"" Value=""True""><Setter TargetName=""b"" Property=""BorderBrush"" Value=""{{DynamicResource c.acc}}""/></Trigger><Trigger Property=""IsEnabled"" Value=""False""><Setter TargetName=""t"" Property=""Foreground"" Value=""{{DynamicResource c.t2}}""/></Trigger></ControlTemplate.Triggers></ControlTemplate>");
            return new Button { Content = text, Template = linkT, Cursor = System.Windows.Input.Cursors.Hand, FontSize = Tokens.FsSm, Margin = new Thickness(0, 0, Tokens.Sp1, 0) };
        }
    }
}
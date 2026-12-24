// The engine's /api/status reply drawn into every panel, read the way src/view.html tick() reads it.
using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Text.Json.Nodes;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Media;
using System.Windows.Shapes;

namespace PacelineApp
{
    public sealed partial class MainWindow
    {
        static double? Num(JsonNode n) => n is JsonValue v && v.TryGetValue<double>(out var x) && !double.IsNaN(x) && !double.IsInfinity(x) ? x : null;
        static string Str(JsonNode n) => n is JsonValue v && v.TryGetValue<string>(out var s) ? s : null;
        static bool Bool(JsonNode n) => n is JsonValue v && v.TryGetValue<bool>(out var b) && b;
        double Now => nowOverride ?? DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() / 1000.0;

        void SetConn(string kind, string text)
        {
            connDot.SetResourceReference(Shape.FillProperty, kind == "ok" ? "c.acc" : kind == "off" ? "c.bad" : "c.warn");
            connText.Text = text;
        }

        string otherFolder; // the folder of another Paceline that answers on our port ("" = not known), null = ours or none
        async Task Tick()
        {
            if (busy) { again = true; return; } busy = true;
            try
            {
                var d = await Engine.Status();
                // another folder's engine on our port: its data is not this Paceline's
                otherFolder = Engine.OtherFolder(d);
                if (otherFolder != null) throw new InvalidOperationException("another folder's engine");
                lastOk = DateTime.UtcNow; everOk = true;
                ovStatus = d; Apply(d); SayNotice(d?["status"] as JsonObject);
            }
            catch (Exception ex)
            {
                if (ex is not InvalidOperationException) otherFolder = null;
                if (!everOk) Offline(true);
                else if ((DateTime.UtcNow - lastOk).TotalMilliseconds > Tokens.LostMs) Lost();
            }
            finally { busy = false; }
            ageText.Text = everOk ? "updated " + Format.Dur((DateTime.UtcNow - lastOk).TotalSeconds) + " ago" : "";
            // plugins: restart any switched-on plugin that ended, then show the hub's own bus (never the engine's view)
            Plugins.EnsureAll();
            if (OnScreen && pageIdx == PageOf("Plugins")) RefreshPlugins(Bus.Instance.Snapshot(), everOk && (DateTime.UtcNow - lastOk).TotalMilliseconds <= Tokens.LostMs);
            await OverviewTick(); // the Overview and the on/off switch (MainWindow.Overview.cs)
            RefreshUpdates(); // Settings > Updates, the tray dot and the taskbar progress (MainWindow.Updates.cs)
            // the garbage collector's young-generation budget grows with the CPU's cache (tens of MB on
            // this PC), so every tick's page rebuild piled up as committed memory until a collection came. Shown: a young
            // collection after each tick keeps the heap at what the app holds (a few ms). Hidden: a compacting
            // one that also gives the freed memory back to Windows (the heap is about 14 MB then)
            // (only once the ticks left something to collect: a tick that drew nothing new leaves little)
            long made = GC.GetTotalAllocatedBytes(false);
            if (made - lastMade > 8 << 20) { lastMade = made; if (IsVisible) GC.Collect(1, GCCollectionMode.Forced, true, false); else GC.Collect(2, GCCollectionMode.Aggressive, true, true); }
            if (!IsVisible && (DateTime.UtcNow - lastTrim).TotalMinutes >= 10) TrimMemory();
            if (again) { again = false; await Tick(); }
        }
        bool again; // a page was opened while a tick ran: that tick may have drawn the one before
        long lastMade;
        // the window is there to look at: hidden in the tray or minimised, nothing is drawn
        bool OnScreen => headless || IsVisible && WindowState != WindowState.Minimized;
        void Controls(bool on, string why)
        {
            feltBtn.IsEnabled = on; learnSw.IsEnabled = on; bootSw.IsEnabled = true; // the app owns the Run value
            ctlWhy.Text = why; ctlWhy.Visibility = string.IsNullOrEmpty(why) ? Visibility.Collapsed : Visibility.Visible;
            if (trayLearn != null) { trayLearn.Enabled = on; trayBoot.Enabled = true; }
        }

        // no engine data: every panel says the same one thing
        void Fill(string msg, string status, string logHead, string logText)
        {
            Act(leadAct, null, null); conds.Children.Clear(); ring.Met = Array.Empty<bool>(); ring.InvalidateMeasure(); ring.InvalidateVisual();
            cpu.Points = new(); cpu.Empty = msg; cpu.InvalidateMeasure(); cpu.InvalidateVisual();
            self.Points = new(); self.InvalidateMeasure(); self.InvalidateVisual();
            meters.Children.Clear(); meters.Children.Add(Txt(msg, Tokens.FsSm, "t2")); Act(cpuAct, null, null); Act(costAct, null, null);
            parts.Children.Clear(); parts.Children.Add(Txt(msg, Tokens.FsSm, "t2"));
            FillFacts(new List<(string, string)> { ("Status", status) });
            stuck.Children.Clear(); stuck.Children.Add(Txt(msg, Tokens.FsSm, "t2")); lastStuckKey = "";
            Summaries(new List<JsonObject>()); decSub.Text = msg; timeSub.Text = msg;
            byPart.Children.Clear(); byPart.Children.Add(Txt(msg, Tokens.FsSm, "t2")); byApp.Children.Clear(); byApp.Children.Add(Txt(msg, Tokens.FsSm, "t2"));
            logSub.Text = ""; log.Children.Clear(); log.Children.Add(EmptyState(logHead, logText)); lastRecentKey = "";
        }
        void Offline(bool tried)
        {
            SetConn(tried ? "off" : "wait", tried ? "Not reachable" : "Connecting");
            leadTitle.Text = tried ? "Paceline is not running" : "Waiting for Paceline";
            leadSub.Text = tried ? "This window shows live data while the Paceline engine runs. Start it with the button above; this window fills in by itself." : "Asking the Paceline engine for its data.";
            Fill("No data while Paceline is not running.", "No data while Paceline is not running.", "No data", "Start Paceline, then its decisions show here as they happen.");
            Controls(false, "These settings work while Paceline runs.");
            lostText.Text = "Paceline is not running, so nothing on your PC is watched or changed.";
            lostBanner.Visibility = tried ? Visibility.Visible : Visibility.Collapsed; startBtn.Visibility = Visibility.Visible;
            stuckBanner.Visibility = Visibility.Collapsed;
            UpdateTray(null);
        }
        void Lost()
        {
            SetConn("off", "Not reachable");
            lostText.Text = $"Lost contact with Paceline {Format.Dur((DateTime.UtcNow - lastOk).TotalSeconds)} ago. Showing the last data it sent.";
            lostBanner.Visibility = Visibility.Visible; startBtn.Visibility = Engine.EngineProcessRunning() ? Visibility.Collapsed : Visibility.Visible;
            Controls(false, "These settings work while Paceline runs.");
            UpdateTray(null);
        }
        static FrameworkElement EmptyState(string head, string text)
        {
            var sp = new StackPanel { Margin = new Thickness(0, Tokens.Sp2, 0, Tokens.Sp2) };
            sp.Children.Add(Txt(head, Tokens.FsMd, "t1", true)); sp.Children.Add(Txt(text, Tokens.FsSm, "t2"));
            return sp;
        }

        internal void Apply(JsonNode d)
        {
            var s = d?["status"] as JsonObject ?? new JsonObject();
            lostBanner.Visibility = Visibility.Collapsed;
            Controls(true, "");
            var modes = s["modes"] as JsonObject;
            if (modes == null)
            {
                SetConn("wait", "Starting");
                leadTitle.Text = "Paceline is starting"; leadSub.Text = "The first sample arrives within a few seconds.";
                Fill("Waiting for the first sample.", "Started, waiting for the first sample", "No decisions yet", "Decisions show here as they happen.");
                UpdateTray(null);
                return;
            }
            SetConn("ok", "Running");
            learningOff = Bool(s["learning_off"]);
            learnSw.IsChecked = !learningOff;
            // only the page in front is drawn; the others when they are opened (ShowPage ticks)
            bool details = headless || OnScreen && (pageIdx == PageOf("Details") || pageIdx == PageOf("Decisions log"));
            if (!details) { if (OnScreen) Stuck(s["could_not_undo"] as JsonArray ?? new JsonArray()); UpdateTray(modes); return; }
            Lead(s, modes);
            Parts(modes);
            Facts(s);
            Stuck(s["could_not_undo"] as JsonArray ?? new JsonArray());
            var h = d["history"] as JsonArray ?? new JsonArray();
            cpu.Points = Series(h, "cpu"); self.Points = Series(h, "self");
            cpu.Empty = "Collecting: the chart fills in as Paceline takes samples, one every 1 to 2 seconds.";
            foreach (var c in new[] { cpu, self }) { c.InvalidateMeasure(); c.InvalidateVisual(); }
            if (cpu.Points.Count > 0)
            {
                double now = cpu.Points[^1].V;
                AutomationProperties.SetName(cpu, $"Whole PC CPU load over the last {Format.Dur(cpu.Points[^1].T - cpu.Points[0].T)}, now {Math.Round(now)} percent");
                if (now >= 85) Act(cpuAct, "Busy:", $"Background calming {(Str(modes["restraint"]) == "live" ? "is slowing" : "would slow")} the busiest background apps so the app in front stays smooth.");
                else Act(cpuAct, "Nothing to do:", "the load is normal.");
            }
            else Act(cpuAct, null, null);
            Meters(s);
            Decisions(d["recent"] as JsonArray ?? new JsonArray());
            UpdateTray(modes);
        }
        static List<(double T, double V)> Series(JsonArray h, string key) =>
            h.Select(x => (t: Num(x?["ts"]), v: Num(x?[key]))).Where(p => p.t != null && p.v != null).Select(p => (p.t.Value, p.v.Value)).ToList();

        void Lead(JsonObject s, JsonObject modes)
        {
            var p = s["promotion"] as JsonObject ?? new JsonObject();
            var list = (p["conditions"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().ToList();
            bool anyLive = modes.Any(kv => Str(kv.Value) == "live");
            leadTitle.Text = anyLive ? "Acting: Paceline is changing how apps run" : "Watching only: nothing on your PC is changed yet";
            // day 1: every part acts from the first run; the checks are a health report, no part waits on them
            leadSub.Text = anyLive ? $"Rules, the power plan, the game hold and background calming act from the first run. Learning tries one mild change at a time and undoes it when games run worse. The {list.Count} health checks below are a report on this PC's data: nothing waits on them."
                : "Every part is switched off in the settings file, so nothing is changed. The health checks below still show how the data looks.";
            ring.Met = list.Select(c => Bool(c["met"])).ToArray(); ring.InvalidateMeasure(); ring.InvalidateVisual();
            AutomationProperties.SetName(ring, $"{ring.Met.Count(m => m)} of {list.Count} health checks met");
            conds.Children.Clear();
            foreach (var c in list)
            {
                bool met = Bool(c["met"]);
                var g = new Grid { Margin = new Thickness(0, 0, 0, Tokens.Sp3) };
                g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(28) }); g.ColumnDefinitions.Add(new ColumnDefinition());
                g.Children.Add(CheckIcon(met));
                var sp = new StackPanel(); Grid.SetColumn(sp, 1);
                sp.Children.Add(Txt(Str(c["label"]) ?? "", Tokens.FsMd, "t1", !met));
                sp.Children.Add(Txt((met ? "Met: " : "Not yet: ") + (Str(c["detail"]) ?? ""), Tokens.FsSm, "t2"));
                g.Children.Add(sp);
                AutomationProperties.SetName(g, (met ? "Met: " : "Not met: ") + Str(c["label"]));
                conds.Children.Add(g);
            }
            var first = list.FirstOrDefault(c => !Bool(c["met"]));
            if (first != null) Act(leadAct, "Next:", Format.Next.TryGetValue(Str(first["key"]) ?? "", out var nx) ? nx : Str(first["label"]));
            else if (list.Count > 0) Act(leadAct, "Nothing to do:", "every check is met.");
            else Act(leadAct, null, null);
        }
        // met: a check in a filled disc; unmet: a dashed open circle (shape, not only colour)
        static FrameworkElement CheckIcon(bool met)
        {
            var c = new Canvas { Width = 18, Height = 18, VerticalAlignment = VerticalAlignment.Top, HorizontalAlignment = HorizontalAlignment.Left, Margin = new Thickness(0, 1, 0, 0) };
            if (met)
            {
                var disc = new Ellipse { Width = 18, Height = 18 }; disc.SetResourceReference(Shape.FillProperty, "c.acc");
                var tick = new Path { Data = Geometry.Parse("M5 9.3 L7.8 12 L13 6.3"), StrokeThickness = 2, StrokeStartLineCap = PenLineCap.Round, StrokeEndLineCap = PenLineCap.Round, StrokeLineJoin = PenLineJoin.Round };
                tick.SetResourceReference(Shape.StrokeProperty, "c.onacc");
                c.Children.Add(disc); c.Children.Add(tick);
            }
            else
            {
                var r = new Ellipse { Width = 16, Height = 16, StrokeThickness = 1.5, StrokeDashArray = new DoubleCollection { 2, 1.6 } };
                Canvas.SetLeft(r, 1); Canvas.SetTop(r, 1); r.SetResourceReference(Shape.StrokeProperty, "c.t2");
                c.Children.Add(r);
            }
            return c;
        }

        void Parts(JsonObject modes)
        {
            parts.Children.Clear();
            foreach (var k in Format.PartsNow(modes))
            {
                bool live = Str(modes[k]) == "live", paused = k == "learner" && learningOff;
                var g = new Grid { MinHeight = Tokens.Row, Margin = new Thickness(0, 0, 0, Tokens.Sp2) };
                g.ColumnDefinitions.Add(new ColumnDefinition()); g.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
                var sp = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
                sp.Children.Add(Txt(Format.Part[k].Name, Tokens.FsMd, "t1", true)); sp.Children.Add(Txt(Format.Part[k].Desc, Tokens.FsSm, "t2"));
                g.Children.Add(sp);
                var tag = paused ? StateTag("warn", "Paused") : Str(modes[k]) == "off" ? StateTag("ctrl", "Off") : live ? StateTag("acc", "Acting") : StateTag("watch", "Watching");
                tag.Margin = new Thickness(Tokens.Sp3, 0, 0, 0); Grid.SetColumn(tag, 1); g.Children.Add(tag);
                parts.Children.Add(g);
            }
        }

        void Facts(JsonObject s)
        {
            var rows = new List<(string, string)>
            {
                ("Game in front", Str(s["game"]) ?? "None"),
                ("App in front", Str(s["foreground"]) ?? "-"),
                ("Power", s["on_ac"] is JsonValue ac && ac.TryGetValue<bool>(out var onAc) && !onAc ? "Battery" : "Plugged in"),
                ("Data collected", Format.Count((long)Math.Floor(Num(s["baseline_days"]) ?? 0), "day")),
                ("Paceline version", Str(s["version"]) ?? "-"),
            };
            var acs = (s["kernel_anti_cheat"] as JsonArray ?? new JsonArray()).Select(Str).Where(x => x != null).ToList();
            if (acs.Count > 0) rows.Add(("Anti-cheat running", string.Join(", ", acs) + ": games are left untouched"));
            foreach (var g in PausedGroups(s)) rows.Add(("Paused now", $"{PausedApps(g)}: {PausedWhy(g)}"));
            FillFacts(rows);
        }
        void FillFacts(List<(string, string)> rows)
        {
            facts.Children.Clear(); facts.RowDefinitions.Clear();
            for (int i = 0; i < rows.Count; i++)
            {
                facts.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
                var k = Txt(rows[i].Item1, Tokens.FsSm, "t2"); var v = Txt(rows[i].Item2, Tokens.FsMd, "t1");
                k.Margin = new Thickness(0, 0, Tokens.Sp3, Tokens.Sp3); v.Margin = new Thickness(0, 0, 0, Tokens.Sp3); k.VerticalAlignment = VerticalAlignment.Center;
                v.TextTrimming = TextTrimming.CharacterEllipsis; v.TextWrapping = rows[i].Item1 == "Paused now" ? TextWrapping.Wrap : TextWrapping.NoWrap; v.ToolTip = rows[i].Item2;
                Grid.SetRow(k, i); Grid.SetRow(v, i); Grid.SetColumn(v, 1);
                facts.Children.Add(k); facts.Children.Add(v);
            }
        }

        void Meters(JsonObject s)
        {
            meters.Children.Clear();
            double? c1 = Num(s["cpu_pct_1m"]), ram = Num(s["ram_mb"]);
            if (c1 == null || ram == null)
            {
                meters.Children.Add(Txt("Measuring: the first reading of Paceline's own cost takes a few seconds.", Tokens.FsSm, "t2"));
                Act(costAct, null, null); return;
            }
            meters.Children.Add(Meter("CPU, 1-minute average", c1.Value, Tokens.MeterCpuMax, Tokens.BudgetCpuPct, "%", "0.00"));
            meters.Children.Add(Meter("Memory", ram.Value, Tokens.MeterRamMax, Tokens.BudgetRamMb, " MB", "0"));
            if (Bool(s["over_budget"])) Act(costAct, "Over budget:", "Paceline already samples less often to get back under. If this stays for hours, report it.");
            else Act(costAct, "Nothing to do:", "Paceline stays inside its budget.");
        }
        static FrameworkElement Meter(string label, double val, double max, double budget, string unit, string fmt)
        {
            var sp = new StackPanel { Margin = new Thickness(0, 0, 0, Tokens.Sp3) };
            var top = new DockPanel();
            var l = Txt(label, Tokens.FsSm, "t2"); l.TextWrapping = TextWrapping.NoWrap; l.TextTrimming = TextTrimming.CharacterEllipsis;
            var v = new TextBlock { FontSize = Tokens.FsSm, TextWrapping = TextWrapping.NoWrap, Margin = new Thickness(Tokens.Sp2, 0, 0, 0) };
            v.SetResourceReference(TextBlock.ForegroundProperty, "c.t2");
            Typography.SetNumeralAlignment(v, FontNumeralAlignment.Tabular);
            string vs = val.ToString(fmt, CultureInfo.InvariantCulture), bs = budget.ToString("0.##", CultureInfo.InvariantCulture);
            var strong = new Run(vs + unit) { FontWeight = FontWeights.SemiBold }; strong.SetResourceReference(TextElement.ForegroundProperty, "c.t1");
            v.Inlines.Add(strong); v.Inlines.Add(new Run($" of {bs}{unit} budget"));
            DockPanel.SetDock(v, Dock.Right); top.Children.Add(v); top.Children.Add(l);
            sp.Children.Add(top);
            var bar = new BudgetBar { Value = val, Max = max, Budget = budget, Margin = new Thickness(0, Tokens.Sp1, 0, 0) };
            AutomationProperties.SetName(bar, $"{label} {vs}{unit}, budget {bs}{unit}{(val > budget ? ", over budget" : "")}");
            sp.Children.Add(bar);
            return sp;
        }

        bool Narrow => page.ActualWidth > 0 && page.ActualWidth - 2 * Tokens.Sp4 - 2 * Tokens.Sp5 < Tokens.TableMin;

        void Stuck(JsonArray list)
        {
            var key = list.ToJsonString() + "|" + Narrow + "|" + Math.Floor(Now / 30);
            if (key == lastStuckKey) return;
            lastStuckKey = key;
            stuck.Children.Clear();
            if (list.Count == 0)
            {
                stuckBanner.Visibility = Visibility.Collapsed;
                stuck.Children.Add(EmptyState("None", "Every change Paceline made was undone or is still tracked, so it can be undone."));
                return;
            }
            stuckBanner.Visibility = Visibility.Visible;
            stuckText.Text = $"{list.Count} change{(list.Count > 1 ? "s" : "")} could not be undone by Paceline. Each one below says how to fix it by hand.";
            var rows = list.OfType<JsonObject>().Reverse().Select(e => new[] { Format.Ago(Num(e["ts"]) ?? 0, Now), Str(e["exe"]) ?? "-", Format.What(e["action"]), Str(e["fix"]) ?? "-" }).ToList();
            stuck.Children.Add(Table(new[] { "When", "App", "What changed", "How to fix it" }, new double[] { 110, 160, 180, -1 }, rows, null));
        }

        // the decisions: pictures on the Overview (MainWindow.Summary.cs), the grouped raw log on its own last page
        void Decisions(JsonArray rec)
        {
            var key = rec.ToJsonString() + "|" + Narrow + "|" + Math.Floor(Now / 30);
            if (key == lastRecentKey) return;
            lastRecentKey = key;
            var rows = rec.OfType<JsonObject>().ToList();
            Summaries(rows);
            LogGroups(rows);
        }
        // a table: a header row, rows of 40 px or more with a hairline between, times in tabular digits. Narrow: each row
        // becomes two lines (outcome, app and when; then the rest), so nothing is cut off at 420 px
        FrameworkElement Table(string[] head, double[] widths, List<string[]> rows, List<(string Role, string Word)> tags)
        {
            var sp = new StackPanel();
            if (Narrow)
            {
                for (int r = 0; r < rows.Count; r++)
                {
                    var row = rows[r];
                    var b = new Border { BorderThickness = new Thickness(0, 0, 0, r == rows.Count - 1 ? 0 : 1), Padding = new Thickness(0, Tokens.Sp2, 0, Tokens.Sp2) };
                    b.SetResourceReference(Border.BorderBrushProperty, "c.line");
                    var inner = new StackPanel();
                    var top = new DockPanel();
                    var when = Txt(row[0], Tokens.FsSm, "t2"); when.TextWrapping = TextWrapping.NoWrap; when.Margin = new Thickness(Tokens.Sp2, 0, 0, 0);
                    Typography.SetNumeralAlignment(when, FontNumeralAlignment.Tabular);
                    DockPanel.SetDock(when, Dock.Right); top.Children.Add(when);
                    var left = new DockPanel();
                    if (tags != null) { var t = StateTag(tags[r].Role, tags[r].Word); t.Margin = new Thickness(0, 0, Tokens.Sp3, 0); left.Children.Add(t); }
                    var app = Txt(tags != null ? row[3] : row[1], Tokens.FsMd, "t1", true); app.TextWrapping = TextWrapping.NoWrap; app.TextTrimming = TextTrimming.CharacterEllipsis;
                    left.Children.Add(app); top.Children.Add(left);
                    inner.Children.Add(top);
                    string rest = tags != null ? $"{row[2]}, {row[4]}: {row[5]}" : $"{row[2]}. {row[3]}";
                    var rt = Txt(rest, Tokens.FsSm, "t2"); rt.Margin = new Thickness(0, Tokens.Sp1, 0, 0);
                    inner.Children.Add(rt);
                    b.Child = inner; sp.Children.Add(b);
                }
                return sp;
            }
            Grid Line(bool header)
            {
                var g = new Grid { MinHeight = header ? 32 : Tokens.Row };
                foreach (var w in widths) g.ColumnDefinitions.Add(new ColumnDefinition { Width = w < 0 ? new GridLength(1, GridUnitType.Star) : new GridLength(w) });
                return g;
            }
            var hg = Line(true);
            for (int c = 0; c < head.Length; c++)
            {
                var t = Txt(head[c], Tokens.FsXs, "t2", true); t.VerticalAlignment = VerticalAlignment.Center; t.Margin = new Thickness(0, 0, Tokens.Sp3, 0);
                Grid.SetColumn(t, c); hg.Children.Add(t);
            }
            var hb = new Border { BorderThickness = new Thickness(0, 0, 0, 1), Child = hg }; hb.SetResourceReference(Border.BorderBrushProperty, "c.line");
            sp.Children.Add(hb);
            for (int r = 0; r < rows.Count; r++)
            {
                var g = Line(false);
                for (int c = 0; c < head.Length; c++)
                {
                    FrameworkElement cell;
                    if (tags != null && c == 1) cell = StateTag(tags[r].Role, tags[r].Word);
                    else
                    {
                        bool last = c == head.Length - 1;
                        var t = Txt(rows[r][c], Tokens.FsSm, c == 0 || last ? "t2" : "t1");
                        // every column but the time wraps: "would pause git-remote-https.exe" was cut in 140 px
                        t.TextWrapping = c == 0 ? TextWrapping.NoWrap : TextWrapping.Wrap; t.TextTrimming = TextTrimming.CharacterEllipsis; t.ToolTip = rows[r][c];
                        if (c == 0) Typography.SetNumeralAlignment(t, FontNumeralAlignment.Tabular);
                        t.Padding = new Thickness(0, Tokens.Sp2, 0, Tokens.Sp2);
                        cell = t;
                    }
                    cell.VerticalAlignment = VerticalAlignment.Center; cell.Margin = new Thickness(0, 0, Tokens.Sp3, 0);
                    Grid.SetColumn(cell, c); g.Children.Add(cell);
                }
                var b = new Border { BorderThickness = new Thickness(0, 0, 0, r == rows.Count - 1 ? 0 : 1), Child = g }; b.SetResourceReference(Border.BorderBrushProperty, "c.line");
                sp.Children.Add(b);
            }
            return sp;
        }
    }
}
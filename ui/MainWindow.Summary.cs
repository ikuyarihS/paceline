// The Overview shows
// the decisions as pictures (outcome mix, decisions over time, by part, most affected apps); the raw log is its own page,
// the last tab, grouped by part and collapsed until opened.
using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Documents;
using System.Windows.Input;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Shapes;

namespace PacelineApp
{
    public sealed partial class MainWindow
    {
        public static readonly string[] PageNames = { "Overview", "Your rules", "Games", "Details", "Plugins", "Settings", "Decisions log" };
        readonly List<ToggleButton> navs = new();
        readonly List<FrameworkElement> pages = new();
        readonly HashSet<string> openGroups = new();
        int pageIdx;
        // overview decision views
        readonly TextBlock decSub = Txt("", Tokens.FsSm, "t2"), timeSub = Txt("", Tokens.FsSm, "t2");
        readonly WrapPanel decTiles = new(), decLegend = new(), timeLegend = new();
        readonly StackBar decBar = new() { BarH = 16 };
        readonly ColumnChart timeline = new();
        readonly StackPanel byPart = new(), byApp = new();
        readonly TextBlock logSub = Txt("", Tokens.FsSm, "t2");

        static ControlTemplate tabT, groupT;
        FrameworkElement BuildNav()
        {
            tabT ??= Tpl($@"<ControlTemplate {Ns} TargetType=""ToggleButton""><Grid Background=""Transparent"" MinHeight=""40""><ContentPresenter x:Name=""cp"" Margin=""12,0"" VerticalAlignment=""Center"" TextElement.Foreground=""{{DynamicResource c.t2}}""/><Border x:Name=""bar"" Height=""3"" CornerRadius=""1.5"" VerticalAlignment=""Bottom"" Margin=""12,0"" Background=""{{DynamicResource c.acc}}"" Visibility=""Hidden""/></Grid><ControlTemplate.Triggers><Trigger Property=""IsMouseOver"" Value=""True""><Setter TargetName=""cp"" Property=""TextElement.Foreground"" Value=""{{DynamicResource c.t1}}""/></Trigger><Trigger Property=""IsChecked"" Value=""True""><Setter TargetName=""cp"" Property=""TextElement.Foreground"" Value=""{{DynamicResource c.t1}}""/><Setter TargetName=""cp"" Property=""TextElement.FontWeight"" Value=""SemiBold""/><Setter TargetName=""bar"" Property=""Visibility"" Value=""Visible""/></Trigger></ControlTemplate.Triggers></ControlTemplate>");
            var wrap = new WrapPanel();
            for (int i = 0; i < PageNames.Length; i++)
            {
                int k = i;
                var b = new ToggleButton { Content = PageNames[i], Template = tabT, Cursor = Cursors.Hand, FontSize = Tokens.FsMd, ToolTip = $"{PageNames[i]} (Ctrl+{i + 1})" };
                b.Click += (s, e) => ShowPage(k);
                AutomationProperties.SetName(b, PageNames[i]);
                navs.Add(b); wrap.Children.Add(b);
            }
            var border = new Border { BorderThickness = new Thickness(0, 0, 0, 1), Child = wrap, Margin = new Thickness(0, 0, 0, Tokens.Sp4) };
            border.SetResourceReference(Border.BorderBrushProperty, "c.line");
            PreviewKeyDown += (s, e) =>
            {
                if (Keyboard.Modifiers != ModifierKeys.Control) return;
                int n = e.Key == Key.D1 ? 0 : e.Key == Key.D2 ? 1 : e.Key == Key.D3 ? 2 : e.Key == Key.D4 ? 3 : e.Key == Key.D5 ? 4 : e.Key == Key.D6 ? 5 : e.Key == Key.D7 ? 6 : -1;
                if (n >= 0) { ShowPage(n); e.Handled = true; }
            };
            return border;
        }
        internal void ShowPage(int i)
        {
            pageIdx = i;
            for (int k = 0; k < pages.Count; k++) pages[k].Visibility = k == i ? Visibility.Visible : Visibility.Collapsed;
            for (int k = 0; k < navs.Count; k++) navs[k].IsChecked = k == i;
            OffBanner();
            if (!headless && everOk) _ = Tick(); // a page is drawn only while it is in front (MainWindow.Data.cs Apply)
            // the page fades in (150 ms); static when Windows turns client-area animations off, never in a render
            if (!headless && i < pages.Count && SystemParameters.ClientAreaAnimation)
                pages[i].BeginAnimation(OpacityProperty, new System.Windows.Media.Animation.DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(150)) { EasingFunction = new System.Windows.Media.Animation.CubicEase { EasingMode = System.Windows.Media.Animation.EasingMode.EaseOut } });
        }

        // the overview's decision cards
        void BuildDecisionCards(StackPanel overview)
        {
            decSub.Margin = new Thickness(0, -Tokens.Sp2, 0, Tokens.Sp3); timeSub.Margin = new Thickness(0, -Tokens.Sp2, 0, Tokens.Sp3);
            decBar.Margin = new Thickness(0, Tokens.Sp3, 0, Tokens.Sp2);
            decLegend.Margin = new Thickness(0, 0, 0, Tokens.Sp3); timeLegend.Margin = new Thickness(0, Tokens.Sp2, 0, 0);
            AutomationProperties.SetName(decBar, "Decisions by outcome");
            AutomationProperties.SetName(timeline, "Decisions over time, by outcome");
            var feltHint = Txt("", Tokens.FsSm, "t2"); Act(feltHint, "Felt a game or app get worse?", "Felt worse undoes Paceline's last change on the app in front and avoids that setting from then on.");
            feltHint.Margin = new Thickness(0, Tokens.Sp1, 0, Tokens.Sp3);
            // "Done" vs "Only logged": what the second one means and how to turn a part on
            var watchHint = Txt("", Tokens.FsSm, "t2"); Act(watchHint, "Only logged (watch mode, not done):", Format.WatchHint);
            watchHint.Margin = new Thickness(0, 0, 0, Tokens.Sp3);
            AutomationProperties.SetLiveSetting(say, AutomationLiveSetting.Polite);
            say.Margin = new Thickness(0, Tokens.Sp3, 0, 0); say.Visibility = Visibility.Collapsed;
            var row3 = new TwoCol { Ratio = 0.5, Margin = new Thickness(0, 0, 0, Tokens.Sp4) };
            row3.Children.Add(Card("What Paceline decided", decSub, decTiles, decBar, decLegend, watchHint, feltHint, feltBtn, say));
            row3.Children.Add(Card("Decisions over time", timeSub, timeline, timeLegend));
            overview.Children.Add(row3);
            var row4 = new TwoCol { Ratio = 0.5, Margin = new Thickness(0, 0, 0, Tokens.Sp4) };
            row4.Children.Add(Card("Decisions by part", byPart));
            row4.Children.Add(Card("Apps Paceline acted on most", byApp));
            overview.Children.Add(row4);
        }

        static string Kind(JsonObject e) => Str(e["kind"]) ?? "";
        static string PartName(string feat) => Format.Part.TryGetValue(feat, out var p) ? p.Name : feat == "learner-kept" ? "Learning" : feat;
        static string OutWord(string kind) => Format.Out.TryGetValue(kind, out var o) ? o.Word : kind;
        static List<(string Fill, int N)> Mix(IEnumerable<JsonObject> rows)
        {
            var c = rows.GroupBy(Kind).ToDictionary(g => g.Key, g => g.Count());
            var order = Format.OutcomeOrder.Concat(c.Keys.Where(k => !Format.OutcomeOrder.Contains(k)));
            return order.Where(c.ContainsKey).Select(k => (Format.Fill(k), c[k])).ToList();
        }
        static string MixWords(IEnumerable<JsonObject> rows) =>
            string.Join(", ", rows.GroupBy(Kind).OrderBy(g => Array.IndexOf(Format.OutcomeOrder, g.Key) is int i && i < 0 ? 99 : i).Select(g => $"{g.Count()} {OutWord(g.Key).ToLowerInvariant()}"));
        static FrameworkElement LegendItem(string fill, string word)
        {
            var sp = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(0, 0, Tokens.Sp4, Tokens.Sp1) };
            var sw = new Rectangle { Width = 10, Height = 10, RadiusX = 2, RadiusY = 2, Margin = new Thickness(0, 0, Tokens.Sp2, 0), VerticalAlignment = VerticalAlignment.Center };
            sw.SetResourceReference(Shape.FillProperty, "c." + fill);
            sp.Children.Add(sw); var t = Txt(word, Tokens.FsSm, "t2"); t.TextWrapping = TextWrapping.NoWrap; sp.Children.Add(t);
            return sp;
        }
        static void Legend(WrapPanel w, IEnumerable<JsonObject> rows)
        {
            w.Children.Clear();
            var kinds = rows.Select(Kind).Distinct().OrderBy(k => Array.IndexOf(Format.OutcomeOrder, k) is int i && i < 0 ? 99 : i);
            foreach (var k in kinds) w.Children.Add(LegendItem(Format.Fill(k), OutWord(k)));
        }
        // a labelled bar row: name (and a second line) on the left, the stacked bar, the count on the right
        FrameworkElement BarRow(string name, string sub, List<(string Fill, int N)> mix, double max, string aria)
        {
            var g = new Grid { Margin = new Thickness(0, 0, 0, Tokens.Sp3), MinHeight = 32 };
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(Narrow ? 120 : 160) });
            g.ColumnDefinitions.Add(new ColumnDefinition()); g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(40) });
            var sp = new StackPanel { VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, Tokens.Sp3, 0) };
            var n = Txt(name, Tokens.FsSm, "t1", true); n.TextWrapping = TextWrapping.NoWrap; n.TextTrimming = TextTrimming.CharacterEllipsis; n.ToolTip = name; sp.Children.Add(n);
            // the second line wraps ("17 only logged, 7 blocked" was cut at 420 px)
            if (!string.IsNullOrEmpty(sub)) { var s = Txt(sub, Tokens.FsXs, "t2"); s.TextWrapping = TextWrapping.Wrap; s.ToolTip = sub; sp.Children.Add(s); }
            g.Children.Add(sp);
            var bar = new StackBar { Parts = mix, Max = max, VerticalAlignment = VerticalAlignment.Center };
            AutomationProperties.SetName(bar, aria);
            Grid.SetColumn(bar, 1); g.Children.Add(bar);
            var c = Txt(mix.Sum(p => p.N).ToString(CultureInfo.InvariantCulture), Tokens.FsSm, "t1", true);
            c.TextAlignment = TextAlignment.Right; c.VerticalAlignment = VerticalAlignment.Center; Typography.SetNumeralAlignment(c, FontNumeralAlignment.Tabular);
            Grid.SetColumn(c, 2); g.Children.Add(c);
            return g;
        }

        void Summaries(List<JsonObject> rows)
        {
            decTiles.Children.Clear(); byPart.Children.Clear(); byApp.Children.Clear();
            if (rows.Count == 0)
            {
                decSub.Text = "No decisions yet. Each time Paceline would change an app, or does, it is counted here.";
                decBar.Parts = new(); decBar.InvalidateVisual(); decLegend.Children.Clear();
                timeline.Buckets = new(); timeline.InvalidateMeasure(); timeline.InvalidateVisual(); timeLegend.Children.Clear();
                timeSub.Text = "Fills in as Paceline makes decisions.";
                byPart.Children.Add(Txt("No decisions yet.", Tokens.FsSm, "t2")); byApp.Children.Add(Txt("No decisions yet.", Tokens.FsSm, "t2"));
                return;
            }
            double now = Now, first = rows.Min(e => Num(e["ts"]) ?? now);
            decSub.Text = $"The last {Format.Count(rows.Count, "decision")} Paceline kept, over {Format.Dur(now - first)}.";
            // one tile per outcome: the count large, the word under it
            var mix = Mix(rows);
            foreach (var k in rows.Select(Kind).Distinct().OrderBy(k => Array.IndexOf(Format.OutcomeOrder, k) is int i && i < 0 ? 99 : i))
            {
                var tile = new StackPanel { Margin = new Thickness(0, 0, Tokens.Sp6, Tokens.Sp2), MinWidth = 72 };
                var big = Txt(rows.Count(e => Kind(e) == k).ToString(CultureInfo.InvariantCulture), Tokens.FsXl, "t1", true);
                Typography.SetNumeralAlignment(big, FontNumeralAlignment.Tabular);
                tile.Children.Add(big);
                var w = new StackPanel { Orientation = Orientation.Horizontal };
                var dot = new Rectangle { Width = 10, Height = 10, RadiusX = 2, RadiusY = 2, Margin = new Thickness(0, 0, Tokens.Sp2, 0), VerticalAlignment = VerticalAlignment.Center };
                dot.SetResourceReference(Shape.FillProperty, "c." + Format.Fill(k));
                w.Children.Add(dot); w.Children.Add(Txt(OutWord(k), Tokens.FsSm, "t2"));
                tile.Children.Add(w);
                decTiles.Children.Add(tile);
            }
            decBar.Parts = mix; decBar.Max = rows.Count; decBar.InvalidateVisual();
            AutomationProperties.SetName(decBar, "Decisions by outcome: " + MixWords(rows));
            Legend(decLegend, rows); decLegend.Visibility = Visibility.Collapsed; // the tiles name each colour already

            // over time: 12 slots from the first kept decision to now
            const int slots = 12;
            double span = Math.Max(now - first, 60), slot = span / slots;
            timeline.Buckets = Enumerable.Range(0, slots).Select(i =>
            {
                double a = now - span + i * slot, b = a + slot;
                return Mix(rows.Where(e => (Num(e["ts"]) ?? now) >= a && ((Num(e["ts"]) ?? now) < b || (i == slots - 1 && (Num(e["ts"]) ?? now) <= b))));
            }).ToList();
            timeline.Span = span; timeline.InvalidateMeasure(); timeline.InvalidateVisual();
            timeSub.Text = $"Decisions per {Format.Dur(slot)}, stacked by outcome.";
            Legend(timeLegend, rows);

            // by part: every part that decided something, most first
            var parts = rows.GroupBy(e => PartName(Str(e["feature"]) ?? "")).OrderByDescending(g => g.Count()).ToList();
            double pmax = parts.Max(g => g.Count());
            foreach (var g in parts) byPart.Children.Add(BarRow(g.Key, MixWords(g), Mix(g), pmax, $"{g.Key}: {MixWords(g)}"));

            // most affected apps: top 6 by count, with what was done to them
            var apps = rows.GroupBy(e => Str(e["exe"]) ?? "-").OrderByDescending(g => g.Count()).ThenBy(g => g.Key, StringComparer.OrdinalIgnoreCase).ToList();
            double amax = apps.Max(g => g.Count());
            foreach (var g in apps.Take(6))
            {
                string what = string.Join(", ", g.GroupBy(e => Format.What(e["action"])).OrderByDescending(x => x.Count()).Select(x => $"{x.Key} {x.Count()}x"));
                byApp.Children.Add(BarRow(g.Key, what, Mix(g), amax, $"{g.Key}: {MixWords(g)}; {what}"));
            }
            if (apps.Count > 6)
            {
                var more = Txt($"{Format.Count(apps.Count - 6, "more app")} in the Decisions log.", Tokens.FsSm, "t2"); byApp.Children.Add(more);
            }
        }

        // the raw log page: one collapsible group per part (closed until opened), inside it one row per app, action and
        // outcome with how many times and the latest reason
        void LogGroups(List<JsonObject> rows)
        {
            log.Children.Clear();
            if (rows.Count == 0)
            {
                logSub.Text = "";
                log.Children.Add(EmptyState("No decisions yet", "Each time Paceline would change an app, or does, it shows here with the reason. Open a game or a busy app to see the first ones."));
                return;
            }
            logSub.Text = $"The last {Format.Count(rows.Count, "decision")} Paceline kept, grouped by part. Open a part to see each app, what Paceline did or only logged (watch mode: what it would have done), and why.";
            groupT ??= Tpl($@"<ControlTemplate {Ns} TargetType=""ToggleButton""><Border x:Name=""b"" Background=""{{DynamicResource c.s2}}"" CornerRadius=""4"" Padding=""12,8"" MinHeight=""44""><ContentPresenter VerticalAlignment=""Center"" HorizontalAlignment=""Stretch""/></Border><ControlTemplate.Triggers><Trigger Property=""IsMouseOver"" Value=""True""><Setter TargetName=""b"" Property=""Background"" Value=""{{DynamicResource c.s3}}""/></Trigger></ControlTemplate.Triggers></ControlTemplate>");
            var groups = rows.GroupBy(e => Str(e["feature"]) ?? "").OrderBy(g => Array.IndexOf(Format.PartOrder, g.Key) is int i && i < 0 ? 99 : i).ToList();
            foreach (var g in groups)
            {
                string name = PartName(g.Key);
                double last = g.Max(e => Num(e["ts"]) ?? 0);
                var head = new DockPanel { LastChildFill = true };
                var chev = new TextBlock { FontFamily = new FontFamily("Segoe Fluent Icons, Segoe MDL2 Assets"), FontSize = 12, Width = 20, VerticalAlignment = VerticalAlignment.Center };
                chev.SetResourceReference(TextBlock.ForegroundProperty, "c.t2");
                var when = Txt("last " + Format.Ago(last, Now), Tokens.FsSm, "t2"); when.TextWrapping = TextWrapping.NoWrap; when.VerticalAlignment = VerticalAlignment.Center; when.Margin = new Thickness(Tokens.Sp3, 0, 0, 0);
                DockPanel.SetDock(chev, Dock.Left); DockPanel.SetDock(when, Dock.Right);
                head.Children.Add(chev); head.Children.Add(when);
                var hs = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
                hs.Children.Add(Txt($"{name}: {Format.Count(g.Count(), "decision")}", Tokens.FsMd, "t1", true));
                hs.Children.Add(Txt(MixWords(g), Tokens.FsSm, "t2"));
                head.Children.Add(hs);
                var toggle = new ToggleButton { Template = groupT, Content = head, Cursor = Cursors.Hand, HorizontalContentAlignment = HorizontalAlignment.Stretch, IsChecked = openGroups.Contains(g.Key) };
                AutomationProperties.SetName(toggle, $"{name}, {Format.Count(g.Count(), "decision")}");
                // aggregated rows: app + action + outcome, newest first
                var agg = g.GroupBy(e => (App: Str(e["exe"]) ?? "-", What: Kind(e) == "shadow" ? Format.Would(e["action"], Str(e["exe"]), Str(e["before"])) : Format.What(e["action"]), Kind: Kind(e)))
                    .Select(x => (x.Key, N: x.Count(), Last: x.Max(e => Num(e["ts"]) ?? 0), Why: x.OrderByDescending(e => Num(e["ts"]) ?? 0).Select(e => Str(e["reason"]) ?? "-").First()))
                    .OrderByDescending(x => x.Last).ToList();
                var rowsT = agg.Select(x => new[] { Format.Ago(x.Last, Now), OutWord(x.Key.Kind), Format.Count(x.N, "time"), x.Key.App, x.Key.What, x.Why.StartsWith("would do: ", StringComparison.Ordinal) ? x.Why.Substring(10) : x.Why }).ToList();
                var tags = agg.Select(x => (Format.Out.TryGetValue(x.Key.Kind, out var o) ? o.Role : "t3", OutWord(x.Key.Kind))).ToList();
                var body = Table(new[] { "Last", "Outcome", "Times", "App", "What", "Why" }, new double[] { 104, 124, 72, 140, 140, -1 }, rowsT, tags);
                body.Margin = new Thickness(Tokens.Sp3, Tokens.Sp2, 0, Tokens.Sp2);
                void Sync() { bool open = toggle.IsChecked == true; body.Visibility = open ? Visibility.Visible : Visibility.Collapsed; chev.Text = open ? "" : ""; }
                string key = g.Key;
                toggle.Click += (s, e) => { if (toggle.IsChecked == true) openGroups.Add(key); else openGroups.Remove(key); Sync(); };
                Sync();
                var wrap = new StackPanel { Margin = new Thickness(0, 0, 0, Tokens.Sp2) };
                wrap.Children.Add(toggle); wrap.Children.Add(body);
                log.Children.Add(wrap);
            }
        }
    }
}
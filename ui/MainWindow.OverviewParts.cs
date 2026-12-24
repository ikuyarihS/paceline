// The Overview's pieces (MainWindow.Overview.cs): count tiles, action and attention items, part tiles, state chips, the
// rows of what is changed now, and three small drawn views (a tile grid, a 5-minute activity strip, a progress line).
using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Media;

namespace PacelineApp
{
    public sealed partial class MainWindow
    {
        static FrameworkElement Kpi(int n, string label, string role, string sub)
        {
            var sp = new StackPanel();
            var big = Txt(n.ToString(CultureInfo.InvariantCulture), Tokens.FsXl, role, true); Typography.SetNumeralAlignment(big, FontNumeralAlignment.Tabular);
            sp.Children.Add(big);
            var l = Txt(label, Tokens.FsSm, "t1", true); sp.Children.Add(l);
            sp.Children.Add(Txt(sub, Tokens.FsXs, "t2"));
            var b = new Border { CornerRadius = new CornerRadius(Tokens.RMd), Padding = new Thickness(Tokens.Sp3), Child = sp };
            b.SetResourceReference(Border.BackgroundProperty, "c.s2");
            AutomationProperties.SetName(b, $"{label}: {n}. {sub}");
            return b;
        }
        void Items(StackPanel list, List<OvItem> items, string role, string none)
        {
            list.Children.Clear();
            if (items.Count == 0)
            {
                // a Grid, not a horizontal StackPanel (that gave the line endless width, so at 420 px it ran
                // past the card's edge); the text column takes what is left and wraps
                var g = new Grid { Margin = new Thickness(0, Tokens.Sp1, 0, Tokens.Sp1) };
                g.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto }); g.ColumnDefinitions.Add(new ColumnDefinition());
                var ok = CheckIcon(true); ok.Margin = new Thickness(0, 0, Tokens.Sp3, 0); ok.VerticalAlignment = VerticalAlignment.Top; g.Children.Add(ok);
                var t = Txt(none, Tokens.FsMd, "t1"); t.VerticalAlignment = VerticalAlignment.Center; t.TextWrapping = TextWrapping.Wrap; Grid.SetColumn(t, 1); g.Children.Add(t);
                list.Children.Add(g);
                return;
            }
            foreach (var it in items.Take(6)) list.Children.Add(ItemView(it, role));
            if (items.Count > 6) list.Children.Add(Txt($"{Format.Count(items.Count - 6, "more item")}.", Tokens.FsSm, "t2"));
        }
        FrameworkElement ItemView(OvItem it, string role)
        {
            var g = new Grid();
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(32) }); g.ColumnDefinitions.Add(new ColumnDefinition());
            var glyph = new TextBlock { Text = role == "warn" ? "!" : "i", FontWeight = FontWeights.Bold, FontSize = Tokens.FsSm, TextAlignment = TextAlignment.Center, VerticalAlignment = VerticalAlignment.Center };
            glyph.SetResourceReference(TextBlock.ForegroundProperty, "c.s1");
            var disc = new Border { CornerRadius = new CornerRadius(10), Width = 20, Height = 20, Child = glyph, VerticalAlignment = VerticalAlignment.Top, HorizontalAlignment = HorizontalAlignment.Left, Margin = new Thickness(0, 1, 0, 0) };
            disc.SetResourceReference(Border.BackgroundProperty, "c." + role);
            g.Children.Add(disc);
            var sp = new StackPanel(); Grid.SetColumn(sp, 1);
            if (it.Key != null)
            {
                // dismiss x: the card stays gone (data\app.json "dismissed"); a new cause shows a new card
                g.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
                var x = new Button { Content = "\u2715", Template = PlainBtnT ??= Tpl($@"<ControlTemplate {Ns} TargetType=""Button""><Border x:Name=""b"" Background=""Transparent"" CornerRadius=""4"" Width=""28"" Height=""28""><ContentPresenter HorizontalAlignment=""Center"" VerticalAlignment=""Center"" TextElement.Foreground=""{{DynamicResource c.t2}}""/></Border><ControlTemplate.Triggers><Trigger Property=""IsMouseOver"" Value=""True""><Setter TargetName=""b"" Property=""Background"" Value=""{{DynamicResource c.s3}}""/></Trigger><Trigger Property=""IsKeyboardFocused"" Value=""True""><Setter TargetName=""b"" Property=""Background"" Value=""{{DynamicResource c.s3}}""/></Trigger></ControlTemplate.Triggers></ControlTemplate>"), FontSize = Tokens.FsSm, Cursor = System.Windows.Input.Cursors.Hand, VerticalAlignment = VerticalAlignment.Top, ToolTip = "Dismiss" };
                AutomationProperties.SetName(x, $"Dismiss: {it.Title}");
                string key = it.Key;
                x.Click += async (s, e) => { Dismiss(key); ovAttKey = ""; await Tick(); };
                Grid.SetColumn(x, 2); g.Children.Add(x);
            }
            sp.Children.Add(Txt(it.Title, Tokens.FsMd, "t1", true));
            if (!string.IsNullOrEmpty(it.Detail)) sp.Children.Add(Txt(it.Detail, Tokens.FsSm, "t2"));
            if (!string.IsNullOrEmpty(it.Button) && it.Do != null)
            {
                var btn = it.Primary ? PrimaryButton(it.Button) : SecondaryButton(it.Button);
                btn.Margin = new Thickness(0, Tokens.Sp2, 0, 0);
                btn.Click += async (s, e) => { btn.IsEnabled = false; try { await it.Do(); } catch { } finally { btn.IsEnabled = true; } ovActKey = ""; await Tick(); };
                sp.Children.Add(btn);
            }
            g.Children.Add(sp);
            var b = new Border { CornerRadius = new CornerRadius(Tokens.RMd), Padding = new Thickness(Tokens.Sp3), Child = g, Margin = new Thickness(0, 0, 0, Tokens.Sp2) };
            b.SetResourceReference(Border.BackgroundProperty, "c.s2");
            return b;
        }
        static System.Windows.Controls.ControlTemplate PlainBtnT;
        static HashSet<string> Dismissed() =>
            new((AppJson.Read()?["dismissed"] as System.Text.Json.Nodes.JsonArray ?? new System.Text.Json.Nodes.JsonArray()).Select(n => n is System.Text.Json.Nodes.JsonValue v && v.TryGetValue<string>(out var s) ? s : null).Where(s => s != null), StringComparer.Ordinal);
        static void Dismiss(string key) => AppJson.Update(o =>
        {
            var a = o["dismissed"] as System.Text.Json.Nodes.JsonArray ?? new System.Text.Json.Nodes.JsonArray();
            if (a.Any(n => n is System.Text.Json.Nodes.JsonValue v && v.TryGetValue<string>(out var s) && s == key)) return false;
            a.Add(key);
            while (a.Count > 200) a.RemoveAt(0);
            o["dismissed"] = a.DeepClone();
            return true;
        });
        IEnumerable<string> RunningNames() => procNow?.Groups.Select(g => g.Name) ?? Enumerable.Empty<string>();

        static FrameworkElement FeatTile(string name, string desc, (string Role, string Word) st, string line, string extra, int[] slots, string fill)
        {
            var sp = new StackPanel();
            sp.Children.Add(Txt(name, Tokens.FsMd, "t1", true));
            var chip = Chip(st.Role, st.Word); chip.HorizontalAlignment = HorizontalAlignment.Left; chip.Margin = new Thickness(0, Tokens.Sp1, 0, Tokens.Sp2);
            sp.Children.Add(chip);
            var dsc = Txt(desc, Tokens.FsXs, "t2"); dsc.MinHeight = 32; dsc.Margin = new Thickness(0, 0, 0, Tokens.Sp2); sp.Children.Add(dsc);
            if (slots != null)
            {
                var strip = new ActivityStrip { Counts = slots, Fill = fill, Margin = new Thickness(0, 0, 0, Tokens.Sp1) };
                AutomationProperties.SetName(strip, $"{name}: actions per 5 minutes over the last hour");
                sp.Children.Add(strip);
            }
            else { var pl = Txt(fill, Tokens.FsXs, "t3"); pl.MinHeight = 24; pl.Margin = new Thickness(0, 0, 0, Tokens.Sp1); sp.Children.Add(pl); }
            sp.Children.Add(Txt(line, Tokens.FsSm, "t1"));
            if (extra != null) sp.Children.Add(Txt(extra, Tokens.FsXs, "t2"));
            var b = new Border { CornerRadius = new CornerRadius(Tokens.RMd), Padding = new Thickness(Tokens.Sp3), Child = sp, BorderThickness = new Thickness(1) };
            b.SetResourceReference(Border.BackgroundProperty, "c.s1"); b.SetResourceReference(Border.BorderBrushProperty, st.Role == "acc" ? "c.acc" : "c.line");
            AutomationProperties.SetName(b, $"{name}: {st.Word}. {line}");
            return b;
        }
        // a state chip: a rounded tag with a dot and the word (colour is never the only cue)
        static FrameworkElement Chip(string role, string word)
        {
            var b = new Border { CornerRadius = new CornerRadius(10), Padding = new Thickness(Tokens.Sp2, 2, Tokens.Sp2, 2), Child = StateTag(role, word), VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(Tokens.Sp2, 0, 0, 0) };
            b.SetResourceReference(Border.BackgroundProperty, "c.s2");
            return b;
        }
        FrameworkElement ImpRow(List<JRow> rows, double now, bool last)
        {
            var first = rows.OrderBy(r => r.Ts).First();
            var sp = new StackPanel();
            var top = new DockPanel();
            var when = Txt(Since(first.Ts, now), Tokens.FsSm, "t2"); when.TextWrapping = TextWrapping.NoWrap; when.Margin = new Thickness(Tokens.Sp2, 0, 0, 0); Typography.SetNumeralAlignment(when, FontNumeralAlignment.Tabular);
            DockPanel.SetDock(when, Dock.Right); top.Children.Add(when);
            var app = Txt(AppName(first), Tokens.FsMd, "t1", true); app.TextWrapping = TextWrapping.NoWrap; app.TextTrimming = TextTrimming.CharacterEllipsis; app.ToolTip = $"{AppName(first)} (process {first.Pid})";
            top.Children.Add(app);
            sp.Children.Add(top);
            var chips = new WrapPanel { Margin = new Thickness(0, Tokens.Sp1, 0, 0) };
            // an app calmed as a whole has one row per process: one chip for all of them
            foreach (var r in rows.OrderBy(r => r.Ts).GroupBy(r => Format.What(r.Action) + ", by " + PartName(r.Feature)))
            {
                var t = Txt(r.Key + (r.Count() > 1 ? $" ({r.Count()} processes)" : ""), Tokens.FsXs, "t1"); t.TextWrapping = TextWrapping.NoWrap;
                var c = new Border { CornerRadius = new CornerRadius(Tokens.RSm), Padding = new Thickness(Tokens.Sp2, 2, Tokens.Sp2, 2), Child = t, Margin = new Thickness(0, 0, Tokens.Sp2, Tokens.Sp1), BorderThickness = new Thickness(1) };
                c.SetResourceReference(Border.BackgroundProperty, "c.s2"); c.SetResourceReference(Border.BorderBrushProperty, "c.line");
                chips.Children.Add(c);
            }
            sp.Children.Add(chips);
            if (first.Pid != 0) { var ra = RuleActions(first.Exe); ra.Margin = new Thickness(-8, 0, 0, 0); sp.Children.Add(ra); }
            var b = new Border { BorderThickness = new Thickness(0, 0, 0, last ? 0 : 1), Padding = new Thickness(0, Tokens.Sp2, 0, Tokens.Sp2), Child = sp };
            b.SetResourceReference(Border.BorderBrushProperty, "c.line");
            AutomationProperties.SetName(b, $"{AppName(first)}: {string.Join(", ", rows.Select(r => Format.What(r.Action)))}, {Since(first.Ts, now)}");
            return b;
        }
    }

    // tiles in as many equal columns as fit (each at least MinTile wide); a row of tiles has one height
    internal sealed class TileGrid : Panel
    {
        public double MinTile = 200, Gap = Tokens.Sp3;
        List<double> rowsH = new();
        int Cols(double w) => Math.Max(1, Math.Min(Math.Max(1, Children.Count), (int)Math.Floor((w + Gap) / (MinTile + Gap))));
        protected override Size MeasureOverride(Size a)
        {
            double w = double.IsInfinity(a.Width) ? Tokens.WindowW : a.Width; int n = Cols(w); double tw = Math.Max(0, (w - Gap * (n - 1)) / n);
            rowsH = new List<double>();
            for (int i = 0; i < Children.Count; i++)
            {
                Children[i].Measure(new Size(tw, double.PositiveInfinity));
                if (i % n == 0) rowsH.Add(0);
                rowsH[^1] = Math.Max(rowsH[^1], Children[i].DesiredSize.Height);
            }
            return new Size(w, rowsH.Sum() + Gap * Math.Max(0, rowsH.Count - 1));
        }
        protected override Size ArrangeOverride(Size size)
        {
            int n = Cols(size.Width); double tw = Math.Max(0, (size.Width - Gap * (n - 1)) / n), y = 0;
            for (int i = 0; i < Children.Count; i++)
            {
                int r = i / n; if (r >= rowsH.Count) break;
                if (i % n == 0 && r > 0) y += rowsH[r - 1] + Gap;
                Children[i].Arrange(new Rect((i % n) * (tw + Gap), y, tw, rowsH[r]));
            }
            return size;
        }
    }

    // the last hour's actions of one part: 12 bars of 5 minutes (a zero slot is a hairline), the tallest = the strip height
    internal sealed class ActivityStrip : Drawn
    {
        public int[] Counts = Array.Empty<int>();
        public string Fill = "acc";
        protected override Size MeasureOverride(Size a) => new Size(double.IsInfinity(a.Width) ? 160 : a.Width, 24);
        protected override void OnRender(DrawingContext dc)
        {
            if (Counts.Length == 0) return;
            double W = ActualWidth, H = 24, slot = W / Counts.Length, bw = Math.Max(2, slot - 3); int max = Math.Max(1, Counts.Max());
            for (int i = 0; i < Counts.Length; i++)
            {
                double h = Counts[i] == 0 ? 1 : Math.Max(3, H * Counts[i] / max);
                dc.DrawRoundedRectangle(B(Counts[i] == 0 ? "line" : Fill), null, new Rect(i * slot, H - h, bw, h), 1, 1);
            }
        }
    }
}
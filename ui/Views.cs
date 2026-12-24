// Tokens and the drawn views (CPU chart, check ring, budget meter). The colours are the web view's palette
// (scripts/palette.json, DESIGN.md Tokens), so the window and src/view.html speak one visual language.
using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;

namespace PacelineApp
{
    internal static class Tokens
    {
        static Color C(uint rgb) => Color.FromRgb((byte)(rgb >> 16), (byte)(rgb >> 8), (byte)rgb);
        // role -> (light, dark): scripts/palette.json
        public static readonly Dictionary<string, (Color Light, Color Dark)> Palette = new()
        {
            ["bg"] = (C(0xf4f6f7), C(0x0f1214)), ["s1"] = (C(0xffffff), C(0x161a1e)), ["s2"] = (C(0xeef1f3), C(0x1d2226)),
            ["s3"] = (C(0xe3e8eb), C(0x252b30)), ["line"] = (C(0xd6dce0), C(0x2c3339)), ["ctrl"] = (C(0x8a959e), C(0x5f6b75)),
            ["t1"] = (C(0x13181c), C(0xe8ebee)), ["t2"] = (C(0x4a5560), C(0xa7b0b9)), ["t3"] = (C(0x5f6a74), C(0x8a949e)),
            ["acc"] = (C(0x0a6f6a), C(0x3fb8c8)), ["onacc"] = (C(0xffffff), C(0x062a30)), ["watch"] = (C(0x2f3a46), C(0xd0d8e8)),
            ["warn"] = (C(0x7a5200), C(0xf0b84a)), ["bad"] = (C(0xc2185b), C(0xf56b6b)), ["pc"] = (C(0x6b7883), C(0x8f9daa)),
            // the busy chart's load bands and the process kinds (scripts/palette.json load and cats: colour-vision checked)
            ["calm"] = (C(0x739a75), C(0xc0dfbb)), ["cat.system"] = (C(0x5886cd), C(0x4287c6)), ["cat.security"] = (C(0xb3781b), C(0xd29559)),
            ["cat.jobs"] = (C(0x6e3015), C(0xb05424)), ["cat.games"] = (C(0x572b83), C(0xbebde8)),
        };
        public const string Font = "Segoe UI Variable Text, Segoe UI";
        public const double FsXs = 12, FsSm = 13, FsMd = 14, FsLg = 20, FsXl = 28;
        public const double Sp1 = 4, Sp2 = 8, Sp3 = 12, Sp4 = 16, Sp5 = 24, Sp6 = 32;
        public const double RSm = 4, RMd = 8, Row = 40, Ctl = 36, Dot = 8, Hair = 1;
        public const double Ring = 132, RingStroke = 10, ChartH = 180, ChartHSm = 72, PageMax = 1200;
        public const double ChartPadL = 34, ChartPadR = 64, ChartPadT = 8, ChartPadB = 20, ChartPadBSm = 6, LabelGap = 6;
        // the two-column rows stack under this page width; the decisions table turns into two-line rows under TableMin
        public const double TwoColMin = 760, TableMin = 640;
        public const double WindowW = 1040, WindowH = 860, WindowMinW = 400, WindowMinH = 360, NarrowW = 420;
        public const int RefreshMs = 3000, RefreshHiddenMs = 20000, LostMs = 9000, BalloonMs = 3000;
        // the engine's own budget (as the web view shows it): CPU 1-minute average and memory
        public const double BudgetCpuPct = 0.5, MeterCpuMax = 1, BudgetRamMb = 80, MeterRamMax = 120;
    }

    // two panels side by side (share Ratio for the first), stacked under Tokens.TwoColMin; side by side both get
    // the taller one's height, so a row of cards has one bottom edge
    internal sealed class TwoCol : Panel
    {
        public double Ratio = 0.5, Gap = Tokens.Sp4, StackUnder = Tokens.TwoColMin;
        // First > 0: the first child keeps that width (the check ring), the second takes the rest
        public double First;
        bool Stacked(double w) => Children.Count < 2 || w < StackUnder;
        double W1(double w) => First > 0 ? First : Math.Floor((w - Gap) * Ratio);
        protected override Size MeasureOverride(Size avail)
        {
            double w = double.IsInfinity(avail.Width) ? Tokens.WindowW : avail.Width;
            if (Stacked(w))
            {
                double h = 0;
                for (int i = 0; i < Children.Count; i++) { Children[i].Measure(new Size(w, double.PositiveInfinity)); h += Children[i].DesiredSize.Height + (i > 0 ? Gap : 0); }
                return new Size(w, h);
            }
            double w1 = W1(w), w2 = w - Gap - w1;
            Children[0].Measure(new Size(w1, double.PositiveInfinity)); Children[1].Measure(new Size(w2, double.PositiveInfinity));
            return new Size(w, Math.Max(Children[0].DesiredSize.Height, Children[1].DesiredSize.Height));
        }
        protected override Size ArrangeOverride(Size size)
        {
            double w = size.Width;
            if (Stacked(w))
            {
                double y = 0;
                foreach (UIElement c in Children) { c.Arrange(new Rect(0, y, w, c.DesiredSize.Height)); y += c.DesiredSize.Height + Gap; }
                return size;
            }
            double w1 = W1(w), w2 = w - Gap - w1;
            Children[0].Arrange(new Rect(0, 0, w1, size.Height)); Children[1].Arrange(new Rect(w1 + Gap, 0, w2, size.Height));
            return size;
        }
    }

    // the busy card's "now" row: TwoCol's layout,
    // and the rows of Fit (a list inside the second column) shown only as far as the second column stays no taller than
    // the first, at least MinRows; stacked (narrow), StackedRows of them
    internal sealed class FitTwoCol : Panel
    {
        public double Ratio = 0.5, Gap = Tokens.Sp4, StackUnder = Tokens.TwoColMin;
        public Panel Fit;
        public int MinRows = 3, StackedRows = 8;
        bool Stacked(double w) => Children.Count < 2 || w < StackUnder;
        double W1(double w) => Math.Floor((w - Gap) * Ratio);
        void Rows(int k)
        {
            if (Fit == null) return;
            for (int i = 0; i < Fit.Children.Count; i++)
            {
                var v = i < k ? Visibility.Visible : Visibility.Collapsed;
                if (Fit.Children[i].Visibility != v) Fit.Children[i].Visibility = v;
            }
            // a parent measured again with the same size returns its cached height unless it is marked: mark the list and
            // every panel between it and this one, so the next Measure sees the rows just shown or hidden
            for (var e = (DependencyObject)Fit; e != null && e != this; e = VisualTreeHelper.GetParent(e)) (e as UIElement)?.InvalidateMeasure();
        }
        protected override Size MeasureOverride(Size avail)
        {
            double w = double.IsInfinity(avail.Width) ? Tokens.WindowW : avail.Width;
            int n = Fit?.Children.Count ?? 0;
            if (Stacked(w))
            {
                Rows(Math.Min(n, StackedRows));
                double h = 0;
                for (int i = 0; i < Children.Count; i++) { Children[i].Measure(new Size(w, double.PositiveInfinity)); h += Children[i].DesiredSize.Height + (i > 0 ? Gap : 0); }
                return new Size(w, h);
            }
            double w1 = W1(w), w2 = w - Gap - w1;
            Children[0].Measure(new Size(w1, double.PositiveInfinity));
            double target = Children[0].DesiredSize.Height;
            int k = n; Rows(k);
            Children[1].Measure(new Size(w2, double.PositiveInfinity));
            while (k > Math.Min(n, MinRows) && Children[1].DesiredSize.Height > target + 1)
            {
                Rows(--k);
                Children[1].Measure(new Size(w2, double.PositiveInfinity));
            }
            return new Size(w, Math.Max(target, Children[1].DesiredSize.Height));
        }
        protected override Size ArrangeOverride(Size size)
        {
            double w = size.Width;
            if (Stacked(w))
            {
                double y = 0;
                foreach (UIElement c in Children) { c.Arrange(new Rect(0, y, w, c.DesiredSize.Height)); y += c.DesiredSize.Height + Gap; }
                return size;
            }
            double w1 = W1(w), w2 = w - Gap - w1;
            Children[0].Arrange(new Rect(0, 0, w1, size.Height)); Children[1].Arrange(new Rect(w1 + Gap, 0, w2, size.Height));
            return size;
        }
    }
    internal abstract class Drawn : FrameworkElement
    {
        protected Brush B(string role) => (TryFindResource("c." + role) as Brush) ?? Brushes.Gray;
        protected FormattedText Text(string s, double size, string role, bool strong = false) =>
            new FormattedText(s, CultureInfo.CurrentCulture, FlowDirection.LeftToRight,
                new Typeface(new FontFamily(Tokens.Font), FontStyles.Normal, strong ? FontWeights.SemiBold : FontWeights.Normal, FontStretches.Normal),
                size, B(role), VisualTreeHelper.GetDpi(this).PixelsPerDip);
    }

    // a time-series line chart in the web view's language: grid lines with % labels on the left, the line, its last
    // value labelled at the right end, "<span> ago" and "now" under the axis, an optional dashed budget line
    internal sealed class LineChart : Drawn
    {
        public List<(double T, double V)> Points = new();
        public double Max = 100, ChartHeight = Tokens.ChartH, PadL = Tokens.ChartPadL;
        public double[] GridAt = Array.Empty<double>();
        public double? Budget;
        public bool Axis, Hover;
        public string LineRole = "pc", Empty = "";
        public Func<double, string> Label = v => Math.Round(v).ToString(CultureInfo.InvariantCulture);
        public Func<double, string> HoverLabel;
        int hover = -1;

        public LineChart() { SnapsToDevicePixels = true; }
        protected override Size MeasureOverride(Size a) => new Size(double.IsInfinity(a.Width) ? 300 : a.Width, Points.Count < 2 && Empty.Length == 0 ? 0 : ChartHeight);

        double PadB => Axis ? Tokens.ChartPadB : Tokens.ChartPadBSm;
        double X(double t) { double t0 = Points[0].T, span = Math.Max(Points[^1].T - t0, 1); return PadL + (t - t0) / span * (ActualWidth - PadL - Tokens.ChartPadR); }
        double Y(double v) => Tokens.ChartPadT + (1 - Math.Min(Math.Max(v, 0), Max) / Max) * (ChartHeight - Tokens.ChartPadT - PadB);

        protected override void OnMouseMove(MouseEventArgs e)
        {
            if (!Hover || Points.Count < 2) return;
            double x = e.GetPosition(this).X; int bi = 0; double bd = double.MaxValue;
            for (int i = 0; i < Points.Count; i++) { double d = Math.Abs(X(Points[i].T) - x); if (d < bd) { bd = d; bi = i; } }
            if (bi != hover) { hover = bi; InvalidateVisual(); }
        }
        protected override void OnMouseLeave(MouseEventArgs e) { if (hover >= 0) { hover = -1; InvalidateVisual(); } }

        protected override void OnRender(DrawingContext dc)
        {
            double W = ActualWidth;
            dc.DrawRectangle(Brushes.Transparent, null, new Rect(0, 0, W, ChartHeight));
            if (Points.Count < 2)
            {
                if (Empty.Length == 0) return;
                var e = Text(Empty, Tokens.FsSm, "t2"); e.MaxTextWidth = Math.Max(40, W - 2 * Tokens.Sp4); e.TextAlignment = TextAlignment.Center;
                dc.DrawText(e, new Point(Tokens.Sp4, (ChartHeight - e.Height) / 2));
                return;
            }
            var grid = new Pen(B("line"), Tokens.Hair); grid.Freeze();
            foreach (var g in GridAt)
            {
                double y = Math.Round(Y(g)) + 0.5;
                dc.DrawLine(grid, new Point(PadL, y), new Point(W - Tokens.ChartPadR, y));
                var t = Text(g.ToString(CultureInfo.InvariantCulture) + "%", Tokens.FsXs, "t3");
                dc.DrawText(t, new Point(PadL - Tokens.LabelGap - t.Width, y - t.Height / 2));
            }
            if (Budget is double b)
            {
                var bp = new Pen(B("warn"), 1.5) { DashStyle = new DashStyle(new double[] { 4, 3 }, 0) }; bp.Freeze();
                double y = Y(b);
                dc.DrawLine(bp, new Point(PadL, y), new Point(W - Tokens.ChartPadR, y));
                var t = Text("budget", Tokens.FsXs, "warn");
                dc.DrawText(t, new Point(W - Tokens.ChartPadR + Tokens.LabelGap, y - t.Height / 2));
            }
            var geo = new StreamGeometry();
            using (var g = geo.Open())
            {
                g.BeginFigure(new Point(X(Points[0].T), Y(Points[0].V)), false, false);
                for (int i = 1; i < Points.Count; i++) g.LineTo(new Point(X(Points[i].T), Y(Points[i].V)), true, true);
            }
            geo.Freeze();
            var lp = new Pen(B(LineRole), 2) { LineJoin = PenLineJoin.Round, StartLineCap = PenLineCap.Round, EndLineCap = PenLineCap.Round }; lp.Freeze();
            dc.DrawGeometry(null, lp, geo);
            var last = Points[^1];
            var lab = Text(Label(last.V), Tokens.FsXs, LineRole == "pc" ? "t2" : LineRole, true);
            double ly = Y(last.V) - lab.Height / 2;
            if (Budget is double bb && Math.Abs(Y(last.V) - Y(bb)) < lab.Height) ly = Y(last.V) + (Y(last.V) < Y(bb) ? -lab.Height : 2);
            ly = Math.Max(0, Math.Min(ChartHeight - lab.Height, ly));
            dc.DrawText(lab, new Point(X(last.T) + Tokens.LabelGap, ly));
            if (Axis)
            {
                var a0 = Text(Format.Dur(last.T - Points[0].T) + " ago", Tokens.FsXs, "t3");
                dc.DrawText(a0, new Point(PadL, ChartHeight - a0.Height));
                var a1 = Text("now", Tokens.FsXs, "t3");
                dc.DrawText(a1, new Point(W - Tokens.ChartPadR - a1.Width, ChartHeight - a1.Height));
            }
            if (hover >= 0 && hover < Points.Count && HoverLabel != null)
            {
                var p = Points[hover]; double x = X(p.T), y = Y(p.V);
                var cp = new Pen(B("t3"), 1); cp.Freeze();
                dc.DrawLine(cp, new Point(x, Tokens.ChartPadT), new Point(x, ChartHeight - PadB));
                dc.DrawEllipse(B(LineRole), null, new Point(x, y), 3.5, 3.5);
                var tt = Text(HoverLabel(p.V) + " at " + Format.Clock(p.T), Tokens.FsXs, "t1");
                double bw = tt.Width + 2 * Tokens.Sp2, bh = tt.Height + Tokens.Sp1 * 2;
                double bx = Math.Max(0, Math.Min(W - bw, x - bw / 2)), by = Math.Max(0, y - bh - Tokens.Sp2);
                dc.DrawRoundedRectangle(B("s1"), new Pen(B("line"), 1), new Rect(bx, by, bw, bh), Tokens.RSm, Tokens.RSm);
                dc.DrawText(tt, new Point(bx + Tokens.Sp2, by + Tokens.Sp1));
            }
        }
    }

    // the promotion checks as a ring of N segments (met = accent, unmet = track) with "N" over "of M met"
    internal sealed class CheckRing : Drawn
    {
        public bool[] Met = Array.Empty<bool>();
        protected override Size MeasureOverride(Size a) => Met.Length == 0 ? new Size(0, 0) : new Size(Tokens.Ring, Tokens.Ring);
        protected override void OnRender(DrawingContext dc)
        {
            int n = Met.Length; if (n == 0) return;
            double c = Tokens.Ring / 2, r = c - Tokens.RingStroke / 2 - 1, gap = 6 / r;
            for (int pass = 0; pass < 2; pass++)
                for (int i = 0; i < n; i++)
                {
                    if (pass == 1 && !Met[i]) continue;
                    double a0 = (double)i / n * 2 * Math.PI - Math.PI / 2 + gap / 2, a1 = (double)(i + 1) / n * 2 * Math.PI - Math.PI / 2 - gap / 2;
                    var fig = new PathFigure { StartPoint = new Point(c + r * Math.Cos(a0), c + r * Math.Sin(a0)) };
                    fig.Segments.Add(new ArcSegment(new Point(c + r * Math.Cos(a1), c + r * Math.Sin(a1)), new Size(r, r), 0, a1 - a0 > Math.PI, SweepDirection.Clockwise, true));
                    var g = new PathGeometry(new[] { fig }); g.Freeze();
                    var pen = new Pen(B(pass == 0 ? "s3" : "acc"), Tokens.RingStroke); pen.Freeze();
                    dc.DrawGeometry(null, pen, g);
                }
            var big = Text(Met.Count(m => m).ToString(CultureInfo.InvariantCulture), Tokens.FsXl, "t1", true);
            var of = Text($"of {n} met", Tokens.FsXs, "t2");
            double top = c - (big.Height + of.Height) / 2;
            dc.DrawText(big, new Point(c - big.Width / 2, top));
            dc.DrawText(of, new Point(c - of.Width / 2, top + big.Height));
        }
    }

    // a value against its budget: the bar fills to value/max, a tick marks the budget; over budget fills in "bad"
    internal sealed class BudgetBar : Drawn
    {
        public double Value, Max = 1, Budget = 0.5;
        protected override Size MeasureOverride(Size a) => new Size(double.IsInfinity(a.Width) ? 200 : a.Width, 14);
        protected override void OnRender(DrawingContext dc)
        {
            double W = ActualWidth, top = 3, h = 8;
            dc.DrawRoundedRectangle(B("s3"), null, new Rect(0, top, W, h), h / 2, h / 2);
            double f = Math.Max(0, Math.Min(1, Value / Max));
            if (f > 0) dc.DrawRoundedRectangle(B(Value > Budget ? "bad" : "acc"), null, new Rect(0, top, Math.Max(h, W * f), h), h / 2, h / 2);
            double bx = Math.Round(W * Budget / Max);
            dc.DrawRectangle(B("t2"), null, new Rect(bx - 1, 0, 2, 14));
        }
    }

    // a horizontal stacked bar: one segment per outcome (Format.OutcomeOrder, its Format.Fill colour), length = total of
    // Max, a 2 px gap between segments; the row's count is a text beside it (never only the bar)
    internal sealed class StackBar : Drawn
    {
        public List<(string Fill, int N)> Parts = new();
        public double Max = 1, BarH = 12;
        protected override Size MeasureOverride(Size a) => new Size(double.IsInfinity(a.Width) ? 200 : a.Width, BarH);
        protected override void OnRender(DrawingContext dc)
        {
            double W = ActualWidth, x = 0, total = Parts.Sum(p => p.N);
            dc.DrawRoundedRectangle(B("s2"), null, new Rect(0, 0, W, BarH), Tokens.RSm / 2, Tokens.RSm / 2);
            if (total <= 0 || Max <= 0) return;
            foreach (var p in Parts.Where(p => p.N > 0))
            {
                double w = Math.Max(2, W * p.N / Max - 2);
                dc.DrawRoundedRectangle(B(p.Fill), null, new Rect(x, 0, Math.Min(w, Math.Max(0, W - x)), BarH), Tokens.RSm / 2, Tokens.RSm / 2);
                x += w + 2;
            }
        }
    }

    // decisions over time: columns per time slot, stacked by outcome, count grid on the left (0, half, max), "<span> ago"
    // and "now" under the axis, as the CPU chart
    internal sealed class ColumnChart : Drawn
    {
        public List<List<(string Fill, int N)>> Buckets = new();
        public double Span;
        public double ChartHeight = 140;
        protected override Size MeasureOverride(Size a) => new Size(double.IsInfinity(a.Width) ? 300 : a.Width, Buckets.Count == 0 ? 0 : ChartHeight);
        static int Nice(int v) { if (v <= 2) return 2; double m = Math.Pow(10, Math.Floor(Math.Log10(v))); foreach (var k in new[] { 1, 2, 5, 10 }) if (k * m >= v) return (int)(k * m); return v; }
        protected override void OnRender(DrawingContext dc)
        {
            if (Buckets.Count == 0) return;
            double W = ActualWidth, padL = Tokens.ChartPadL, padR = Tokens.Sp2, top = Tokens.ChartPadT, bot = Tokens.ChartPadB;
            int max = Nice(Buckets.Max(b => b.Sum(p => p.N)));
            double H = ChartHeight - top - bot;
            double Y(double v) => top + (1 - v / max) * H;
            var grid = new Pen(B("line"), Tokens.Hair); grid.Freeze();
            foreach (var g in new[] { 0, max / 2, max }.Distinct())
            {
                double y = Math.Round(Y(g)) + 0.5;
                dc.DrawLine(grid, new Point(padL, y), new Point(W - padR, y));
                var t = Text(g.ToString(CultureInfo.InvariantCulture), Tokens.FsXs, "t3");
                dc.DrawText(t, new Point(padL - Tokens.LabelGap - t.Width, y - t.Height / 2));
            }
            double slot = (W - padL - padR) / Buckets.Count, cw = Math.Max(2, slot - Math.Min(6, slot * 0.3));
            for (int i = 0; i < Buckets.Count; i++)
            {
                double x = padL + i * slot + (slot - cw) / 2, acc = 0;
                foreach (var p in Buckets[i].Where(p => p.N > 0))
                {
                    double y0 = Y(acc + p.N), y1 = Y(acc);
                    dc.DrawRectangle(B(p.Fill), null, new Rect(x, y0, cw, Math.Max(1, y1 - y0 - 1)));
                    acc += p.N;
                }
            }
            var a0 = Text(Format.Dur(Span) + " ago", Tokens.FsXs, "t3");
            dc.DrawText(a0, new Point(padL, ChartHeight - a0.Height));
            var a1 = Text("now", Tokens.FsXs, "t3");
            dc.DrawText(a1, new Point(W - padR - a1.Width, ChartHeight - a1.Height));
        }
    }

    // the words and number formats of the web view (src/view.html), so both surfaces say the same thing
    internal static class Format
    {
        public static readonly Dictionary<string, (string Name, string Desc)> Part = new()
        {
            ["rules"] = ("Your app rules", "Priority and cores you set per app"),
            ["restraint"] = ("Background calming", "Slows busy background apps while you work"),
            ["power"] = ("Power plan", "High performance only when it pays off"),
            ["hold"] = ("Game hold", "Pauses our own jobs while you play"),
            ["learner"] = ("Learning", "Tries one setting at a time per game, keeps what wins"),
            ["jobs"] = ("Low priority for your jobs", "Your background jobs run when nothing else needs the PC"),
            ["hold-disk"] = ("Busy-disk pause", "Pauses disk-heavy jobs while the disk is slow"),
            ["hold-memory"] = ("Low-memory pause", "Pauses jobs that keep growing while RAM runs out"),
            ["calm"] = ("Choke relief", "Slows background apps when the PC chokes or a game runs"),
            ["hold-choke"] = ("Choke pause", "Pauses your jobs when slowing background apps was not enough"),
        };
        // the parts for your own background jobs: shown only where they are switched on (src/jobs.rs)
        public static readonly string[] JobParts = { "jobs", "hold-disk", "hold-memory", "hold-choke" };
        public static readonly string[] PartOrder = { "rules", "restraint", "calm", "power", "hold", "learner" };
        // the parts a page lists and counts now
        public static string[] PartsNow(System.Text.Json.Nodes.JsonObject modes) => PartOrder.Concat(JobParts.Where(p => modes?[p] is System.Text.Json.Nodes.JsonValue v && v.TryGetValue<string>(out var m) && m == "live")).ToArray();
        // the stacking and legend order of outcomes, and each one's bar fill (would-do in the neutral chart grey, so what
        // was changed, blocked or failed stands out)
        public static readonly string[] OutcomeOrder = { "live", "shadow", "denied", "failed", "unrestorable", "undo", "dropped" };
        public static string Fill(string kind) => kind == "shadow" ? "pc" : kind == "dropped" ? "ctrl" : Out.TryGetValue(kind, out var o) ? o.Role : "ctrl";
        // decision kind -> (state role, word)
        public static readonly Dictionary<string, (string Role, string Word)> Out = new()
        {
            ["shadow"] = ("watch", "Only logged"), ["live"] = ("acc", "Done"), ["denied"] = ("warn", "Blocked"), ["failed"] = ("bad", "Failed"),
            ["undo"] = ("t2", "Undone"), ["dropped"] = ("t3", "Skipped"), ["unrestorable"] = ("bad", "Could not undo"),
            ["ended"] = ("bad", "Ended"), ["reported"] = ("warn", "Reported"),
        };
        public static readonly Dictionary<string, string> Next = new()
        {
            ["days"] = "Leave Paceline running: this check needs more days of real data.",
            ["budget"] = "Nothing to do: the budget check passes once 7 clean days are on record.",
            ["games"] = "Play a game with Paceline running, so it can check that it spots games correctly.",
            ["presentmon"] = "Put PresentMon in Paceline's tools folder and play once, so the cost of frame-time capture gets measured.",
        };
        static readonly Dictionary<string, string> Prio = new() { ["idle"] = "lowest", ["below_normal"] = "below normal", ["normal"] = "normal", ["above_normal"] = "above normal", ["high"] = "high" };

        public static string What(System.Text.Json.Nodes.JsonNode a)
        {
            if (a == null) return "-";
            if (a is System.Text.Json.Nodes.JsonValue v && v.TryGetValue<string>(out var s)) return s == "suspend" ? "Pause" : Cap(s);
            if (a is System.Text.Json.Nodes.JsonObject o && o.Count > 0)
            {
                var kv = o.First(); string k = kv.Key; var val = kv.Value; string vs = val is System.Text.Json.Nodes.JsonValue jv && jv.TryGetValue<string>(out var x) ? x : "";
                switch (k)
                {
                    case "priority": return "Priority: " + (Prio.TryGetValue(vs, out var p) ? p : vs);
                    case "io_priority": return "Disk priority: " + vs.Replace("_", " ");
                    case "cpu_sets": return val is System.Text.Json.Nodes.JsonArray arr && arr.Count > 0 ? $"Run on {arr.Count} chosen cores" : "Run on all cores";
                    case "restrain": return vs == "full" ? "Calm down: strong" : "Calm down: light";
                    case "power_plan": return "Power plan: " + vs.Replace("_", " ");
                    default: return k;
                }
            }
            return "-";
        }

        // a part in watch mode writes down what it would have done without doing it ("would do" was unclear): say
        // it in plain words, e.g. "would lower llama-server.exe to Below normal"
        public const string LoggedLong = "Only logged (watch mode, not done)";
        public const string WatchHint = "A part in watch mode writes down what it would have done, without doing it. Learning turns on in Settings; Background calming and Game hold turn on in the settings file, or by themselves once the health checks are met.";
        static readonly Dictionary<string, int> PrioRank = new() { ["idle"] = 1, ["below_normal"] = 2, ["normal"] = 3, ["above_normal"] = 4, ["high"] = 5 };
        static readonly Dictionary<string, (string Word, int Rank)> Before = new() { ["0x40"] = ("Low", 1), ["0x4000"] = ("Below normal", 2), ["0x20"] = ("Normal", 3), ["0x8000"] = ("Above normal", 4), ["0x80"] = ("High", 5) };
        static string Cap(string s) => string.IsNullOrEmpty(s) ? s : char.ToUpperInvariant(s[0]) + s.Substring(1);
        public static string Would(System.Text.Json.Nodes.JsonNode a, string exe, string before = null)
        {
            string app = string.IsNullOrEmpty(exe) || exe == "system" ? "the whole PC" : exe;
            if (a is System.Text.Json.Nodes.JsonValue v && v.TryGetValue<string>(out var s)) return s == "suspend" ? $"would pause {app}" : $"would {s} {app}";
            if (a is System.Text.Json.Nodes.JsonObject o && o.Count > 0)
            {
                var kv = o.First(); var val = kv.Value; string vs = val is System.Text.Json.Nodes.JsonValue jv && jv.TryGetValue<string>(out var x) ? x : "";
                switch (kv.Key)
                {
                    case "priority":
                        string to = Cap(Prio.TryGetValue(vs, out var p) ? (p == "lowest" ? "low" : p) : vs);
                        bool known = PrioRank.TryGetValue(vs, out var r);
                        if (before != null && Before.TryGetValue(before, out var b) && known && r != b.Rank)
                            return $"would {(r < b.Rank ? "lower" : "raise")} {app} from {b.Word} to {to}";
                        return $"would {(known && r < 3 ? "lower" : known && r > 3 ? "raise" : "set")} {app} to {to}";
                    case "io_priority": return $"would set {app}'s disk priority to {vs.Replace("_", " ")}";
                    case "cpu_sets": return val is System.Text.Json.Nodes.JsonArray arr && arr.Count > 0 ? $"would run {app} on {arr.Count} chosen cores" : $"would let {app} run on all cores";
                    case "restrain": return vs == "full" ? $"would slow {app} strongly" : $"would slow {app} a little";
                    case "power_plan": return $"would switch the power plan to {vs.Replace("_", " ")}";
                    default: return $"would {kv.Key.Replace("_", " ")} {app}";
                }
            }
            return "would act on " + app;
        }

        // what an action did, in the past tense (the process timeline's one plain sentence)
        public static string Did(System.Text.Json.Nodes.JsonNode a)
        {
            if (a is System.Text.Json.Nodes.JsonValue v && v.TryGetValue<string>(out var s)) return s == "suspend" ? "paused" : s == "end" ? "ended" : s.Replace("_", " ");
            if (a is System.Text.Json.Nodes.JsonObject o && o.Count > 0)
            {
                var kv = o.First(); var val = kv.Value; string vs = val is System.Text.Json.Nodes.JsonValue jv && jv.TryGetValue<string>(out var x) ? x : "";
                switch (kv.Key)
                {
                    case "priority": return "set to " + (Prio.TryGetValue(vs, out var p) ? (p == "lowest" ? "low" : p) : vs) + " priority";
                    case "io_priority": return "set to " + vs.Replace("_", " ") + " disk priority";
                    case "cpu_sets": return val is System.Text.Json.Nodes.JsonArray arr && arr.Count > 0 ? $"moved to {arr.Count} chosen cores" : "let run on all cores";
                    case "restrain": return vs == "full" ? "slowed down strongly" : "slowed down a little";
                    case "power_plan": return "switched the power plan to " + vs.Replace("_", " ");
                    default: return kv.Key.Replace("_", " ");
                }
            }
            return "acted";
        }
        // why, in plain words: the engine's reason without its part prefixes and nested brackets ("Only logged, would pause python.exe (Game hold: would do: game running: our jobs held (no timed release))" was unreadable)
        public static string PlainWhy(string feature, string reason)
        {
            string r = (reason ?? "").Trim();
            foreach (var pre in new[] { "would do: ", "shadow: " }) if (r.StartsWith(pre, StringComparison.OrdinalIgnoreCase)) r = r.Substring(pre.Length);
            string Named(string head)
            {
                int i = r.IndexOf('('); int j = i >= 0 ? r.IndexOf(')', i) : -1;
                string n = i >= 0 && j > i ? r.Substring(i + 1, j - i - 1).Trim() : "";
                return n.EndsWith(".exe", StringComparison.OrdinalIgnoreCase) ? $"{head} ({n})" : head;
            }
            // the job parts' reasons are written to be read as they are (src/jobs.rs)
            if (feature != null && (feature == "calm" || JobParts.Contains(feature))) return r.Length > 160 ? r.Substring(0, 157) + "..." : r;
            if (r.Contains("your pause file", StringComparison.Ordinal)) return r.StartsWith("your pause file is there", StringComparison.Ordinal) ? "your pause file is there" : "your pause file was taken away";
            if (feature == "hold" || r.Contains("game", StringComparison.OrdinalIgnoreCase) || r.Contains("RecBox", StringComparison.Ordinal))
            {
                if (r.StartsWith("quiet window", StringComparison.OrdinalIgnoreCase)) return "the game had ended";
                if (r.Contains("switched off", StringComparison.OrdinalIgnoreCase)) return "the game hold was switched off";
                if (r.Contains("RecBox", StringComparison.Ordinal)) return "a recording was on";
                if (r.Contains("game", StringComparison.OrdinalIgnoreCase)) return Named("a game was running");
            }
            if (string.IsNullOrEmpty(r)) return Part.TryGetValue(feature ?? "", out var pn) ? pn.Name.ToLowerInvariant() : "no reason given";
            // the first clause only, no brackets
            int cut = r.IndexOfAny(new[] { '(', ';' });
            if (cut > 0) r = r.Substring(0, cut).TrimEnd(' ', ':', ',');
            return r.Length > 90 ? r.Substring(0, 87) + "..." : r;
        }
        public static string Sentence(string kind, string feature, System.Text.Json.Nodes.JsonNode action, string reason)
        {
            string did = Did(action), why = PlainWhy(feature, reason);
            return kind switch
            {
                "shadow" => $"Would have {did}: {why} (watch mode, nothing done)",
                "live" => $"{Cap(did)}: {why}",
                "undo" => $"Put back: {why}",
                "denied" => $"Blocked, not {did}: {why}",
                "failed" => $"Could not be {did}: {why}",
                "unrestorable" => $"Could not be put back: {why}",
                "dropped" => $"Skipped: {why}",
                "ended" => $"Ended: {why}",
                "reported" => $"Reported: {why}",
                _ => $"{Cap(did)}: {why}",
            };
        }

        public static string Dur(double secs)
        {
            long s = (long)Math.Max(0, Math.Round(secs));
            long d = s / 86400, h = s % 86400 / 3600, m = s % 3600 / 60, x = s % 60;
            if (d > 0) return $"{d}d{h:00}h";
            if (h > 0) return $"{h}h{m:00}m";
            if (m > 0) return $"{m}m{x:00}s";
            return $"{x}s";
        }
        public static DateTime Local(double ts) => DateTimeOffset.FromUnixTimeSeconds((long)ts).LocalDateTime;
        public static string Ago(double ts, double now)
        {
            double s = now - ts;
            if (s < 45) return "just now";
            if (s < 3600) return Dur(s) + " ago";
            return Local(ts).ToString("MMM d, HH:mm", CultureInfo.CurrentCulture);
        }
        public static string Clock(double ts) => Local(ts).ToString("HH:mm:ss", CultureInfo.CurrentCulture);
        public static string Full(double ts) => Local(ts).ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.CurrentCulture);
        public static string Count(long n, string w) => $"{n} {w}{(n == 1 ? "" : "s")}";
        public static string Count(long n, string one, string many) => $"{n} {(n == 1 ? one : many)}";
    }
}
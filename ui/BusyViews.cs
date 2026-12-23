// The busy card's drawn views ("How busy your PC is": the top processes, where they come from, their priority and cores, over minutes, hours or days).
// One legend everywhere: load bands calm / busy / maxed out (calm, warn, bad), process
// kinds (Load.Cats), game time (cat.games), Paceline's changes (acc) and undos (t3). Colour is never the only cue: each
// band, kind and marker also has a word in the legend, the reading line or the row.
using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Windows;
using System.Windows.Input;
using System.Windows.Media;

namespace PacelineApp
{
    internal static class Load
    {
        public const double Busy = 50, Maxed = 85;
        public static string Role(double pct) => pct > Maxed ? "bad" : pct >= Busy ? "warn" : "calm";
        public static string Word(double pct) => pct > Maxed ? "maxed out" : pct >= Busy ? "busy" : "calm";
        // one colour and one word per kind of process, the same in the top list, the kind bar and the legend
        public static readonly (string Key, string Role, string Word, string Hint)[] Cats =
        {
            ("system", "cat.system", "Windows", "Windows and its services"),
            ("security", "cat.security", "Security", "Windows Defender and other security tools"),
            ("jobs", "cat.jobs", "Your jobs", "agents, builds and scripts (what the game hold pauses)"),
            ("games", "cat.games", "Games", "a game Paceline saw running"),
            ("apps", "pc", "Apps", "everything else you run"),
            ("other", "ctrl", "Short-lived and ended", "processes that started and ended between two looks (compilers, quick tools)"),
        };
        public static string CatRole(string k) => Cats.FirstOrDefault(c => c.Key == k).Role ?? "pc";
        public static string CatWord(string k) => Cats.FirstOrDefault(c => c.Key == k).Word ?? "Apps";
        public static string Cores(double c) => c >= 9.95 ? Math.Round(c).ToString(CultureInfo.InvariantCulture) : c >= 0.095 ? c.ToString("0.0", CultureInfo.InvariantCulture) : c > 0 ? "under 0.1" : "0";
    }

    // the load over a range: calm / busy / maxed-out zones, game time as bands, the low-to-high range of each step as a
    // shade with the average as the line (broken where there are no samples), Paceline's changes and undos as ticks under
    // the axis, "no data yet" before the first sample, time labels ending in "now"
    internal sealed class RangeChart : Drawn
    {
        public List<LoadStep> Steps = new();
        public double From, To; public int StepSecs = 20; public bool Live;
        public List<(double A, double B)> Games = new();
        public List<double> Changes = new(), Undos = new();
        public double FirstData = double.NaN;
        // samples exist before the range: the shade before the first sample reads "Paceline was not running"
        public bool DataBefore;
        public string Empty = "";
        public double ChartHeight = 230;
        const double PadT = 8, MarkH = 16, AxisH = 18;
        // the right pad holds the named end labels ("CPU 100% now", "RAM 100% now"), wider than the other charts' pad
        static double PadL => Tokens.ChartPadL; const double PadR = 96;
        // the end labels as last drawn (text and box), for the render check (PACELINE_RENDER_TEXT)
        internal readonly List<(string Text, Rect Box)> EndLabels = new();
        double PlotB => ChartHeight - MarkH - AxisH;
        // the gaps' labels as last drawn, each with its gap's left and right edge, for the render check
        internal readonly List<(string Text, Rect Box, double A, double B)> GapLabels = new();
        // where the line breaks, and why. Live samples come from one engine run,
        // so a gap there is the PC asleep (its awake time stood still) or the engine getting no turn; a stored range cannot
        // tell these from Paceline switched off
        double GapSecs => Live ? 15 : StepSecs * 1.5;
        internal List<(double A, double B, string Why)> Gaps()
        {
            var res = new List<(double A, double B, string Why)>();
            const string stored = "no reading, Paceline was off or the PC asleep or too busy";
            void Add(double a, double b, string why) { a = Math.Max(a, From); b = Math.Min(b, To); if (b > a) res.Add((a, b, why)); }
            double end(LoadStep s) => Live ? s.T0 : s.T0 + StepSecs;
            for (int i = 1; i < Steps.Count; i++)
            {
                LoadStep p = Steps[i - 1], q = Steps[i]; double d = q.T0 - p.T0, awake = q.Awake - p.Awake;
                if (d > GapSecs) Add(end(p), q.T0, !Live ? stored : !(awake >= 0) ? "no reading" : d - awake > d / 2 ? "no reading, PC asleep" : "no reading, PC too busy");
            }
            // up to now: stored samples reach the disk minutes late, so only a longer silence is a gap
            if (Steps.Count > 0 && To - end(Steps[^1]) > (Live ? 30 : Math.Max(900, GapSecs))) Add(end(Steps[^1]), To, Live ? "no reading yet" : stored);
            return res;
        }
        // the gaps in words, for the line under the chart: a live gap by its number on the chart, a stored one by the one
        // reason they share
        internal string GapWords()
        {
            var gaps = Gaps();
            if (!Live) return gaps.Count == 0 ? "" : $" {Format.Count(gaps.Count, "gap")} (shaded): {gaps[0].Why}.";
            return string.Concat(gaps.Select((g, i) => (g.Why, No: i + 1)).GroupBy(g => g.Why).Select(g => $" {(g.Count() == 1 ? "Gap" : "Gaps")} {string.Join(", ", g.Select(x => x.No))}: {g.Key}."));
        }
        int hover = -1;

        public RangeChart() { SnapsToDevicePixels = true; }
        protected override Size MeasureOverride(Size a) => new Size(double.IsInfinity(a.Width) ? 600 : a.Width, ChartHeight);
        double X(double t) => PadL + (t - From) / Math.Max(1, To - From) * (ActualWidth - PadL - PadR);
        double Y(double v) => PadT + (1 - Math.Clamp(v, 0, 100) / 100) * (PlotB - PadT);
        double Mid(LoadStep s) => Live ? s.T0 : Math.Min(To, s.T0 + StepSecs / 2.0);
        Brush A(string role, double op) { var b = B(role).Clone(); b.Opacity = op; b.Freeze(); return b; }

        protected override void OnMouseMove(MouseEventArgs e)
        {
            if (Steps.Count == 0) return;
            double x = e.GetPosition(this).X; int bi = -1; double bd = 24;
            for (int i = 0; i < Steps.Count; i++) { if (Mid(Steps[i]) < From) continue; double d = Math.Abs(X(Mid(Steps[i])) - x); if (d < bd) { bd = d; bi = i; } }
            if (bi != hover) { hover = bi; InvalidateVisual(); }
        }
        protected override void OnMouseLeave(MouseEventArgs e) { if (hover >= 0) { hover = -1; InvalidateVisual(); } }

        protected override void OnRender(DrawingContext dc)
        {
            double W = ActualWidth, x0 = PadL, x1 = W - PadR;
            EndLabels.Clear(); GapLabels.Clear();
            if (x1 - x0 < 40) return;
            dc.DrawRectangle(Brushes.Transparent, null, new Rect(0, 0, W, ChartHeight));
            // load zones
            dc.DrawRectangle(A("calm", 0.10), null, new Rect(x0, Y(Load.Busy), x1 - x0, Y(0) - Y(Load.Busy)));
            dc.DrawRectangle(A("warn", 0.09), null, new Rect(x0, Y(Load.Maxed), x1 - x0, Y(Load.Busy) - Y(Load.Maxed)));
            dc.DrawRectangle(A("bad", 0.09), null, new Rect(x0, Y(100), x1 - x0, Y(Load.Maxed) - Y(100)));
            var grid = new Pen(B("line"), Tokens.Hair); grid.Freeze();
            foreach (var g in new double[] { 0, Load.Busy, Load.Maxed, 100 })
            {
                double y = Math.Round(Y(g)) + 0.5;
                dc.DrawLine(grid, new Point(x0, y), new Point(x1, y));
                var t = Text(g.ToString(CultureInfo.InvariantCulture) + "%", Tokens.FsXs, "t3");
                dc.DrawText(t, new Point(x0 - Tokens.LabelGap - t.Width, y - t.Height / 2));
            }
            // game time
            foreach (var (ga, gb) in Games)
            {
                double a = Math.Max(From, ga), b = Math.Min(To, gb);
                if (b <= a) continue;
                double xa = X(a), xb = Math.Max(X(b), xa + 2);
                dc.DrawRectangle(A("cat.games", 0.22), null, new Rect(xa, PadT, xb - xa, PlotB - PadT));
                if (xb - xa > 44) { var gt = Text("game", Tokens.FsXs, "t2"); dc.DrawText(gt, new Point(xa + 4, PadT + 2)); }
            }
            // before the first sample: no data yet
            double first = Steps.Count > 0 ? Steps[0].T0 : FirstData;
            if (double.IsNaN(first) || first > From + StepSecs * 1.5)
            {
                double xe = double.IsNaN(first) ? x1 : X(first);
                dc.DrawRectangle(A("s3", 0.75), null, new Rect(x0, PadT, xe - x0, PlotB - PadT));
                string word = double.IsNaN(first) ? Empty : DataBefore ? "Paceline was not running" : "no data yet";
                if (xe - x0 > 90 && !string.IsNullOrEmpty(word))
                {
                    var nt = Text(word, Tokens.FsSm, "t2"); nt.MaxTextWidth = Math.Max(60, xe - x0 - 16); nt.TextAlignment = TextAlignment.Center;
                    dc.DrawText(nt, new Point(x0 + 8, (PadT + PlotB - nt.Height) / 2));
                }
            }
            var gaps = Gaps();
            foreach (var g in gaps) dc.DrawRectangle(A("s3", 0.75), null, new Rect(X(g.A), PadT, X(g.B) - X(g.A), PlotB - PadT));
            // low-to-high shade and the average line, in runs without gaps; a sample older than the range is off the plot, so
            // the lines are clipped to it
            if (Steps.Count > 0)
            {
                dc.PushClip(new RectangleGeometry(new Rect(x0, 0, x1 - x0, ChartHeight)));
                var band = A("pc", 0.28);
                var lp = new Pen(B("t1"), 1.75) { LineJoin = PenLineJoin.Round, StartLineCap = PenLineCap.Round, EndLineCap = PenLineCap.Round }; lp.Freeze();
                double gap = GapSecs;
                int s0 = 0;
                for (int i = 1; i <= Steps.Count; i++)
                {
                    if (i < Steps.Count && Steps[i].T0 - Steps[i - 1].T0 <= gap) continue;
                    var run = Steps.GetRange(s0, i - s0); s0 = i;
                    if (!Live && run.Any(r => r.Max > r.Min))
                    {
                        var bg = new StreamGeometry();
                        using (var g = bg.Open())
                        {
                            g.BeginFigure(new Point(X(Mid(run[0])), Y(run[0].Max)), true, true);
                            foreach (var r in run.Skip(1)) g.LineTo(new Point(X(Mid(r)), Y(r.Max)), true, false);
                            for (int k = run.Count - 1; k >= 0; k--) g.LineTo(new Point(X(Mid(run[k])), Y(run[k].Min)), true, false);
                        }
                        bg.Freeze();
                        if (run.Count == 1) dc.DrawRectangle(band, null, new Rect(X(Mid(run[0])) - 2, Y(run[0].Max), 4, Math.Max(1, Y(run[0].Min) - Y(run[0].Max))));
                        else dc.DrawGeometry(band, null, bg);
                    }
                    if (run.Count == 1) { dc.DrawEllipse(B("t1"), null, new Point(X(Mid(run[0])), Y(run[0].Avg)), 2, 2); continue; }
                    var lg = new StreamGeometry();
                    using (var g = lg.Open())
                    {
                        g.BeginFigure(new Point(X(Mid(run[0])), Y(run[0].Avg)), false, false);
                        foreach (var r in run.Skip(1)) g.LineTo(new Point(X(Mid(r)), Y(r.Avg)), true, true);
                    }
                    lg.Freeze();
                    dc.DrawGeometry(null, lp, lg);
                }
                // the share of RAM in use, a dashed line on the same
                // 0 to 100% scale, broken where a step has no RAM reading
                var rp = new Pen(B("cat.system"), 1.5) { DashStyle = new DashStyle(new double[] { 3, 2 }, 0), LineJoin = PenLineJoin.Round }; rp.Freeze();
                int r0 = -1;
                for (int i = 0; i <= Steps.Count; i++)
                {
                    bool has = i < Steps.Count && !double.IsNaN(Steps[i].Ram) && (r0 < 0 || Steps[i].T0 - Steps[i - 1].T0 <= gap);
                    if (has) { if (r0 < 0) r0 = i; continue; }
                    if (r0 >= 0 && i - r0 >= 2)
                    {
                        var rg = new StreamGeometry();
                        using (var g = rg.Open())
                        {
                            g.BeginFigure(new Point(X(Mid(Steps[r0])), Y(Steps[r0].Ram)), false, false);
                            for (int k = r0 + 1; k < i; k++) g.LineTo(new Point(X(Mid(Steps[k])), Y(Steps[k].Ram)), true, true);
                        }
                        rg.Freeze(); dc.DrawGeometry(null, rp, rg);
                    }
                    r0 = i < Steps.Count && !double.IsNaN(Steps[i].Ram) ? i : -1;
                }
                dc.Pop();
                // each gap says why it is there, only inside its own shade (design gate: a wider label hid the line beside it
                // and named the next gap): a live gap by its number and reason, on up to 3 lines, else its number alone; a
                // stored one "no reading" where that fits. The line under the chart says every reason in full (GapWords)
                for (int i = 0; i < gaps.Count; i++)
                    foreach (var word in Live ? new[] { $"{i + 1}: {gaps[i].Why}", $"{i + 1}" } : new[] { gaps[i].Why, "no reading" })
                    {
                        double ga = X(gaps[i].A), gb = X(gaps[i].B), pad = word.Length < 3 ? 0 : 4;
                        var gt = Text(word, Tokens.FsXs, "t2"); double line = gt.Height;
                        if (gt.MinWidth > gb - ga - 2 * pad) continue;
                        gt.MaxTextWidth = gb - ga - 2 * pad;
                        if (gt.Height > 3.5 * line) continue;
                        double gw = gt.Width + 2 * pad;
                        var box = new Rect((ga + gb - gw) / 2, PadT + 18, gw, gt.Height + 2);
                        dc.DrawRoundedRectangle(A("s1", 0.9), null, box, Tokens.RSm / 2, Tokens.RSm / 2);
                        dc.DrawText(gt, new Point(box.X + pad, box.Y + 1));
                        GapLabels.Add((word, box, ga, gb));
                        break;
                    }
                // the values now, when the last step is at the end of the range: CPU
                // (the solid line) and RAM (the dashed line) each get a dot and a label
                // that names it; RAM only when the last step has a RAM reading (no reading: no dot, never 0)
                var last = Steps[^1];
                if (To - Mid(last) <= Math.Max(30, StepSecs * 2))
                {
                    double ex = X(Mid(last));
                    string cr = Load.Role(last.Avg);
                    var ends = new List<(string Dot, FormattedText Lab, double Y)>
                    {
                        (cr, Text("CPU " + Math.Round(last.Avg).ToString(CultureInfo.InvariantCulture) + "% now", Tokens.FsXs, cr == "calm" ? "t1" : cr, true), Y(last.Avg)),
                    };
                    if (!double.IsNaN(last.Ram))
                        ends.Add(("cat.system", Text("RAM " + Math.Round(last.Ram).ToString(CultureInfo.InvariantCulture) + "% now", Tokens.FsXs, "t1", true), Y(last.Ram)));
                    foreach (var en in ends) dc.DrawEllipse(B(en.Dot), new Pen(B("s1"), 1), new Point(ex, en.Y), 3.5, 3.5);
                    // each label first inside [0, PlotB - its height] on its own (gate: CPU near 0 and RAM near 100 ran one off
                    // the chart), then, when the two would touch, pushed 2 px apart around the line between them (the higher
                    // value above) and the pair moved as one back inside
                    var tops = ends.Select(en => Math.Max(0, Math.Min(PlotB - en.Lab.Height, en.Y - en.Lab.Height / 2))).ToArray();
                    if (ends.Count == 2)
                    {
                        int hi = ends[0].Y <= ends[1].Y ? 0 : 1, lo = 1 - hi;
                        double hh = ends[hi].Lab.Height, lh = ends[lo].Lab.Height;
                        if (tops[hi] + hh + 2 > tops[lo])
                        {
                            double mid = (tops[hi] + hh + tops[lo]) / 2;
                            tops[hi] = mid - hh - 1; tops[lo] = mid + 1;
                            double shift = tops[hi] < 0 ? -tops[hi] : tops[lo] + lh > PlotB ? PlotB - (tops[lo] + lh) : 0;
                            tops[hi] += shift; tops[lo] += shift;
                        }
                    }
                    for (int i = 0; i < ends.Count; i++)
                    {
                        var at = new Point(ex + Tokens.LabelGap, tops[i]);
                        dc.DrawText(ends[i].Lab, at);
                        EndLabels.Add((ends[i].Lab.Text, new Rect(at, new Size(ends[i].Lab.WidthIncludingTrailingWhitespace, ends[i].Lab.Height))));
                    }
                }
            }
            // Paceline's changes (up ticks) and undos (down ticks) under the axis
            double my = PlotB + 3;
            var seen = new HashSet<(int, bool)>();
            foreach (var (list, up) in new[] { (Changes, true), (Undos, false) })
                foreach (var t in list)
                {
                    if (t < From || t > To) continue;
                    double x = X(t); if (!seen.Add(((int)(x / 3), up))) continue;
                    var tri = new StreamGeometry();
                    using (var g = tri.Open())
                    {
                        if (up) { g.BeginFigure(new Point(x, my), true, true); g.LineTo(new Point(x - 3.5, my + 6), true, false); g.LineTo(new Point(x + 3.5, my + 6), true, false); }
                        else { g.BeginFigure(new Point(x, my + 13), true, true); g.LineTo(new Point(x - 3.5, my + 7), true, false); g.LineTo(new Point(x + 3.5, my + 7), true, false); }
                    }
                    tri.Freeze();
                    dc.DrawGeometry(B(up ? "acc" : "t3"), null, tri);
                }
            // time labels
            int n = W >= 640 ? 5 : 3; double span = To - From;
            for (int i = 0; i < n; i++)
            {
                double t = From + span * i / (n - 1);
                var local = Format.Local(t);
                string s = i == n - 1 ? "now" : span > 2 * 86400 ? local.ToString("ddd d", CultureInfo.CurrentCulture) : span > 3 * 3600 ? local.ToString("HH:mm", CultureInfo.CurrentCulture) : local.ToString("HH:mm", CultureInfo.CurrentCulture);
                var tt = Text(s, Tokens.FsXs, "t3");
                double tx = Math.Max(x0 - 4, Math.Min(x1 - tt.Width, X(t) - tt.Width / 2));
                dc.DrawText(tt, new Point(tx, ChartHeight - tt.Height));
            }
            // hover: the step's average and its low-to-high range
            if (hover >= 0 && hover < Steps.Count)
            {
                var p = Steps[hover]; double x = X(Mid(p));
                var cp = new Pen(B("t3"), 1); cp.Freeze();
                dc.DrawLine(cp, new Point(x, PadT), new Point(x, PlotB));
                string when = Format.Local(p.T0).ToString(To - From > 2 * 86400 ? "ddd HH:mm" : "HH:mm", CultureInfo.CurrentCulture);
                string ram = double.IsNaN(p.Ram) ? "" : $", RAM {Math.Round(p.Ram)}% in use";
                string txt = (Live ? $"{when}: CPU {Math.Round(p.Avg)}%" : $"{when}: CPU average {Math.Round(p.Avg)}%, low {Math.Round(p.Min)} to high {Math.Round(p.Max)}%") + ram;
                var tt = Text(txt, Tokens.FsXs, "t1");
                double bw = tt.Width + 2 * Tokens.Sp2, bh = tt.Height + Tokens.Sp1 * 2;
                double bx = Math.Max(0, Math.Min(W - bw, x - bw / 2)), by = Math.Max(0, Y(p.Max) - bh - Tokens.Sp2);
                dc.DrawRoundedRectangle(B("s1"), new Pen(B("line"), 1), new Rect(bx, by, bw, bh), Tokens.RSm, Tokens.RSm);
                dc.DrawText(tt, new Point(bx + Tokens.Sp2, by + Tokens.Sp1));
            }
        }
    }

    // one bar per logical core, coloured by its load band
    internal sealed class CoreBars : Drawn
    {
        public double[] Pct = Array.Empty<double>();
        public double BarsH = 64;
        protected override Size MeasureOverride(Size a) => new Size(double.IsInfinity(a.Width) ? 240 : a.Width, BarsH);
        protected override void OnRender(DrawingContext dc)
        {
            int n = Pct.Length; if (n == 0) return;
            double W = ActualWidth, gap = n > 32 ? 1 : 3, bw = Math.Max(1, (W - gap * (n - 1)) / n);
            for (int i = 0; i < n; i++)
            {
                double x = i * (bw + gap), h = Math.Max(2, BarsH * Math.Clamp(Pct[i], 0, 100) / 100);
                dc.DrawRoundedRectangle(B("s2"), null, new Rect(x, 0, bw, BarsH), 2, 2);
                dc.DrawRoundedRectangle(B(Load.Role(Pct[i])), null, new Rect(x, BarsH - h, bw, h), 2, 2);
            }
        }
    }

    // a horizontal bar of parts (role, value) against Max; Max 0 = the parts' sum
    internal sealed class ShareBar : Drawn
    {
        public List<(string Role, double V)> Parts = new();
        public double Max, BarH = 12;
        // the empty part's colour; "line", not s2: an opened (or hovered) CPU row is filled with s2 and
        // an s2 track vanished into it (contrast 1.0; 1.09 to 1.13 on the card); "line" keeps 1.2 or more on s1 and s2
        public string Track = "line";
        internal Brush TrackBrush => B(Track);
        protected override Size MeasureOverride(Size a) => new Size(double.IsInfinity(a.Width) ? 200 : a.Width, BarH);
        protected override void OnRender(DrawingContext dc)
        {
            double W = ActualWidth, x = 0, max = Max > 0 ? Max : Parts.Sum(p => p.V);
            dc.DrawRoundedRectangle(TrackBrush, null, new Rect(0, 0, W, BarH), Tokens.RSm / 2, Tokens.RSm / 2);
            if (max <= 0) return;
            foreach (var p in Parts.Where(p => p.V > 0))
            {
                double w = Math.Min(W - x, Math.Max(2, W * p.V / max));
                if (w <= 0) break;
                dc.DrawRoundedRectangle(B(p.Role), null, new Rect(x, 0, w, BarH), Tokens.RSm / 2, Tokens.RSm / 2);
                x += w + 1;
            }
        }
    }
}

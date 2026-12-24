// The busy card on the Overview ("How busy your PC is"): the top processes, where they come from, their priority and cores, colour coded.
// One plain reading line first; the load over a chosen range (live 6 minutes
// from the engine, 1 h / 24 h / 7 d from the samples on disk: LoadHistory.cs) with game time, Paceline's changes and
// undos; a day table for 7 d; then what uses the CPU right now (ProcSampler.cs): kinds of process, programs grouped
// by exe with their count, path, priority, cores and memory, the short-lived rest so the rows add up to the total,
// and one bar per core. Clicking a program shows what Paceline did to it, if anything.
using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Text.Json.Nodes;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Documents;
using System.Windows.Media;
using System.Windows.Shapes;

namespace PacelineApp
{
    public sealed partial class MainWindow
    {
        static readonly (string Word, string Name, double Secs, int Step, string Sub)[] Ranges =
        {
            ("Live 6m", "the last 6 minutes, live", 360, 2, "Last 6 minutes, live from Paceline: one point per sample."),
            ("1h", "the last hour", 3600, 20, "Last hour: one point per 20 s; the shade is the low to high range in each step."),
            ("24h", "the last 24 hours", 86400, 300, "Last 24 h: one point per 5 min; the shade is the low to high range in each step."),
            ("7d", "the last 7 days", 7 * 86400, 1800, "Last 7 days: one point per 30 min; the shade is the low to high range in each step."),
        };
        internal int busyRange = 1;
        internal static ProcResult renderProcs;
        static ControlTemplate segT, rowT;
        readonly RangeChart busyChart = new();
        readonly TextBlock busyRead = Txt("", Tokens.FsMd, "t1"), ramRead = Txt("", Tokens.FsSm, "t1"), busySub = Txt("", Tokens.FsSm, "t2"), rangeRead = Txt("", Tokens.FsSm, "t1");
        readonly TextBlock procHead = Txt("What uses the CPU now", Tokens.FsMd, "t1", true), procSub = Txt("", Tokens.FsSm, "t2");
        readonly TextBlock coreHead = Txt("Cores", Tokens.FsMd, "t1", true), coreWord = Txt("", Tokens.FsSm, "t1");
        readonly WrapPanel busyLegend = new(), catLegend = new(), coreLegend = new();
        readonly StackPanel rangeBtns = new() { Orientation = Orientation.Horizontal }, procList = new(), daysTable = new();
        readonly CoreBars coreBars = new();
        // what uses the memory now, under the cores
        readonly TextBlock ramHead = Txt("What uses the memory now", Tokens.FsMd, "t1", true);
        readonly ShareBar ramBar = new() { BarH = 14 };
        readonly WrapPanel ramLegend = new();
        readonly StackPanel ramList = new();
        // the Memory plugin under it: the memory released so far
        readonly TextBlock ramPlug = Txt("", Tokens.FsSm, "t2");
        readonly ShareBar catBar = new() { BarH = 14 };
        readonly List<ToggleButton> rangeTbs = new();
        readonly HashSet<string> openProcs = new(StringComparer.OrdinalIgnoreCase);
        ProcResult procNow; DateTime procAt = DateTime.MinValue; bool procBusy;
        List<LoadStep> busySteps = new(); List<LoadDay> busyDays = new(); double busyFirst = double.NaN; bool busyBefore;
        string procKey = "", busyKey = ""; DateTime busyAt = DateTime.MinValue; bool busyLoading;

        internal void SetRange(int i) { busyRange = i; for (int k = 0; k < rangeTbs.Count; k++) rangeTbs[k].IsChecked = k == i; busyKey = ""; }
        FrameworkElement BuildBusyCard()
        {
            segT ??= SegTemplate();
            for (int i = 0; i < Ranges.Length; i++)
            {
                int k = i;
                var tb = new ToggleButton { Content = Ranges[i].Word, Template = segT, FocusVisualStyle = null, Cursor = System.Windows.Input.Cursors.Hand, FontSize = Tokens.FsSm, IsChecked = i == busyRange };
                AutomationProperties.SetName(tb, "Show " + Ranges[i].Name);
                tb.Click += async (s, e) => { SetRange(k); await OverviewTick(); };
                rangeTbs.Add(tb); rangeBtns.Children.Add(tb);
            }
            AutomationProperties.SetLiveSetting(busyRead, AutomationLiveSetting.Polite);
            busyRead.Margin = new Thickness(0, -Tokens.Sp1, 0, Tokens.Sp3);
            ramRead.Margin = new Thickness(0, Tokens.Sp1, 0, Tokens.Sp3);
            AutomationProperties.SetLiveSetting(ramRead, AutomationLiveSetting.Polite);
            var pick = new StackPanel { Margin = new Thickness(0, 0, 0, Tokens.Sp2) };
            rangeBtns.Margin = new Thickness(0, 0, 0, Tokens.Sp2);
            pick.Children.Add(rangeBtns); pick.Children.Add(busySub);
            busyLegend.Margin = new Thickness(0, Tokens.Sp2, 0, Tokens.Sp2);
            foreach (var (role, word, shape) in new[] { ("calm", "Calm (under 50%)", "box"), ("warn", "Busy (50 to 85%)", "box"), ("bad", "Maxed out (over 85%)", "box"), ("pc", "Low to high range", "box"), ("cat.system", "RAM in use", "dash"), ("cat.games", "Game running", "box"), ("acc", "Paceline change", "up"), ("t3", "Paceline undo", "down") })
                busyLegend.Children.Add(Swatch(role, word, shape));
            rangeRead.Margin = new Thickness(0, 0, 0, Tokens.Sp3);
            daysTable.Margin = new Thickness(0, 0, 0, Tokens.Sp3);
            AutomationProperties.SetName(busyChart, "Whole PC CPU load");

            procSub.Margin = new Thickness(0, Tokens.Sp1, 0, Tokens.Sp3);
            catBar.Margin = new Thickness(0, 0, 0, Tokens.Sp2);
            catLegend.Margin = new Thickness(0, 0, 0, Tokens.Sp3);
            AutomationProperties.SetName(catBar, "CPU in use by kind of process, out of all cores");
            var left = new StackPanel(); left.Children.Add(procHead); left.Children.Add(procSub); left.Children.Add(catBar); left.Children.Add(catLegend); left.Children.Add(procList);
            coreWord.Margin = new Thickness(0, Tokens.Sp1, 0, Tokens.Sp3);
            coreLegend.Margin = new Thickness(0, Tokens.Sp2, 0, 0);
            foreach (var (role, word) in new[] { ("calm", "Calm"), ("warn", "Busy"), ("bad", "Maxed out") }) coreLegend.Children.Add(Swatch(role, word, "box"));
            AutomationProperties.SetName(coreBars, "Load of each core");
            // the RAM reading moved here from the top of the card (one RAM block on the page): the reading, the kinds bar
            // and the top programs by memory, as many as fit beside the program list (FitTwoCol)
            ramHead.Margin = new Thickness(0, Tokens.Sp4 + Tokens.Sp2, 0, 0);
            ramBar.Margin = new Thickness(0, 0, 0, Tokens.Sp2);
            ramLegend.Margin = new Thickness(0, 0, 0, Tokens.Sp2);
            ramPlug.Margin = new Thickness(0, 0, 0, Tokens.Sp3);
            AutomationProperties.SetName(ramBar, "Memory in use by kind of process, out of all memory");
            var right = new StackPanel(); right.Children.Add(coreHead); right.Children.Add(coreWord); right.Children.Add(coreBars); right.Children.Add(coreLegend);
            right.Children.Add(ramHead); right.Children.Add(ramRead); right.Children.Add(ramBar); right.Children.Add(ramLegend); right.Children.Add(ramPlug); right.Children.Add(ramList);
            left.Tag = "dump:cpu-list"; right.Tag = "dump:cores-column";
            var now = new FitTwoCol { Ratio = 0.64, StackUnder = ProcStackUnder, Fit = ramList }; now.Children.Add(left); now.Children.Add(right);
            var sep = new Border { Height = 1, Margin = new Thickness(0, Tokens.Sp2, 0, Tokens.Sp4) }; sep.SetResourceReference(Border.BackgroundProperty, "c.line");
            return Card("How busy your PC is", busyRead, pick, busyChart, busyLegend, rangeRead, daysTable, sep, now);
        }

        // a legend entry: a swatch (box, or the up / down tick of the chart) and its word
        static FrameworkElement Swatch(string role, string word, string shape)
        {
            var sp = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(0, 0, Tokens.Sp4, Tokens.Sp1) };
            Shape sw = shape == "box" ? new Rectangle { Width = 12, Height = 12, RadiusX = 2, RadiusY = 2 } : shape == "dot" ? new Ellipse { Width = 10, Height = 10 }
                : shape == "dash" ? new Rectangle { Width = 14, Height = 3 }
                : new Polygon { Points = shape == "up" ? new PointCollection { new Point(5, 0), new Point(0, 9), new Point(10, 9) } : new PointCollection { new Point(0, 0), new Point(10, 0), new Point(5, 9) }, Width = 10, Height = 10 };
            sw.Margin = new Thickness(0, 0, Tokens.Sp2, 0); sw.VerticalAlignment = VerticalAlignment.Center;
            sw.SetResourceReference(Shape.FillProperty, "c." + role);
            sp.Children.Add(sw); var t = Txt(word, Tokens.FsSm, "t2"); t.TextWrapping = TextWrapping.NoWrap; sp.Children.Add(t);
            return sp;
        }

        // one legend for the whole page: every colour with its word
        static FrameworkElement BuildLegendCard()
        {
            var g = new TileGrid { MinTile = 280, Gap = Tokens.Sp4 };
            var groups = new (string Head, (string Role, string Word, string Shape)[] Items)[]
            {
                ("Parts and plugins", new[] { ("acc", "Acting: changes how apps run", "dot"), ("pc", "Watching only: logs, changes nothing", "dot"), ("warn", "Not running or not responding", "dot"), ("ctrl", "Off", "dot") }),
                ("Lists", new[] { ("warn", "Needs your action (!)", "dot"), ("pc", "Needs your attention (i)", "dot"), ("acc", "Fine (check mark)", "dot") }),
                ("How busy", new[] { ("calm", "Calm: under 50%", "box"), ("warn", "Busy: 50 to 85%", "box"), ("bad", "Maxed out: over 85%", "box") }),
                ("Kinds of process", Load.Cats.Select(c => (c.Role, c.Word, "box")).ToArray()),
                ("On the timelines", new[] { ("cat.games", "Game running", "box"), ("acc", "Paceline change (done)", "up"), ("t3", "Paceline undo", "down"), ("pc", "Only logged (watch mode, not done)", "box") }),
            };
            for (int i = 0; i < groups.Length; i++)
            {
                var sp = new StackPanel();
                var h = Txt(groups[i].Head, Tokens.FsSm, "t2", true); h.Margin = new Thickness(0, 0, 0, Tokens.Sp2);
                sp.Children.Add(h);
                foreach (var (role, word, shape) in groups[i].Items) sp.Children.Add(Swatch(role, word, shape));
                g.Children.Add(sp);
            }
            return Card("What the colours mean", g);
        }

        // ---------- data: the range from disk (off the UI thread) and a new look at the processes ----------
        async Task BusyLoad(string dir, double now)
        {
            var r = Ranges[busyRange];
            string key = busyRange + "|" + dir;
            double every = busyRange <= 1 ? 5 : 30;
            if (busyRange > 0 && (key != busyKey || (DateTime.UtcNow - busyAt).TotalSeconds >= every) && !busyLoading)
            {
                busyLoading = true;
                int rg = busyRange; double from = now - r.Secs; var live = ovStatus?["status"]?["steps"]?.DeepClone() as JsonArray;
                (List<LoadStep> S, List<LoadDay> D, double F, bool B) Load()
                {
                    var s = LoadHistory.Range(dir, from, now, r.Step, live);
                    var d = rg == 3 ? LoadHistory.Days(dir, now, 7) : new List<LoadDay>();
                    bool before = s.Count > 0 && s[0].T0 > from + r.Step * 1.5 && LoadHistory.AnyBefore(dir, from);
                    return (s, d, s.Count > 0 ? s[0].T0 : double.NaN, before);
                }
                try
                {
                    var res = headless ? Load() : await Task.Run(Load);
                    if (rg == busyRange) { busySteps = res.S; busyDays = res.D; busyFirst = res.F; busyBefore = res.B; busyKey = key; busyAt = DateTime.UtcNow; }
                }
                catch { }
                finally { busyLoading = false; }
            }
            if (headless) { procNow = renderProcs; return; }
            if (!procBusy && IsVisible && pageIdx == 0 && (DateTime.UtcNow - procAt).TotalSeconds >= 8)
            {
                procBusy = true;
                var games = GameNames();
                try { procNow = await Task.Run(() => ProcSampler.Sample(1, games)); }
                catch { }
                finally { procBusy = false; procAt = DateTime.UtcNow; }
            }
        }
        HashSet<string> GameNames()
        {
            var g = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (var ss in ovData?.Sessions ?? new List<JsonObject>())
                foreach (var x in (ss["ours"] as JsonArray ?? new JsonArray()).Select(Str).Where(x => x != null)) g.Add(x);
            if (Str(ovStatus?["status"]?["game"]) is string now) g.Add(now);
            return g;
        }

        // ---------- drawing ----------
        static string Mins(double m) => m < 0.5 ? "0 min" : m < 60 ? $"{Math.Round(m)} min" : $"{Math.Floor(m / 60)} h {Math.Round(m % 60):00} min";
        static readonly Dictionary<string, string> Friendly = new(StringComparer.OrdinalIgnoreCase)
        {
            ["MsMpEng.exe"] = "Windows Defender (MsMpEng.exe)", ["dwm.exe"] = "the Windows desktop (dwm.exe)", ["System"] = "Windows itself (System)",
            ["svchost.exe"] = "Windows services (svchost.exe)", ["explorer.exe"] = "File Explorer", ["remoting_desktop.exe"] = "Chrome Remote Desktop",
            ["msedge.exe"] = "Edge", ["chrome.exe"] = "Chrome", ["Taskmgr.exe"] = "Task Manager", ["SearchIndexer.exe"] = "Windows Search",
            ["TiWorker.exe"] = "Windows Update", ["MsSense.exe"] = "Defender for Endpoint", ["Memory Compression"] = "Windows memory compression",
        };
        static string Nice(ProcGroup g) => (Friendly.TryGetValue(g.Name, out var f) ? f : g.Name) + (g.Count > 1 ? $" ({g.Count} copies)" : "");
        static string PrioWords(string p) => p != null && p.StartsWith("Mixed: ", StringComparison.Ordinal) ? $"Mixed priority ({p.Substring(7)})" : $"{p} priority";
        static string PrioHint(string p) => p == "Low" ? "runs only when nothing else wants the CPU" : p == "Below normal" ? "gives way to normal apps"
            : p == "Normal" ? "the usual priority" : p == "Above normal" || p == "High" ? "goes before normal apps" : p == "Realtime" ? "goes before almost everything" : "its copies run at different priorities";

        void DrawBusy(double now, bool on, bool up)
        {
            var r = Ranges[busyRange];
            double from = now - r.Secs;
            var d = ovData ?? new OverviewData();
            var steps = busyRange == 0 ? LiveSteps() : busySteps;
            var games = d.Sessions.Select(ss => (A: Num(ss["start"]) ?? 0, B: Num(ss["end"]) ?? 0)).Where(x => x.B > x.A).ToList();
            // live: the engine marks each of its last samples with whether a game runs
            if (busyRange == 0) games.AddRange(LiveGames());
            var inRange = d.Rows.Where(x => x.Ts >= from && x.Ts <= now).ToList();
            busyChart.From = from; busyChart.To = now; busyChart.StepSecs = r.Step; busyChart.Live = busyRange == 0;
            busyChart.Steps = steps; busyChart.FirstData = busyRange == 0 ? (steps.Count > 0 ? steps[0].T0 : double.NaN) : busyFirst;
            busyChart.DataBefore = busyRange != 0 && busyBefore;
            busyChart.Games = games; busyChart.Changes = inRange.Where(x => x.Kind == "live").Select(x => x.Ts).ToList(); busyChart.Undos = inRange.Where(x => x.Kind == "undo").Select(x => x.Ts).ToList();
            busyChart.Empty = busyRange == 0 ? (up ? "Collecting: the chart fills in as Paceline takes samples, one every 1 to 2 seconds." : "No live samples: Paceline's engine is not running. Pick 1h, 24h or 7d to see what it stored.")
                : "No samples stored for this range yet. Paceline stores one about every 2 seconds while it runs.";
            var st = up ? ovStatus?["status"] as JsonObject : null;
            busyChart.NowCpu = Num(st?["cpu_total"]) ?? double.NaN; busyChart.NowRam = Num(st?["ram"]?["pct"]) ?? double.NaN; busyChart.NowGpu = Num(st?["gpu"]) ?? double.NaN;
            busyChart.ChartHeight = Narrow ? 190 : 230;
            busyChart.InvalidateMeasure(); busyChart.InvalidateVisual();
            busySub.Text = r.Sub;
            ramRead.Text = RamWords(ovStatus?["status"]?["ram"] as JsonObject, up);
            ramRead.Visibility = ramRead.Text.Length > 0 ? Visibility.Visible : Visibility.Collapsed;

            // the range in words
            int n = steps.Sum(s => s.N);
            var gIn = games.Where(g => g.B > from && g.A < now).ToList();
            double gMin = gIn.Sum(g => Math.Min(now, g.B) - Math.Max(from, g.A)) / 60;
            int ch = busyChart.Changes.Count, un = busyChart.Undos.Count;
            string paceline = $"Paceline: {Format.Count(ch, "change")}, {Format.Count(un, "undo")}.";
            string gw = gIn.Count == 0 ? "No game sessions." : $"{Format.Count(gIn.Count, "game session")} ({Mins(gMin)}).";
            if (n == 0) rangeRead.Text = $"No load samples in {r.Name}. {gw} {paceline}";
            else
            {
                double avg = steps.Sum(s => s.Avg * s.N) / n, sat = steps.Sum(s => s.SatFrac * s.N) / n * 100;
                Act(rangeRead, $"Average {Math.Round(avg)}% ({Load.Word(avg)}),", $"maxed out (over 85%) {Math.Round(sat)}% of the time. {gw} {paceline}{busyChart.GapWords()}");
            }
            AutomationProperties.SetName(busyChart, $"Whole PC CPU load and RAM in use over {r.Name}. {rangeRead.Text}");
            // the lists below change only with a new look at the processes (every 5 s), the owner's rules or the layout:
            // rebuilding them at every tick was most of this window's CPU time
            string pk = $"{procAt.Ticks}|{up}|{on}|{Narrow}|{busyRange}|{busyAt.Ticks}|{d.Open.Count}|{rulesStamp}|{procNow == null}";
            if (pk == procKey && !headless) return;
            procKey = pk;
            DrawDays(now, d);

            // what uses the CPU now
            var pr = procNow;
            procList.Children.Clear(); catLegend.Children.Clear();
            if (pr == null || pr.Cores == 0)
            {
                busyRead.Text = !up && busyRange == 0 ? "No live reading yet." : "Looking at what runs on your PC...";
                procSub.Text = "Paceline looks at every process every few seconds while this page is open.";
                catBar.Parts = new(); coreBars.Pct = Array.Empty<double>(); coreWord.Text = "";
            }
            else
            {
                int cores = pr.Cores;
                var cat = Load.Cats.Select(c => (c.Key, c.Role, c.Word, V: c.Key == "other" ? pr.OtherCores : pr.Groups.Where(g => g.Cat == c.Key).Sum(g => g.Cores))).ToList();
                catBar.Parts = cat.Select(c => (c.Role, c.V)).ToList(); catBar.Max = cores;
                foreach (var c in cat.Where(c => c.V >= 0.05)) catLegend.Children.Add(Swatch(c.Role, $"{c.Word}: {Load.Cores(c.V)} cores", "box"));
                catLegend.Children.Add(Swatch("line", $"Free: {Load.Cores(Math.Max(0, cores - pr.TotalCores))} cores", "box"));
                procSub.Text = $"Over the last {Math.Round(pr.Secs)} s: {Load.Cores(pr.TotalCores)} of {cores} cores in use ({Math.Round(pr.TotalPct)}%). Programs are grouped by name with how many copies run. Click one to see what Paceline did to it.";
                busyRead.Inlines.Clear();
                busyRead.Inlines.Add(new Run(Reading(pr, d)) { FontWeight = FontWeights.SemiBold });
                var show = pr.Groups.Where(g => g.Cores >= 0.01).Take(12).ToList();
                procList.Children.Add(ProcHeader());
                var rest = pr.Groups.Skip(show.Count).ToList();
                double restCores = rest.Sum(g => g.Cores);
                double max = Math.Max(0.01, show.Select(g => g.Cores).Concat(new[] { pr.OtherCores, restCores }).Max());
                foreach (var g in show) procList.Children.Add(ProcRow(g, cores, max, d, now));
                if (restCores >= 0.005 || rest.Count > 0)
                {
                    // "each under under 0.1 cores": Load.Cores already says "under 0.1"
                    string lim = Load.Cores(show.Count > 0 ? show[^1].Cores : 0);
                    string each = show.Count == 0 ? "" : lim.StartsWith("under ", StringComparison.Ordinal) ? $", each {lim} cores" : $", each under {lim} cores";
                    procList.Children.Add(PlainRow("pc", $"{Format.Count(rest.Count, "more program")}", $"{rest.Sum(g => g.Count)} processes{each}", restCores, cores, max));
                }
                procList.Children.Add(PlainRow("ctrl", "Short-lived and ended", "processes that started and ended between two looks, such as compilers and quick tools, plus time Windows spends on hardware", pr.OtherCores, cores, max));
                // cores
                coreBars.Pct = pr.CorePct;
                int busyC = pr.CorePct.Count(c => c >= Load.Busy), maxed = pr.CorePct.Count(c => c > Load.Maxed);
                coreWord.Text = $"{busyC} of {pr.CorePct.Length} cores busy (over 50%), {maxed} maxed out (over 85%).";
                AutomationProperties.SetName(coreBars, coreWord.Text);
            }
            DrawRam(pr, ovStatus?["status"]?["ram"] as JsonObject);
            catBar.InvalidateVisual(); coreBars.InvalidateMeasure(); coreBars.InvalidateVisual();
        }

        List<LoadStep> LiveSteps()
        {
            var h = ovStatus?["history"] as JsonArray ?? new JsonArray();
            return h.Select(x => (t: Num(x?["ts"]), v: Num(x?["cpu"]), m: Num(x?["mem"]), a: Num(x?["awake"]), g: Num(x?["gpu"]))).Where(p => p.t != null && p.v != null)
                .Select(p => new LoadStep { T0 = p.t.Value, Avg = p.v.Value, Min = p.v.Value, Max = p.v.Value, N = 1, SatFrac = p.v.Value > Load.Maxed ? 1 : 0, Ram = p.m ?? double.NaN, Gpu = p.g ?? double.NaN, Awake = p.a ?? double.NaN }).ToList();
        }
        // runs of the live samples marked "game": true (gaps over 15 s break a run)
        List<(double A, double B)> LiveGames()
        {
            var res = new List<(double A, double B)>();
            var h = (ovStatus?["history"] as JsonArray ?? new JsonArray()).Select(x => (t: Num(x?["ts"]), g: x?["game"] is JsonValue v && v.TryGetValue<bool>(out var b) && b)).Where(p => p.t != null).ToList();
            double a = double.NaN, last = double.NaN;
            foreach (var (t, g) in h)
            {
                if (g && !double.IsNaN(a) && t.Value - last <= 15) { last = t.Value; continue; }
                if (!double.IsNaN(a)) res.Add((a, last));
                a = g ? t.Value : double.NaN; last = t.Value;
            }
            if (!double.IsNaN(a)) res.Add((a, last));
            return res.Where(x => x.B > x.A).ToList();
        }
        // the engine's RAM reading (the Memory plugin's counters)
        internal static string RamWords(JsonObject ram, bool up)
        {
            double? used = Num(ram?["used_mb"]), tot = Num(ram?["total_mb"]), sb = Num(ram?["standby_mb"]), fr = Num(ram?["free_mb"]);
            if (used == null || tot == null || tot <= 0) return up ? "RAM: no reading yet." : "";
            static string Gb(double mb) => (mb / 1024).ToString(mb >= 10240 ? "0" : "0.0", CultureInfo.InvariantCulture) + " GB";
            string s = $"RAM: {Gb(used.Value)} of {Gb(tot.Value)} in use ({Math.Round(used.Value / tot.Value * 100)}%)";
            var more = new List<string>();
            if (sb != null) more.Add($"standby {Gb(sb.Value)}");
            if (fr != null) more.Add($"free {Gb(fr.Value)}");
            return s + (more.Count > 0 ? ", " + string.Join(", ", more) : "") + ".";
        }

        // what uses the memory now (under Cores): the kinds bar in the CPU bar's kinds and
        // colours (each kind = its programs' own memory, the private working set the Memory column shows), the rest of
        // what Windows counts in use as its own part (kernel, drivers, shared and cached file pages: no program's own
        // memory), so the kinds never claim to add up to more than they do, and free plus standby as the track; then the
        // programs by memory, as many as fit beside the program list (FitTwoCol)
        void DrawRam(ProcResult pr, JsonObject ram)
        {
            ramLegend.Children.Clear(); ramList.Children.Clear();
            ramPlug.Text = MemoryLine();
            double? used = Num(ram?["used_mb"]), tot = Num(ram?["total_mb"]);
            bool has = used != null && tot != null && tot > 0, procs = pr != null && pr.Groups.Count > 0;
            ramBar.Visibility = has ? Visibility.Visible : Visibility.Collapsed;
            ramLegend.Visibility = has ? Visibility.Visible : Visibility.Collapsed;
            if (has)
            {
                var parts = new List<(string Role, double V)>();
                double counted = 0;
                if (procs)
                    foreach (var c in Load.Cats.Where(c => c.Key != "other"))
                    {
                        double v = pr.Groups.Where(g => g.Cat == c.Key).Sum(g => g.RamMb);
                        counted += v; parts.Add((c.Role, v));
                        if (v >= 1) ramLegend.Children.Add(Swatch(c.Role, $"{c.Word}: {Mb(v)}", "box"));
                    }
                double rest = Math.Max(0, used.Value - counted);
                parts.Add(("t3", rest));
                var rs = Swatch("t3", procs ? $"Other in use: {Mb(rest)}" : $"In use: {Mb(rest)}", "box");
                if (procs) rs.ToolTip = "In use, but no program's own memory: Windows' kernel and drivers, memory programs share, cached file pages.";
                ramLegend.Children.Add(rs);
                ramLegend.Children.Add(Swatch("line", $"Free and standby: {Mb(Math.Max(0, tot.Value - used.Value))}", "box"));
                ramBar.Parts = parts; ramBar.Max = tot.Value;
            }
            ramBar.InvalidateVisual();
            if (!procs) return;
            var top = pr.Groups.Where(g => g.RamMb >= 1).OrderByDescending(g => g.RamMb).Take(30).ToList();
            double max = top.Count > 0 ? top[0].RamMb : 1;
            foreach (var g in top) ramList.Children.Add(RamRow(g, max));
        }
        static FrameworkElement RamRow(ProcGroup g, double max)
        {
            var grid = new Grid { MinHeight = 24 };
            foreach (var w in new[] { 18.0, -1, 56, 64 }) grid.ColumnDefinitions.Add(new ColumnDefinition { Width = w < 0 ? new GridLength(1, GridUnitType.Star) : new GridLength(w) });
            string role = Load.CatRole(g.Cat);
            var dot = new Ellipse { Width = 10, Height = 10, HorizontalAlignment = HorizontalAlignment.Left };
            dot.SetResourceReference(Shape.FillProperty, "c." + role); Put(grid, 0, dot);
            var name = Txt("", Tokens.FsSm, "t1"); name.Inlines.Add(new Run(g.Name) { FontWeight = FontWeights.SemiBold });
            if (g.Count > 1) name.Inlines.Add(new Run($" x{g.Count}"));
            Put(grid, 1, name);
            Put(grid, 2, new ShareBar { Parts = new() { (role, g.RamMb) }, Max = max, BarH = 6 });
            Put(grid, 3, Cell(Mb(g.RamMb), "t2"), true);
            AutomationProperties.SetName(grid, $"{g.Name}, {Load.CatWord(g.Cat)}, {g.Count} running, {Mb(g.RamMb)} of its own memory");
            return grid;
        }
        // what to make of it, in one line
        string Reading(ProcResult pr, OverviewData d)
        {
            double pct = pr.TotalPct;
            string state = pct > Load.Maxed ? "PC maxed out" : pct >= Load.Busy ? "PC busy" : pct >= 15 ? "PC lightly used" : "PC mostly idle";
            string s = $"{state} ({Math.Round(pct)}%, {Load.Cores(pr.TotalCores)} of {pr.Cores} cores). ";
            var top = pr.Groups.FirstOrDefault();
            if (top == null || pr.TotalCores < 0.05) return s + "Nothing stands out.";
            if (pr.OtherCores >= top.Cores && pr.OtherCores >= 0.5)
                s += $"{(pr.OtherCores >= pr.TotalCores / 2 ? "Most of it is" : "The largest share is")} short-lived processes that start and end within seconds, such as builds and compilers ({Load.Cores(pr.OtherCores)} cores); of the rest, {Nice(top)} uses the most ({Load.Cores(top.Cores)} cores).";
            else
            {
                s += $"{Nice(top)} uses the most ({Load.Cores(top.Cores)} of {pr.Cores} cores)";
                var second = pr.Groups.Skip(1).FirstOrDefault();
                s += second != null && second.Cores >= 0.1 ? $", then {Nice(second)} ({Load.Cores(second.Cores)})." : ".";
            }
            var open = d.Open.Where(x => string.Equals(x.Exe, top.Name, StringComparison.OrdinalIgnoreCase)).ToList();
            if (open.Count > 0) s += $" Paceline has {top.Name} at {Format.What(open[^1].Action).ToLowerInvariant()} now.";
            return s;
        }

        // the CPU list as a compact table: one 28 px line per program with its
        // kind colour, name and copies, share bar, cores, memory and priority (narrow: name and cores, the rest under it);
        // the path and what the priority means in the tooltip. Clicking a program opens what Paceline did to it.
        // the Cores column fits its longest text, "under 0.1 of <cores>"
        static readonly double[] ProcCols = { 18, -1, 84, -2, 64, 96 };
        // side by side the list gets 64% of the width and its fixed columns take about 380 px of that: under this the names
        // had about 60 px, so the columns stack
        const double ProcStackUnder = 860;
        static double coresColW;
        static double CoresColW()
        {
            if (coresColW > 0) return coresColW;
            var ft = new FormattedText("under 0.1 of 256", CultureInfo.InvariantCulture, FlowDirection.LeftToRight, new Typeface(new FontFamily(Tokens.Font), FontStyles.Normal, FontWeights.SemiBold, FontStretches.Normal), Tokens.FsSm, Brushes.Black, 1.0);
            return coresColW = Math.Ceiling(ft.WidthIncludingTrailingWhitespace) + Tokens.Sp2 + 2;
        }
        static Grid ProcGrid(bool narrow)
        {
            var g = new Grid();
            for (int i = 0; i < ProcCols.Length; i++)
                g.ColumnDefinitions.Add(new ColumnDefinition { Width = ProcCols[i] == -1 ? new GridLength(1, GridUnitType.Star) : narrow && (i == 2 || i == 4 || i == 5) ? new GridLength(0) : new GridLength(ProcCols[i] == -2 ? CoresColW() : ProcCols[i]) });
            return g;
        }
        static void Put(Grid g, int col, FrameworkElement e, bool right = false)
        {
            Grid.SetColumn(e, col); e.VerticalAlignment = VerticalAlignment.Center;
            if (right && e is TextBlock t) t.TextAlignment = TextAlignment.Right;
            if (col >= 2) e.Margin = new Thickness(Tokens.Sp2, 0, 0, 0);
            g.Children.Add(e);
        }
        static TextBlock Cell(string s, string role = "t1", bool strong = false)
        {
            var t = Txt(s, Tokens.FsSm, role, strong); t.TextWrapping = TextWrapping.NoWrap; t.TextTrimming = TextTrimming.CharacterEllipsis;
            Typography.SetNumeralAlignment(t, FontNumeralAlignment.Tabular);
            return t;
        }
        FrameworkElement ProcHeader()
        {
            bool narrow = Narrow;
            var g = ProcGrid(narrow); g.Margin = new Thickness(0, 0, 0, Tokens.Sp1);
            Put(g, 1, Cell("Program", "t3")); if (!narrow) Put(g, 2, Cell("Share", "t3"));
            Put(g, 3, Cell("Cores", "t3"), true);
            if (!narrow) { Put(g, 4, Cell("Memory", "t3"), true); Put(g, 5, Cell("Priority", "t3")); }
            foreach (var t in g.Children.OfType<TextBlock>()) t.FontSize = Tokens.FsXs;
            var sep = new Border { Height = 1, Margin = new Thickness(0, Tokens.Sp1, 0, 0) }; sep.SetResourceReference(Border.BackgroundProperty, "c.line");
            var sp = new StackPanel(); sp.Children.Add(g); sp.Children.Add(sep);
            return sp;
        }
        static string ShortPrio(string p) => p != null && p.StartsWith("Mixed: ", StringComparison.Ordinal) ? "Mixed" : p ?? "-";
        Grid ProcLine(string role, Inline[] name, double v, int cores, double max, string mem, string prio, bool narrow)
        {
            var g = ProcGrid(narrow); g.MinHeight = 28;
            var dot = new Ellipse { Width = 10, Height = 10, HorizontalAlignment = HorizontalAlignment.Left };
            dot.SetResourceReference(Shape.FillProperty, "c." + role); Put(g, 0, dot);
            var n = Cell(""); n.Inlines.Clear(); n.Inlines.AddRange(name); Put(g, 1, n);
            if (!narrow) Put(g, 2, new ShareBar { Parts = new() { (role, v) }, Max = max, BarH = 6 });
            Put(g, 3, Cell($"{Load.Cores(v)} of {cores}", "t1", true), true);
            if (!narrow) { Put(g, 4, Cell(mem, "t2"), true); Put(g, 5, Cell(prio, "t2")); }
            return g;
        }

        // a program row; click: its timeline of what Paceline did to it
        FrameworkElement ProcRow(ProcGroup g, int cores, double max, OverviewData d, double now)
        {
            bool narrow = Narrow;
            string role = Load.CatRole(g.Cat), mem = $"{Math.Round(g.RamMb).ToString(CultureInfo.InvariantCulture)} MB";
            var name = new List<Inline> { new Run(g.Name) { FontWeight = FontWeights.SemiBold } };
            if (g.Count > 1) name.Add(new Run($" x{g.Count}"));
            var kind = new Run("  " + Load.CatWord(g.Cat)) { FontSize = Tokens.FsXs }; kind.SetResourceReference(TextElement.ForegroundProperty, "c.t3"); name.Add(kind);
            var rows = d.Rows.Where(x => string.Equals(x.Exe, g.Name, StringComparison.OrdinalIgnoreCase)).ToList();
            var open = d.Open.Where(x => string.Equals(x.Exe, g.Name, StringComparison.OrdinalIgnoreCase)).ToList();
            if (open.Count > 0) { var now2 = new Run("  changed now") { FontSize = Tokens.FsXs, FontWeight = FontWeights.SemiBold }; now2.SetResourceReference(TextElement.ForegroundProperty, "c.acc"); name.Add(now2); }
            var sp = new StackPanel();
            sp.Children.Add(ProcLine(role, name.ToArray(), g.Cores, cores, max, mem, ShortPrio(g.Priority), narrow));
            if (narrow)
            {
                var meta = Txt($"{PrioWords(g.Priority)}  |  {mem}", Tokens.FsXs, "t2"); meta.Margin = new Thickness(18, -4, 0, Tokens.Sp1);
                sp.Children.Add(meta);
            }
            string where = string.IsNullOrEmpty(g.Path) ? ProcSampler.NoPathWhy(g) : g.Path;
            var det = Timeline(g, rows, open, where, now);
            det.Children.Insert(2, RuleActions(g.Name));
            det.Visibility = openProcs.Contains(g.Name) ? Visibility.Visible : Visibility.Collapsed;
            sp.Children.Add(det);
            rowT ??= Tpl($@"<ControlTemplate {Ns} TargetType=""ToggleButton""><Border x:Name=""b"" Background=""Transparent"" CornerRadius=""4"" Padding=""8,0""><ContentPresenter HorizontalAlignment=""Stretch""/></Border><ControlTemplate.Triggers><Trigger Property=""IsMouseOver"" Value=""True""><Setter TargetName=""b"" Property=""Background"" Value=""{{DynamicResource c.s2}}""/></Trigger><Trigger Property=""IsChecked"" Value=""True""><Setter TargetName=""b"" Property=""Background"" Value=""{{DynamicResource c.s2}}""/></Trigger><Trigger Property=""IsKeyboardFocused"" Value=""True""><Setter TargetName=""b"" Property=""BorderBrush"" Value=""{{DynamicResource c.acc}}""/><Setter TargetName=""b"" Property=""BorderThickness"" Value=""2""/></Trigger></ControlTemplate.Triggers></ControlTemplate>");
            var tb = new ToggleButton { Template = rowT, Content = sp, HorizontalContentAlignment = HorizontalAlignment.Stretch, Cursor = System.Windows.Input.Cursors.Hand, IsChecked = openProcs.Contains(g.Name), Margin = new Thickness(-8, 0, -8, 0), HorizontalAlignment = HorizontalAlignment.Stretch };
            tb.ToolTip = $"{where}\n{PrioWords(g.Priority)}: {PrioHint(g.Priority)}.";
            tb.Click += (s, e) =>
            {
                if (e.OriginalSource is DependencyObject o && IsInside(o, det)) { tb.IsChecked = true; return; } // clicks inside the timeline keep it open
                bool on = tb.IsChecked == true; if (on) openProcs.Add(g.Name); else openProcs.Remove(g.Name); det.Visibility = on ? Visibility.Visible : Visibility.Collapsed;
            };
            AutomationProperties.SetName(tb, $"{g.Name}, {Load.CatWord(g.Cat)}, {g.Count} running, {Load.Cores(g.Cores)} of {cores} cores, {g.Priority} priority, {Math.Round(g.RamMb)} MB. Show what Paceline did to it");
            return tb;
        }
        static bool IsInside(DependencyObject o, DependencyObject outer)
        {
            for (var x = o; x != null; x = x is Visual || x is System.Windows.Media.Media3D.Visual3D ? VisualTreeHelper.GetParent(x) : LogicalTreeHelper.GetParent(x))
                if (x == outer) return true;
            return false;
        }

        // what Paceline did to a program:
        // a plain timeline, newest first, grouped by day, one line per action: when, the result, what
        // and why in plain words; "Changes only" hides what was only logged (watch mode) or skipped.
        internal static readonly string[] ChangeKinds = { "live", "undo", "failed", "denied", "unrestorable" };
        // the segmented pills (range picker Live 6m / 1h / 24h / 7d, Changes only, the update channel). Every
        // state keeps the exact same box:
        // the text never changes weight (the selected one is told by its fill), the border is 1 px in every state, and the
        // keyboard focus ring is a separate 2 px outline drawn on a margin that is always reserved (transparent when not
        // focused), so neither hover, checked nor focus moves a pixel; layout rounding keeps it whole at every DPI.
        internal static ControlTemplate SegTemplate() => Tpl($@"<ControlTemplate {Ns} TargetType=""ToggleButton""><Border x:Name=""ring"" BorderThickness=""2"" BorderBrush=""Transparent"" CornerRadius=""6"" Margin=""0,0,2,0"" Padding=""0"" UseLayoutRounding=""True"" SnapsToDevicePixels=""True""><Border x:Name=""b"" Background=""{{DynamicResource c.s2}}"" BorderBrush=""{{DynamicResource c.line}}"" BorderThickness=""1"" CornerRadius=""4"" Padding=""12,0"" Height=""32"" UseLayoutRounding=""True"" SnapsToDevicePixels=""True""><ContentPresenter x:Name=""cp"" VerticalAlignment=""Center"" HorizontalAlignment=""Center"" TextElement.Foreground=""{{DynamicResource c.t1}}"" TextElement.FontWeight=""SemiBold""/></Border></Border><ControlTemplate.Triggers><Trigger Property=""IsMouseOver"" Value=""True""><Setter TargetName=""b"" Property=""BorderBrush"" Value=""{{DynamicResource c.t2}}""/></Trigger><Trigger Property=""IsChecked"" Value=""True""><Setter TargetName=""b"" Property=""Background"" Value=""{{DynamicResource c.acc}}""/><Setter TargetName=""b"" Property=""BorderBrush"" Value=""{{DynamicResource c.acc}}""/><Setter TargetName=""cp"" Property=""TextElement.Foreground"" Value=""{{DynamicResource c.onacc}}""/></Trigger><Trigger Property=""IsKeyboardFocused"" Value=""True""><Setter TargetName=""ring"" Property=""BorderBrush"" Value=""{{DynamicResource c.acc}}""/></Trigger></ControlTemplate.Triggers></ControlTemplate>");
        internal bool procChangesOnly;
        static ControlTemplate foldT;
        const int TimelineMax = 40;
        StackPanel Timeline(ProcGroup g, List<JRow> rows, List<JRow> open, string where, double now)
        {
            var box = new StackPanel { Margin = new Thickness(18, Tokens.Sp1, 0, Tokens.Sp3) };
            var from = Txt(where, Tokens.FsXs, "t3"); box.Children.Add(from);
            var head = Txt("", Tokens.FsSm, "t1"); head.Margin = new Thickness(0, Tokens.Sp1, 0, 0);
            Act(head, $"{PrioWords(g.Priority)}:", PrioHint(g.Priority) + "." + (open.Count > 0 ? $" Paceline's change in place now: {string.Join(", ", open.Select(o => Format.What(o.Action).ToLowerInvariant()))}." : ""));
            box.Children.Add(head);
            if (rows.Count == 0)
            {
                var none = Txt($"Paceline has not done anything to {g.Name}.", Tokens.FsSm, "t2"); none.Margin = new Thickness(0, Tokens.Sp2, 0, 0);
                box.Children.Add(none);
                return box;
            }
            int changes = rows.Count(r => ChangeKinds.Contains(r.Kind));
            var bar = new DockPanel { Margin = new Thickness(0, Tokens.Sp3, 0, Tokens.Sp1), LastChildFill = true };
            var only = new ToggleButton { Content = "Changes only", Template = segT, FocusVisualStyle = null, Cursor = System.Windows.Input.Cursors.Hand, FontSize = Tokens.FsSm, IsChecked = procChangesOnly };
            AutomationProperties.SetName(only, "Show changes only, hide what was only logged");
            DockPanel.SetDock(only, Dock.Right); bar.Children.Add(only);
            var count = Txt($"{Format.Count(rows.Count, "action")}, {Format.Count(changes, "change")} (done, undone, blocked or failed)", Tokens.FsSm, "t2", true); count.VerticalAlignment = VerticalAlignment.Center;
            bar.Children.Add(count);
            box.Children.Add(bar);
            var list = new StackPanel();
            box.Children.Add(list);
            void Fill()
            {
                list.Children.Clear();
                var shown = rows.Where(r => !procChangesOnly || ChangeKinds.Contains(r.Kind)).OrderByDescending(r => r.Ts).ThenByDescending(r => r.Id).ToList();
                if (shown.Count == 0) { list.Children.Add(Txt("No changes: everything here was only logged (watch mode, nothing done).", Tokens.FsSm, "t2")); return; }
                // the same sentence again on the same day (several copies of a program, or a repeat) is one line with its count
                var runs = new List<(JRow R, int N)>();
                foreach (var r in shown)
                {
                    if (runs.Count > 0 && LineKey(runs[^1].R) == LineKey(r)) runs[^1] = (runs[^1].R, runs[^1].N + 1);
                    else runs.Add((r, 1));
                }
                DateTime today = Format.Local(now).Date;
                bool narrow = Narrow;
                foreach (var day in runs.Take(TimelineMax).GroupBy(x => Format.Local(x.R.Ts).Date))
                {
                    string dw = day.Key == today ? "Today" : day.Key == today.AddDays(-1) ? "Yesterday" : day.Key.ToString("ddd, MMM d", CultureInfo.CurrentCulture);
                    // today and yesterday open; older days folded under one line with their count (click to open)
                    bool fold = day.Key < today.AddDays(-1);
                    var lines = new StackPanel { Visibility = fold ? Visibility.Collapsed : Visibility.Visible };
                    foreach (var (r, k) in day) lines.Children.Add(TimelineLine(r, k, narrow));
                    if (fold)
                    {
                        int cnt = day.Sum(x => x.N);
                        var head = new ToggleButton { Content = Txt($"{dw}: {Format.Count(cnt, "action")} (show)", Tokens.FsXs, "t3", true), Template = foldT ??= Tpl($@"<ControlTemplate {Ns} TargetType=""ToggleButton""><Border Background=""Transparent""><ContentPresenter/></Border></ControlTemplate>"), Cursor = System.Windows.Input.Cursors.Hand, Margin = new Thickness(0, Tokens.Sp2, 0, Tokens.Sp1), HorizontalAlignment = HorizontalAlignment.Left };
                        AutomationProperties.SetName(head, $"{dw}, {Format.Count(cnt, "action")}: show or hide");
                        head.Click += (s, e) => { bool on = head.IsChecked == true; lines.Visibility = on ? Visibility.Visible : Visibility.Collapsed; ((TextBlock)head.Content).Text = $"{dw}: {Format.Count(cnt, "action")} ({(on ? "hide" : "show")})"; };
                        list.Children.Add(head);
                    }
                    else
                    {
                        var dh = Txt(dw, Tokens.FsXs, "t3", true); dh.Margin = new Thickness(0, Tokens.Sp2, 0, Tokens.Sp1);
                        list.Children.Add(dh);
                    }
                    list.Children.Add(lines);
                }
                int older = runs.Skip(TimelineMax).Sum(x => x.N);
                if (older > 0) { var more = Txt($"{Format.Count(older, "older action")} not shown. The Decisions log has them all.", Tokens.FsXs, "t3"); more.Margin = new Thickness(0, Tokens.Sp2, 0, 0); list.Children.Add(more); }
            }
            only.Click += (s, e) => { procChangesOnly = only.IsChecked == true; Fill(); };
            Fill();
            return box;
        }
        // one action: time, the result as a coloured word, then what and why
        static string LineWhat(JRow r) => r.Kind == "shadow" ? Cap1(Format.Would(r.Action, r.Exe)) : Format.What(r.Action);
        static string LineWhy(JRow r) => string.IsNullOrEmpty(r.Reason) ? PartName(r.Feature) : $"{PartName(r.Feature)}: {r.Reason}";
        static string LineKey(JRow r) => $"{Format.Local(r.Ts):yyyyMMdd}|{r.Kind}|{Format.Sentence(r.Kind, r.Feature, r.Action, r.Reason)}";
        // narrow: the result word starts the text instead of having its own column
        static FrameworkElement TimelineLine(JRow r, int n, bool narrow)
        {
            var g = new Grid { Margin = new Thickness(0, 1, 0, 1) };
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(44) });
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(narrow ? 0 : 104) });
            g.ColumnDefinitions.Add(new ColumnDefinition());
            var when = Txt(Format.Local(r.Ts).ToString("HH:mm", CultureInfo.CurrentCulture), Tokens.FsSm, "t2"); when.TextWrapping = TextWrapping.NoWrap;
            Typography.SetNumeralAlignment(when, FontNumeralAlignment.Tabular);
            g.Children.Add(when);
            var (orole, oword) = Format.Out.TryGetValue(r.Kind, out var o) ? o : ("t2", r.Kind);
            var res = Txt(oword, Tokens.FsSm, orole == "watch" ? "t2" : orole, true); res.TextWrapping = TextWrapping.NoWrap; res.TextTrimming = TextTrimming.CharacterEllipsis;
            Grid.SetColumn(res, 1); if (!narrow) g.Children.Add(res);
            // one plain sentence per action (what and why), repeats as "x4"
            string what = Format.Sentence(r.Kind, r.Feature, r.Action, r.Reason);
            var t = Txt("", Tokens.FsSm, "t1");
            if (narrow) { var rr = new Run(oword + ": ") { FontWeight = FontWeights.SemiBold }; rr.SetResourceReference(TextElement.ForegroundProperty, "c." + (orole == "watch" ? "t2" : orole)); t.Inlines.Add(rr); }
            t.Inlines.Add(new Run(what));
            if (n > 1) { var rep = new Run($"  x{n}") { FontWeight = FontWeights.SemiBold }; rep.SetResourceReference(TextElement.ForegroundProperty, "c.t2"); t.Inlines.Add(rep); }
            Grid.SetColumn(t, 2); g.Children.Add(t);
            AutomationProperties.SetName(g, $"{Format.Full(r.Ts)}, {oword}: {what}{(n > 1 ? $", {n} times" : "")}");
            return g;
        }
        static string Cap1(string s) => string.IsNullOrEmpty(s) ? s : char.ToUpperInvariant(s[0]) + s.Substring(1);
        FrameworkElement PlainRow(string role, string title, string sub, double v, int cores, double max)
        {
            bool narrow = Narrow;
            var sp = new StackPanel();
            var line = ProcLine(role, new Inline[] { new Run(title) { FontWeight = FontWeights.SemiBold } }, v, cores, max, "", "", narrow);
            line.ToolTip = sub;
            sp.Children.Add(line);
            var s = Txt(sub, Tokens.FsXs, "t3"); s.Margin = new Thickness(18, -4, 0, Tokens.Sp1);
            sp.Children.Add(s);
            AutomationProperties.SetName(sp, $"{title}: {Load.Cores(v)} of {cores} cores. {sub}");
            return sp;
        }

        // 7 d: one row per day, empty days say so
        void DrawDays(double now, OverviewData d)
        {
            daysTable.Children.Clear();
            if (busyRange != 3) { daysTable.Visibility = Visibility.Collapsed; return; }
            daysTable.Visibility = Visibility.Visible;
            bool narrow = Narrow;
            var cols = narrow ? new[] { "Day", "Average load", "Maxed out" } : new[] { "Day", "Average load", "Busiest hour", "Maxed out", "Game sessions", "Paceline changes" };
            var widths = narrow ? new double[] { 90, -1, 90 } : new double[] { 110, -1, 120, 100, 120, 130 };
            Grid Row(int i)
            {
                var g = new Grid { MinHeight = 30 };
                foreach (var w in widths) g.ColumnDefinitions.Add(new ColumnDefinition { Width = w < 0 ? new GridLength(1, GridUnitType.Star) : new GridLength(w) });
                return g;
            }
            void Cell(Grid g, int col, UIElement e) { Grid.SetColumn(e, col); if (e is FrameworkElement fe) { fe.VerticalAlignment = VerticalAlignment.Center; fe.Margin = new Thickness(0, 0, Tokens.Sp3, 0); } g.Children.Add(e); }
            var head = Row(0);
            for (int i = 0; i < cols.Length; i++) { var t = Txt(cols[i], Tokens.FsXs, "t3", true); t.TextWrapping = TextWrapping.NoWrap; Cell(head, i, t); }
            daysTable.Children.Add(head);
            var today = Format.Local(now).Date;
            foreach (var day in busyDays.AsEnumerable().Reverse())
            {
                var g = Row(1);
                var rule = new Border { BorderThickness = new Thickness(0, 1, 0, 0), Child = g, Padding = new Thickness(0, 2, 0, 2) }; rule.SetResourceReference(Border.BorderBrushProperty, "c.line");
                string dn = day.Day == today ? "Today" : day.Day == today.AddDays(-1) ? "Yesterday" : day.Day.ToString("ddd MMM d", CultureInfo.CurrentCulture);
                var dt = Txt(dn, Tokens.FsSm, "t1", true); dt.TextWrapping = TextWrapping.NoWrap; Cell(g, 0, dt);
                double a = new DateTimeOffset(day.Day).ToUnixTimeSeconds(), b = new DateTimeOffset(day.Day.AddDays(1)).ToUnixTimeSeconds();
                var ses = d.Sessions.Where(s => (Num(s["start"]) ?? 0) >= a && (Num(s["start"]) ?? 0) < b).ToList();
                int chg = d.Rows.Count(x => x.Kind == "live" && x.Ts >= a && x.Ts < b);
                if (day.N == 0)
                {
                    // a day with no samples after a day with some: Paceline was not running, not "no data yet"
                    var nd = Txt(busyDays.Any(x => x.Day < day.Day && x.N > 0) ? "Paceline was not running" : "no data yet", Tokens.FsSm, "t3"); Cell(g, 1, nd);
                    for (int i = 2; i < cols.Length; i++) Cell(g, i, Txt("-", Tokens.FsSm, "t3"));
                }
                else
                {
                    var av = new DockPanel();
                    var at = Txt($"{Math.Round(day.Avg)}%", Tokens.FsSm, "t1", true); at.Width = 44; at.TextAlignment = TextAlignment.Right; DockPanel.SetDock(at, Dock.Right); av.Children.Add(at);
                    av.Children.Add(new ShareBar { Parts = new() { (Load.Role(day.Avg), day.Avg) }, Max = 100, BarH = 10, VerticalAlignment = VerticalAlignment.Center });
                    AutomationProperties.SetName(av, $"Average load {Math.Round(day.Avg)} percent, {Load.Word(day.Avg)}");
                    Cell(g, 1, av);
                    int ci = 2;
                    if (!narrow) Cell(g, ci++, Txt(day.BusiestHour < 0 ? "-" : $"{day.BusiestHour:00}:00 ({Math.Round(day.BusiestHourAvg)}%)", Tokens.FsSm, "t1"));
                    Cell(g, ci++, Txt(Mins(day.MaxedMin), Tokens.FsSm, day.MaxedMin >= 60 ? "bad" : "t1"));
                    if (!narrow)
                    {
                        double gm = ses.Sum(s => (Num(s["end"]) ?? 0) - (Num(s["start"]) ?? 0)) / 60;
                        Cell(g, ci++, Txt(ses.Count == 0 ? "none" : $"{ses.Count} ({Mins(gm)})", Tokens.FsSm, "t1"));
                        Cell(g, ci++, Txt(chg.ToString(CultureInfo.InvariantCulture), Tokens.FsSm, "t1"));
                    }
                }
                daysTable.Children.Add(rule);
            }
        }
    }
}

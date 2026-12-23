// The Paceline window (code-only WPF, as auto-fan-curve's MainWindow) and its tray icon. It shows what the web view
// (src/view.html) shows, in the same words: the health checks, how busy the PC is, what Paceline itself costs, what
// each part is doing, right now, what it could not undo and its recent decisions; plus Felt worse, Learning and Start
// with Windows. Closing the window hides it to the tray; Exit (tray or Settings) stops the engine and quits.
// Data and drawing: MainWindow.Data.cs; tray, actions and the offscreen render: MainWindow.Tray.cs.
using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Documents;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Shapes;
using System.Windows.Threading;
using System.Text.Json.Nodes;
using WF = System.Windows.Forms;

namespace PacelineApp
{
    public sealed partial class MainWindow : Window
    {
        readonly bool headless;
        bool exiting, hintShown, busy;
        double? nowOverride; // render: the fixture's own clock, so "ago" texts are stable
        DateTime lastOk = DateTime.MinValue; bool everOk;
        bool learningOff; bool? bootOn;
        string lastRecentKey = "", lastStuckKey = "";
        readonly DispatcherTimer timer = new() { Interval = TimeSpan.FromMilliseconds(Tokens.RefreshMs) };
        WF.NotifyIcon tray; WF.ToolStripMenuItem trayLearn, trayBoot;

        readonly Ellipse connDot = new() { Width = Tokens.Dot, Height = Tokens.Dot };
        readonly TextBlock connText = Txt("Connecting", Tokens.FsSm, "t2"), ageText = Txt("", Tokens.FsSm, "t3");
        Border lostBanner, stuckBanner; readonly TextBlock lostText = Txt("", Tokens.FsMd, "t1"), stuckText = Txt("", Tokens.FsMd, "t1");
        readonly Button startBtn;
        readonly TextBlock leadTitle = Txt("Waiting for Paceline", Tokens.FsLg, "t1", true), leadSub = Txt("", Tokens.FsMd, "t2"), leadAct = Txt("", Tokens.FsSm, "t2");
        readonly CheckRing ring = new();
        readonly StackPanel conds = new();
        readonly LineChart cpu = new() { Max = 100, GridAt = new double[] { 0, 50, 100 }, Axis = true, Hover = true, LineRole = "pc", ChartHeight = Tokens.ChartH };
        readonly LineChart self = new() { Max = Tokens.MeterCpuMax, Budget = Tokens.BudgetCpuPct, LineRole = "acc", ChartHeight = Tokens.ChartHSm, PadL = Tokens.Sp1 };
        readonly TextBlock cpuAct = Txt("", Tokens.FsSm, "t2"), costAct = Txt("", Tokens.FsSm, "t2");
        readonly StackPanel meters = new();
        readonly StackPanel parts = new(), stuck = new(), log = new();
        readonly Grid facts = new();
        readonly Button feltBtn;
        readonly ToggleButton learnSw, bootSw;
        readonly TextBlock ctlWhy = Txt("", Tokens.FsSm, "t2"), say = Txt("", Tokens.FsSm, "t2");
        readonly Border page;
        readonly Image mark = new() { Width = 24, Height = 24 };

        public MainWindow(bool headless)
        {
            this.headless = headless;
            Title = "Paceline";
            Width = Tokens.WindowW; Height = Tokens.WindowH; MinWidth = Tokens.WindowMinW; MinHeight = Tokens.WindowMinH;
            FontFamily = new FontFamily(Tokens.Font); FontSize = Tokens.FsMd;
            try
            {
                using var ic = MakeIcon();
                var src = System.Windows.Interop.Imaging.CreateBitmapSourceFromHIcon(ic.Handle, Int32Rect.Empty, BitmapSizeOptions.FromEmptyOptions());
                Icon = src; mark.Source = src;
            }
            catch { }
            SetResourceReference(BackgroundProperty, "c.bg");
            cpu.HoverLabel = v => Math.Round(v).ToString(CultureInfo.InvariantCulture) + "%";
            cpu.Label = v => Math.Round(v).ToString(CultureInfo.InvariantCulture) + "% now";
            self.Label = v => v.ToString("0.00", CultureInfo.InvariantCulture) + "%";
            AutomationProperties.SetName(cpu, "Whole PC CPU load over the last minutes");
            AutomationProperties.SetName(self, "Paceline's own CPU, 1-minute average, against its 0.5 percent budget");
            AutomationProperties.SetName(ring, "Health checks met");

            feltBtn = PrimaryButton("Felt worse: undo the last change");
            feltBtn.Click += async (s, e) => await FeltWorse();
            startBtn = PrimaryButton("Start Paceline");
            // starting from the banner is turning Paceline on (the switch stores it, so an app restart keeps it running)
            startBtn.Click += async (s, e) => await SetPaceline(true);
            learnSw = Switch("Learning"); learnSw.Click += async (s, e) => await SetLearning(learnSw.IsChecked == true);
            bootSw = Switch("Start with Windows"); bootSw.Click += async (s, e) => await SetBoot(bootSw.IsChecked == true);

            page = BuildPage();
            Content = new ScrollViewer { VerticalScrollBarVisibility = ScrollBarVisibility.Auto, HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled, Content = page, Focusable = false };
            ApplyTheme(SystemDark());
            Offline(false);
            if (!headless)
            {
                BuildTray();
                TaskbarItemInfo = new System.Windows.Shell.TaskbarItemInfo();
                timer.Tick += async (s, e) => await Tick();
                timer.Start();
                IsVisibleChanged += (s, e) => { timer.Interval = TimeSpan.FromMilliseconds(IsVisible ? Tokens.RefreshMs : Tokens.RefreshHiddenMs); if (IsVisible) _ = Tick(); else TrimSoon(); };
                TrimSoon(); // started in the tray: trimmed once the first ticks are done
                Microsoft.Win32.SystemEvents.UserPreferenceChanged += (s, e) => Dispatcher.BeginInvoke(new Action(() => ApplyTheme(SystemDark())));
                _ = Tick(); _ = ReadBoot();
            }
        }

        // memory (PacelineApp once used about 320 MB): measured, the app in the tray alone is about 146 MB
        // working set (80 MB private); the rest is what the open window left behind after it went to the tray: the
        // garbage collector keeps its heap grown by the page rebuilds, and the pages' render memory stays in the working
        // set. Hidden in the tray, the app gives it back: a compacting collection that returns free memory to Windows, then
        // the working set trimmed, 5 s after it hides and every 10 minutes while hidden (all of it is paged back in on use).
        [System.Runtime.InteropServices.DllImport("psapi.dll")] static extern bool EmptyWorkingSet(IntPtr process);
        DateTime lastTrim = DateTime.MinValue;
        void TrimSoon()
        {
            var t = new DispatcherTimer { Interval = TimeSpan.FromSeconds(5) };
            t.Tick += (s, e) => { t.Stop(); TrimMemory(); };
            t.Start();
        }
        internal void TrimMemory()
        {
            if (headless || IsVisible) return;
            lastTrim = DateTime.UtcNow;
            GC.Collect(2, GCCollectionMode.Aggressive, true, true);
            GC.WaitForPendingFinalizers();
            try { using var me = System.Diagnostics.Process.GetCurrentProcess(); EmptyWorkingSet(me.Handle); } catch { }
        }

        static TextBlock Txt(string s, double size, string role, bool strong = false)
        {
            var t = new TextBlock { Text = s, FontSize = size, TextWrapping = TextWrapping.Wrap };
            t.SetResourceReference(TextBlock.ForegroundProperty, "c." + role);
            if (strong) t.FontWeight = FontWeights.SemiBold;
            if (size >= Tokens.FsLg) t.LineHeight = Math.Round(size * 1.25);
            return t;
        }
        static void Act(TextBlock t, string bold, string rest)
        {
            t.Inlines.Clear();
            if (!string.IsNullOrEmpty(bold)) t.Inlines.Add(new Run(bold + " ") { FontWeight = FontWeights.SemiBold });
            if (!string.IsNullOrEmpty(rest)) t.Inlines.Add(new Run(rest));
            t.Visibility = string.IsNullOrEmpty(bold) && string.IsNullOrEmpty(rest) ? Visibility.Collapsed : Visibility.Visible;
        }
        static Border Card(string title, params UIElement[] body)
        {
            var sp = new StackPanel();
            if (title != null) { var h = Txt(title, Tokens.FsMd, "t1", true); h.Margin = new Thickness(0, 0, 0, Tokens.Sp3); AutomationProperties.SetHeadingLevel(h, AutomationHeadingLevel.Level2); sp.Children.Add(h); }
            foreach (var b in body) sp.Children.Add(b);
            var c = new Border { CornerRadius = new CornerRadius(Tokens.RMd), Padding = new Thickness(Tokens.Sp5, Tokens.Sp4, Tokens.Sp5, Tokens.Sp5), Child = sp };
            c.SetResourceReference(Border.BackgroundProperty, "c.s1");
            return c;
        }

        const string Ns = "xmlns=\"http://schemas.microsoft.com/winfx/2006/xaml/presentation\" xmlns:x=\"http://schemas.microsoft.com/winfx/2006/xaml\"";
        static ControlTemplate primaryT, secondaryT, switchT;
        static ControlTemplate Tpl(string xaml) => (ControlTemplate)XamlReader.Parse(xaml);
        static Button PrimaryButton(string text)
        {
            primaryT ??= Tpl($@"<ControlTemplate {Ns} TargetType=""Button""><Border x:Name=""b"" Background=""{{DynamicResource c.acc}}"" CornerRadius=""4"" Padding=""16,0"" MinHeight=""36"" RenderTransformOrigin=""0.5,0.5""><ContentPresenter x:Name=""cp"" VerticalAlignment=""Center"" HorizontalAlignment=""Center"" TextElement.Foreground=""{{DynamicResource c.onacc}}"" TextElement.FontWeight=""SemiBold""/></Border><ControlTemplate.Triggers><Trigger Property=""IsMouseOver"" Value=""True""><Setter TargetName=""b"" Property=""Opacity"" Value=""0.9""/></Trigger><Trigger Property=""IsPressed"" Value=""True""><Setter TargetName=""b"" Property=""RenderTransform""><Setter.Value><ScaleTransform ScaleX=""0.98"" ScaleY=""0.98""/></Setter.Value></Setter></Trigger><Trigger Property=""IsEnabled"" Value=""False""><Setter TargetName=""b"" Property=""Background"" Value=""{{DynamicResource c.s3}}""/><Setter TargetName=""cp"" Property=""TextElement.Foreground"" Value=""{{DynamicResource c.t2}}""/></Trigger></ControlTemplate.Triggers></ControlTemplate>");
            return new Button { Content = text, Template = primaryT, Cursor = System.Windows.Input.Cursors.Hand, HorizontalAlignment = HorizontalAlignment.Left, FontSize = Tokens.FsMd };
        }
        static Button SecondaryButton(string text)
        {
            secondaryT ??= Tpl($@"<ControlTemplate {Ns} TargetType=""Button""><Border x:Name=""b"" Background=""{{DynamicResource c.s2}}"" BorderBrush=""{{DynamicResource c.ctrl}}"" BorderThickness=""1"" CornerRadius=""4"" Padding=""16,0"" MinHeight=""36""><ContentPresenter x:Name=""cp"" VerticalAlignment=""Center"" HorizontalAlignment=""Center"" TextElement.Foreground=""{{DynamicResource c.t1}}""/></Border><ControlTemplate.Triggers><Trigger Property=""IsMouseOver"" Value=""True""><Setter TargetName=""b"" Property=""Background"" Value=""{{DynamicResource c.s3}}""/></Trigger><Trigger Property=""IsEnabled"" Value=""False""><Setter TargetName=""cp"" Property=""TextElement.Foreground"" Value=""{{DynamicResource c.t2}}""/></Trigger></ControlTemplate.Triggers></ControlTemplate>");
            return new Button { Content = text, Template = secondaryT, Cursor = System.Windows.Input.Cursors.Hand, HorizontalAlignment = HorizontalAlignment.Left, FontSize = Tokens.FsMd };
        }
        // a switch: a settings toggle that applies at once (track 40x20, the knob slides right and turns accent when on)
        static ToggleButton Switch(string name)
        {
            switchT ??= Tpl($@"<ControlTemplate {Ns} TargetType=""ToggleButton""><Grid Background=""Transparent"" MinHeight=""36""><Border x:Name=""track"" Width=""40"" Height=""20"" CornerRadius=""10"" BorderThickness=""1"" BorderBrush=""{{DynamicResource c.ctrl}}"" Background=""{{DynamicResource c.s1}}"" VerticalAlignment=""Center""><Ellipse x:Name=""knob"" Width=""12"" Height=""12"" Fill=""{{DynamicResource c.t2}}"" HorizontalAlignment=""Left"" Margin=""3,0,3,0""/></Border></Grid><ControlTemplate.Triggers><Trigger Property=""IsMouseOver"" Value=""True""><Setter TargetName=""track"" Property=""BorderBrush"" Value=""{{DynamicResource c.t2}}""/></Trigger><Trigger Property=""IsChecked"" Value=""True""><Setter TargetName=""track"" Property=""Background"" Value=""{{DynamicResource c.acc}}""/><Setter TargetName=""track"" Property=""BorderBrush"" Value=""{{DynamicResource c.acc}}""/><Setter TargetName=""knob"" Property=""Fill"" Value=""{{DynamicResource c.onacc}}""/><Setter TargetName=""knob"" Property=""HorizontalAlignment"" Value=""Right""/></Trigger><Trigger Property=""IsEnabled"" Value=""False""><Setter TargetName=""track"" Property=""Opacity"" Value=""0.5""/></Trigger></ControlTemplate.Triggers></ControlTemplate>");
            var t = new ToggleButton { Template = switchT, Cursor = System.Windows.Input.Cursors.Hand, VerticalAlignment = VerticalAlignment.Center };
            AutomationProperties.SetName(t, name);
            return t;
        }        static Border Banner(string role, TextBlock text, UIElement extra = null)
        {
            var g = new Grid();
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto }); g.ColumnDefinitions.Add(new ColumnDefinition()); g.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var icon = new TextBlock { Text = "!", FontWeight = FontWeights.Bold, FontSize = Tokens.FsMd, TextAlignment = TextAlignment.Center, VerticalAlignment = VerticalAlignment.Center };
            icon.SetResourceReference(TextBlock.ForegroundProperty, "c.s1");
            var disc = new Border { CornerRadius = new CornerRadius(10), Width = 20, Height = 20, Child = icon, Margin = new Thickness(0, 0, Tokens.Sp3, 0), VerticalAlignment = VerticalAlignment.Center };
            disc.SetResourceReference(Border.BackgroundProperty, "c." + role);
            g.Children.Add(disc);
            Grid.SetColumn(text, 1); text.VerticalAlignment = VerticalAlignment.Center; g.Children.Add(text);
            if (extra is FrameworkElement fx) { Grid.SetColumn(fx, 2); fx.Margin = new Thickness(Tokens.Sp3, 0, 0, 0); fx.VerticalAlignment = VerticalAlignment.Center; g.Children.Add(fx); }
            var b = new Border { CornerRadius = new CornerRadius(Tokens.RMd), Padding = new Thickness(Tokens.Sp4, Tokens.Sp3, Tokens.Sp4, Tokens.Sp3), BorderThickness = new Thickness(1), Child = g, Visibility = Visibility.Collapsed, Margin = new Thickness(0, 0, 0, Tokens.Sp4) };
            b.SetResourceReference(Border.BackgroundProperty, "c.s1"); b.SetResourceReference(Border.BorderBrushProperty, "c." + role);
            return b;
        }
        static FrameworkElement StateTag(string role, string word)
        {
            var sp = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            var dot = new Ellipse { Width = Tokens.Dot, Height = Tokens.Dot, Margin = new Thickness(0, 0, Tokens.Sp2, 0), VerticalAlignment = VerticalAlignment.Center };
            dot.SetResourceReference(Shape.FillProperty, "c." + (role == "watch" ? "pc" : role));
            sp.Children.Add(dot);
            var t = Txt(word, Tokens.FsSm, role == "acc" || role == "bad" || role == "warn" ? role : "t1", true); t.TextWrapping = TextWrapping.NoWrap;
            sp.Children.Add(t);
            return sp;
        }

        Border BuildPage()
        {
            var root = new StackPanel { MaxWidth = Tokens.PageMax };
            var head = new DockPanel { Margin = new Thickness(0, 0, 0, Tokens.Sp4), LastChildFill = false };
            mark.Margin = new Thickness(0, 0, Tokens.Sp3, 0); mark.VerticalAlignment = VerticalAlignment.Center;
            var name = Txt("Paceline", Tokens.FsLg, "t1", true); name.VerticalAlignment = VerticalAlignment.Center; name.TextWrapping = TextWrapping.NoWrap;
            var conn = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(Tokens.Sp4, 0, 0, 0) };
            connDot.Margin = new Thickness(0, 0, Tokens.Sp2, 0); connDot.VerticalAlignment = VerticalAlignment.Center; connText.VerticalAlignment = VerticalAlignment.Center; connText.TextWrapping = TextWrapping.NoWrap;
            ageText.Margin = new Thickness(Tokens.Sp3, 0, 0, 0); ageText.VerticalAlignment = VerticalAlignment.Center; ageText.TextWrapping = TextWrapping.NoWrap;
            conn.Children.Add(connDot); conn.Children.Add(connText); conn.Children.Add(ageText);
            AutomationProperties.SetLiveSetting(connText, AutomationLiveSetting.Polite);
            head.Children.Add(mark); head.Children.Add(name); head.Children.Add(conn);
            // the Paceline on/off switch at the right of the header (under the name when narrow)
            var headRow = new TwoCol { Ratio = 0.6, StackUnder = 600, Margin = new Thickness(0, 0, 0, Tokens.Sp4) };
            head.Margin = new Thickness(0); headRow.Children.Add(head); headRow.Children.Add(BuildOnSwitch());
            root.Children.Add(headRow);

            lostBanner = Banner("bad", lostText, startBtn);
            stuckBanner = Banner("warn", stuckText);
            root.Children.Add(offBanner); root.Children.Add(lostBanner); root.Children.Add(stuckBanner);

            // lead: watching or acting, the checks ring and list, the next step
            // the ring left of the checks; under 520 px of card the ring sits above them
            var leadGrid = new TwoCol { First = Tokens.Ring, Gap = Tokens.Sp5, StackUnder = 520 };
            ring.VerticalAlignment = VerticalAlignment.Top; ring.HorizontalAlignment = HorizontalAlignment.Left;
            leadGrid.Children.Add(ring); leadGrid.Children.Add(conds);
            leadSub.Margin = new Thickness(0, Tokens.Sp1, 0, Tokens.Sp4);
            leadAct.Margin = new Thickness(0, Tokens.Sp3, 0, 0);
            AutomationProperties.SetHeadingLevel(leadTitle, AutomationHeadingLevel.Level1);
            var lead = Card(null, leadTitle, leadSub, leadGrid, leadAct);
            lead.Margin = new Thickness(0, 0, 0, Tokens.Sp4);
            var overview = new StackPanel();
            overview.Children.Add(lead);

            cpuAct.Margin = new Thickness(0, Tokens.Sp3, 0, 0); costAct.Margin = new Thickness(0, Tokens.Sp3, 0, 0); self.Margin = new Thickness(0, Tokens.Sp2, 0, 0);
            var row1 = new TwoCol { Ratio = 8.0 / 12, Margin = new Thickness(0, 0, 0, Tokens.Sp4) };

            row1.Children.Add(Card("What Paceline itself costs", meters, self, costAct));
            overview.Children.Add(row1);

            BuildDecisionCards(overview);

            facts.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(140) }); facts.ColumnDefinitions.Add(new ColumnDefinition());
            var row2 = new TwoCol { Ratio = 0.5, Margin = new Thickness(0, 0, 0, Tokens.Sp4) };
            row2.Children.Add(Card("What each part is doing", parts));
            row2.Children.Add(Card("Right now", facts));
            overview.Children.Add(row2);

            var stuckCard = Card("Changes Paceline could not undo", stuck);
            overview.Children.Add(stuckCard);

            var settings = new StackPanel();
            settings.Children.Add(SettingRow(bootSw, "Start with Windows", "Paceline opens in the tray when you sign in, and starts its engine."));
            settings.Children.Add(SettingRow(learnSw, "Learning", "Tries one setting at a time per game and keeps what wins. Off stops running trials and undoes them."));
            ctlWhy.Margin = new Thickness(0, 0, 0, Tokens.Sp2);
            settings.Children.Add(ctlWhy);
            var exitBtn = SecondaryButton("Exit Paceline"); exitBtn.Click += (s, e) => ExitApp(); exitBtn.Margin = new Thickness(0, Tokens.Sp3, 0, 0);
            settings.Children.Add(exitBtn);
            var exitHint = Txt("Exit undoes every change Paceline made, stops its engine and closes this app. Closing the window keeps Paceline running in the tray.", Tokens.FsSm, "t2");
            exitHint.Margin = new Thickness(0, Tokens.Sp2, 0, 0);
            settings.Children.Add(exitHint);
            var settingsPage = new StackPanel();
            settingsPage.Children.Add(Card("Settings", settings));
            settingsPage.Children.Add(BuildUpdatesCard());

            logSub.Margin = new Thickness(0, -Tokens.Sp2, 0, Tokens.Sp3);
            var logPage = Card("Decisions log", logSub, log);

            // pages: Overview (default, MainWindow.Overview.cs), Your rules (MainWindow.Rules.cs), Details (the checks, charts and decision pictures),
            // Plugins, Settings, Decisions log (the raw log, last)
            root.Children.Insert(1, BuildNav());
            foreach (var p in new FrameworkElement[] { BuildOverviewPage(), BuildRulesPage(), BuildGamesPage(), overview, BuildPluginsPage(), settingsPage, logPage }) { pages.Add(p); root.Children.Add(p); }
        if (pages.Count != PageNames.Length) throw new InvalidOperationException($"{pages.Count} pages for {PageNames.Length} tabs: a tab would show another page");
            ShowPage(0);
            var b = new Border { Padding = new Thickness(Tokens.Sp4), Child = root };
            b.SetResourceReference(Border.BackgroundProperty, "c.bg");
            TextElement.SetFontFamily(b, new FontFamily(Tokens.Font));
            return b;
        }
        static FrameworkElement SettingRow(ToggleButton sw, string name, string desc)
        {
            var g = new Grid { Margin = new Thickness(0, 0, 0, Tokens.Sp3) };
            g.ColumnDefinitions.Add(new ColumnDefinition()); g.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var sp = new StackPanel { VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, Tokens.Sp4, 0) };
            sp.Children.Add(Txt(name, Tokens.FsMd, "t1", true)); sp.Children.Add(Txt(desc, Tokens.FsSm, "t2"));
            g.Children.Add(sp); Grid.SetColumn(sw, 1); g.Children.Add(sw);
            return g;
        }

        static bool SystemDark()
        {
            try
            {
                using var k = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
                return k?.GetValue("AppsUseLightTheme") is int v && v == 0;
            }
            catch { return false; }
        }
        void ApplyTheme(bool dk)
        {
            foreach (var kv in Tokens.Palette)
            {
                var br = new SolidColorBrush(dk ? kv.Value.Dark : kv.Value.Light); br.Freeze();
                Resources["c." + kv.Key] = br;
            }
            Foreground = (Brush)Resources["c.t1"];
            foreach (var d in new Drawn[] { cpu, self, ring }.Concat(Descendants<Drawn>(this))) d.InvalidateVisual();
            foreach (var m in Descendants<BudgetBar>(meters)) m.InvalidateVisual();
        }
        static IEnumerable<T> Descendants<T>(DependencyObject d) where T : DependencyObject
        {
            foreach (var c in LogicalTreeHelper.GetChildren(d).OfType<DependencyObject>())
            {
                if (c is T t) yield return t;
                foreach (var x in Descendants<T>(c)) yield return x;
            }
        }
    }
}
// Settings > Updates, the tray's update state and the taskbar progress.
// One card: the state line (checking, up to date, downloading n%, ready,
// waiting until your game closes, restarting, could not reach the update server; a test build without a release key says
// so and offers no check) with its progress bar, What's new (its first lines, Show all for the rest),
// Restart to update and Check now with the last check time, then the version, the switch "Check for updates when
// Paceline starts", the channel and Go back to the previous version. When an update is ready: a dot on the tray icon,
// "Update ready: restart" in the tray menu and one quiet balloon per version; never a modal. Data: Updates.cs.
using System;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Documents;
using System.Windows.Shapes;
using System.Windows.Threading;
using WF = System.Windows.Forms;
using SD = System.Drawing;

namespace PacelineApp
{
    public sealed partial class MainWindow
    {
        readonly TextBlock upLine = Txt("", Tokens.FsMd, "t1", true), upSub = Txt("", Tokens.FsSm, "t2"), upPct = Txt("", Tokens.FsSm, "t2"),
            upNotesHead = Txt("", Tokens.FsSm, "t1", true), upNotes = Txt("", Tokens.FsSm, "t2"), upChecked = Txt("", Tokens.FsSm, "t3"),
            upVersion = Txt("", Tokens.FsSm, "t1"), upBackHint = Txt("", Tokens.FsSm, "t2");
        readonly Ellipse upDot = new() { Width = Tokens.Dot, Height = Tokens.Dot, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, Tokens.Sp2, 0) };
        readonly ShareBar upBar = new() { BarH = 6 };
        Grid upBarRow; StackPanel upNotesBox; FrameworkElement upBackRow, upBtns, upAutoRow;
        Button upRestart, upCheck, upBack; ToggleButton upAutoSw; readonly ToggleButton[] upCh = new ToggleButton[2];
        UpdateInfo upNow; string upCurrentSeen = Updates.AppVersion, upTrial = ""; bool upAsking; DateTime upBackArmed = DateTime.MinValue, upSyncAgain = DateTime.MinValue; bool upAdoptSaid, upSaid;
        WF.ToolStripMenuItem trayUpdate; SD.Icon iconPlain, iconDot;

        FrameworkElement BuildUpdatesCard()
        {
            var line = new DockPanel();
            DockPanel.SetDock(upDot, Dock.Left); line.Children.Add(upDot); line.Children.Add(upLine);
            AutomationProperties.SetLiveSetting(upLine, AutomationLiveSetting.Polite);
            upSub.Margin = new Thickness(Tokens.Sp4, Tokens.Sp1, 0, 0);
            upBarRow = new Grid { Margin = new Thickness(Tokens.Sp4, Tokens.Sp3, 0, 0) };
            upBarRow.ColumnDefinitions.Add(new ColumnDefinition()); upBarRow.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            upBar.VerticalAlignment = VerticalAlignment.Center; upBarRow.Children.Add(upBar);
            upPct.Margin = new Thickness(Tokens.Sp3, 0, 0, 0); upPct.TextWrapping = TextWrapping.NoWrap; upPct.MinWidth = 36; upPct.TextAlignment = TextAlignment.Right;
            Typography.SetNumeralAlignment(upPct, FontNumeralAlignment.Tabular);
            Grid.SetColumn(upPct, 1); upBarRow.Children.Add(upPct);
            AutomationProperties.SetName(upBar, "Download progress");
            upNotesBox = new StackPanel { Margin = new Thickness(Tokens.Sp4, Tokens.Sp3, 0, 0) };
            upNotes.Margin = new Thickness(0, Tokens.Sp1, 0, 0); upNotes.LineHeight = 20;
            upNotesMore.Margin = new Thickness(0, Tokens.Sp2, 0, 0);
            upNotesMore.Click += (s, e) => { upNotesAll = !upNotesAll; DrawNotes(upNow?.Notes ?? ""); };
            upNotesBox.Children.Add(upNotesHead); upNotesBox.Children.Add(upNotes); upNotesBox.Children.Add(upNotesMore);

            upRestart = PrimaryButton("Restart to update");
            upRestart.Click += async (s, e) => await AskUpdate("apply");
            upCheck = SecondaryButton("Check now");
            upCheck.Click += async (s, e) => await AskUpdate("check");
            var btns = new WrapPanel { Margin = new Thickness(Tokens.Sp4, Tokens.Sp4, 0, 0) };
            upRestart.Margin = new Thickness(0, 0, Tokens.Sp2, Tokens.Sp2); upCheck.Margin = new Thickness(0, 0, Tokens.Sp3, Tokens.Sp2);
            upChecked.VerticalAlignment = VerticalAlignment.Center; upChecked.Margin = new Thickness(0, 0, 0, Tokens.Sp2);
            btns.Children.Add(upRestart); btns.Children.Add(upCheck); btns.Children.Add(upChecked);
            upBtns = btns;

            var sep = new Border { Height = 1, Margin = new Thickness(0, Tokens.Sp3, 0, Tokens.Sp4) }; sep.SetResourceReference(Border.BackgroundProperty, "c.line");
            upVersion.Margin = new Thickness(0, 0, 0, Tokens.Sp3);
            upAutoSw = Switch("Check for updates when Paceline starts");
            upAutoSw.Click += async (s, e) => await SetUpdateAuto(upAutoSw.IsChecked == true);
            var auto = SettingRow(upAutoSw, "Check for updates when Paceline starts", "Then every 6 hours, never while a game is in front. Updates download in the background and wait for you.");
            upAutoRow = auto;

            var chRow = new Grid { Margin = new Thickness(0, 0, 0, Tokens.Sp3) };
            chRow.ColumnDefinitions.Add(new ColumnDefinition()); chRow.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var chText = new StackPanel { VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, Tokens.Sp4, 0) };
            chText.Children.Add(Txt("Channel", Tokens.FsMd, "t1", true)); chText.Children.Add(Txt("Stable gets tested releases. Beta gets new versions first.", Tokens.FsSm, "t2"));
            chRow.Children.Add(chText);
            var chBtns = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            segT ??= SegTemplate();
            var chNames = new[] { "stable", "beta" };
            for (int i = 0; i < 2; i++)
            {
                string ch = chNames[i];
                upCh[i] = new ToggleButton { Content = i == 0 ? "Stable" : "Beta", Template = segT, FocusVisualStyle = null, Cursor = System.Windows.Input.Cursors.Hand, FontSize = Tokens.FsSm };
                AutomationProperties.SetName(upCh[i], (i == 0 ? "Stable" : "Beta") + " update channel");
                upCh[i].Click += async (s, e) => await SetUpdateChannel(ch);
                chBtns.Children.Add(upCh[i]);
            }
            Grid.SetColumn(chBtns, 1); chRow.Children.Add(chBtns);

            upBack = SecondaryButton("Go back to the previous version");
            upBack.Click += async (s, e) => await GoBack();
            upBackHint.Margin = new Thickness(0, Tokens.Sp2, 0, 0);
            var back = new StackPanel(); back.Children.Add(upBack); back.Children.Add(upBackHint);
            upBackRow = back;

            var card = Card("Updates", line, upSub, upBarRow, upNotesBox, btns, sep, upVersion, auto, chRow, back);
            card.Margin = new Thickness(0, Tokens.Sp4, 0, 0);
            DrawUpdates(Updates.Read(Now));
            return card;
        }

        // What's new: the whole text the updater kept (src/updater.rs plain_notes), or its first lines while it is longer.
        // Nothing is dropped without the button that shows it
        readonly Button upNotesMore = SecondaryButton("Show all"); bool upNotesAll; string upNotesFor = "";
        const int NotesLines = 6, NotesChars = 500;
        static string FirstLines(string notes)
        {
            var l = notes.Split('\n'); int n = 0, len = 0;
            while (n < l.Length && n < NotesLines && (n == 0 || len + l[n].Length <= NotesChars)) len += l[n++].Length;
            while (n > 1 && l[n - 1].Trim().Length == 0) n--;
            // two lines more are shown at once: no button for that
            return l.Length - n <= 2 && l.Skip(n).Sum(x => x.Length) <= NotesChars / 2 ? notes : string.Join("\n", l.Take(n));
        }
        void DrawNotes(string notes)
        {
            string first = FirstLines(notes);
            upNotes.Text = upNotesAll ? notes : first;
            upNotesMore.Visibility = first.Length < notes.Length ? Visibility.Visible : Visibility.Collapsed;
            upNotesMore.Content = upNotesAll ? "Show less" : "Show all";
            AutomationProperties.SetName(upNotesMore, (upNotesAll ? "Show less" : "Show all") + " of what's new");
        }

        static string Pct(double p) => Math.Floor(Math.Clamp(p, 0, 100)).ToString(System.Globalization.CultureInfo.InvariantCulture) + "%";

        void DrawUpdates(UpdateInfo u)
        {
            upNow = u;
            string cur = u.Current.Length > 0 ? u.Current : Updates.AppVersion, v = u.Version;
            var (role, line, sub) = u.State switch
            {
                "checking" => ("acc", "Checking for updates", "Asking GitHub for the newest Paceline release."),
                "up_to_date" when u.GivenUp.Length > 0 => ("calm", "No update to install", $"This PC stays on version {cur}. Paceline went back from version {u.GivenUp}, so it does not offer that one again."),
                "up_to_date" => ("calm", "Up to date", $"Version {cur} is the newest on the {u.Channel} channel."),
                "downloading" => ("acc", $"Downloading version {v}: {Pct(u.Progress)}", "In the background, so you can keep working. Paceline says when it is ready."),
                "ready" => ("acc", $"Update ready: version {v}", "Downloaded and checked. Restart to update now, or it updates by itself the next time Paceline starts."),
                "waiting_game" => ("warn", "Waiting until your game closes", $"Paceline never switches versions while you play. It restarts into version {v} when the game closes."),
                "applying" => ("acc", $"Restarting into version {v}", "The engine and plugins restart. Your rules, data and settings stay."),
                "error" => ("bad", u.Error.Length > 0 ? u.Error : "The update check failed", "Paceline tries again at the next check. Check now tries at once."),
                "no_key" => ("pc", "Updates start with the first signed release.", "This is a test build."),
                _ when u.LastCheck > 0 => ("pc", "Not checked since the last change", u.AutoOff ? "Automatic checks are off: use Check now." : "Paceline checks again when it starts, then every 6 hours."),
                _ => ("pc", "Not checked yet", u.AutoOff ? "Automatic checks are off: use Check now." : "Paceline checks for updates when it starts."),
            };
            upDot.SetResourceReference(Shape.FillProperty, "c." + role);
            upLine.Text = line; upSub.Text = sub;
            // without a release key no check can help: no Check now, no last check, no automatic check switch
            upBtns.Visibility = upAutoRow.Visibility = u.State == "no_key" ? Visibility.Collapsed : Visibility.Visible;
            bool dl = u.State == "downloading";
            upBarRow.Visibility = dl ? Visibility.Visible : Visibility.Collapsed;
            upBar.Parts = new() { ("acc", Math.Clamp(u.Progress, 0, 100)) }; upBar.Max = 100; upBar.InvalidateVisual();
            upPct.Text = Pct(u.Progress);
            string notesFor = u.State == "up_to_date" ? cur : v;
            upNotesBox.Visibility = u.Notes.Length > 0 && notesFor.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
            upNotesHead.Text = $"What's new in version {notesFor}";
            if (upNotesFor != notesFor) { upNotesFor = notesFor; upNotesAll = false; }
            DrawNotes(u.Notes);
            upRestart.Visibility = u.IsReady || u.State == "applying" ? Visibility.Visible : Visibility.Collapsed;
            upRestart.IsEnabled = u.State == "ready" && !upAsking;
            upRestart.Content = u.State == "waiting_game" ? "Waiting until your game closes" : u.State == "applying" ? "Restarting" : "Restart to update";
            bool working = u.State is "checking" or "downloading" or "applying";
            upCheck.IsEnabled = !working && u.State != "waiting_game" && !upAsking;
            upCheck.Content = u.State == "checking" ? "Checking" : "Check now";
            upChecked.Text = u.LastCheck > 0 ? "Last checked " + Format.Ago(u.LastCheck, Now) : "Never checked";
            upVersion.Inlines.Clear();
            upVersion.Inlines.Add(new Run("Version " + cur) { FontWeight = FontWeights.SemiBold });
            upVersion.Inlines.Add(new Run($"  on the {u.Channel} channel" + (u.Previous.Length > 0 ? $", previous version {u.Previous} kept" : "")));
            upAutoSw.IsChecked = !u.AutoOff;
            upCh[0].IsChecked = u.Channel != "beta"; upCh[1].IsChecked = u.Channel == "beta";
            upBackRow.Visibility = u.Previous.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
            bool armed = (DateTime.UtcNow - upBackArmed).TotalSeconds < 8;
            upBack.Content = armed ? $"Go back to {u.Previous} now" : $"Go back to version {u.Previous}";
            upBack.IsEnabled = u.State != "applying" && !u.GoingBack && !upAsking; // a running check does not hold it up
            upBackHint.Text = armed ? "Click again to go back: Paceline restarts and never offers this version again. Your rules, data and settings stay."
                : "Paceline also goes back by itself when a new version does not start properly.";
            AutomationProperties.SetName(upBarRow, $"Download progress {Pct(u.Progress)}");
        }

        // every tick: the card, the tray, the taskbar, one balloon per ready version, and the install folder after a switch
        void RefreshUpdates()
        {
            var u = Updates.Read(Now);
            if (OnScreen) DrawUpdates(u); else upNow = u;
            if (headless) return;
            if (TaskbarItemInfo != null)
            {
                bool dl = u.State == "downloading";
                TaskbarItemInfo.ProgressState = dl ? System.Windows.Shell.TaskbarItemProgressState.Normal : System.Windows.Shell.TaskbarItemProgressState.None;
                if (dl) TaskbarItemInfo.ProgressValue = Math.Clamp(u.Progress / 100, 0, 1);
            }
            TrayUpdate(u);
            if (tray != null && u.State == "ready" && Updates.FirstNotice(u.Version))
                Balloon($"Update ready: version {u.Version}. Restart to update from the tray menu, or it updates the next time Paceline starts.");
            if (tray != null && !upSaid) { upSaid = true; var say = Updates.TakeSay(); if (!string.IsNullOrEmpty(say)) Balloon(say); }
            // a new version on trial is not followed yet; when it is given up (it failed, or the owner went back), only this line is due
            if (u.Pending.Length > 0) { upTrial = u.Pending; return; }
            if (upTrial.Length > 0 && u.Current.Length > 0 && u.Current != upTrial)
                Balloon($"Paceline went back from version {upTrial} to version {u.Current}. It does not offer {upTrial} again.");
            if (u.Current.Length > 0) upTrial = "";
            if (Updates.AdoptError != null && !upAdoptSaid)
            {
                // the new files wait for the next start; the version in use is not a switch to follow
                upAdoptSaid = true; upCurrentSeen = u.Current;
                Balloon($"Version {Updates.AppVersion} is not in use yet: one of its files cannot be read now (another program may hold it). Until then version {u.Current} runs. Paceline tries again the next time it starts.");
            }
            // a version switch (a proven update, or gone back): the install folder follows it. Compared with this app's own
            // version at first, so a switch made while the app was starting is seen too
            bool again = Updates.AdoptError == null && Updates.SyncLeft && DateTime.UtcNow >= upSyncAgain;
            if (u.Current.Length > 0 && (u.Current != upCurrentSeen || again))
            {
                upSyncAgain = DateTime.UtcNow.AddSeconds(30);
                upCurrentSeen = u.Current;
                var done = Updates.SyncInstall();
                if (done.Any(n => n.Equals("PacelineApp.exe", StringComparison.OrdinalIgnoreCase))) RelaunchApp();
                else if (done.Count > 0) Plugins.StopAdapters(); // the next tick starts them from their new exes
            }
        }

        // the tray's update state: the dot on the icon and the first menu item (the render dumps the same, MainWindow.Tray.cs)
        void TrayUpdate(UpdateInfo u)
        {
            if (trayUpdate != null)
            {
                trayUpdate.Available = u.IsReady;
                trayUpdate.Text = u.State == "waiting_game" ? "Update waits until your game closes" : "Update ready: restart";
                trayUpdate.Enabled = u.State == "ready";
            }
            if (tray == null) return;
            iconPlain ??= tray.Icon;
            iconDot ??= DotIcon(iconPlain);
            var want = u.IsReady ? iconDot : iconPlain;
            if (tray.Icon != want) tray.Icon = want;
        }
        internal static SD.Icon DotIcon(SD.Icon plain)
        {
            using var bmp = new SD.Bitmap(32, 32);
            using (var g = SD.Graphics.FromImage(bmp))
            {
                g.SmoothingMode = SD.Drawing2D.SmoothingMode.AntiAlias;
                g.DrawIcon(plain, new SD.Rectangle(0, 0, 32, 32));
                using var ring = new SD.SolidBrush(SD.Color.White); g.FillEllipse(ring, 17, 17, 15, 15);
                using var dot = new SD.SolidBrush(SD.Color.FromArgb(0xc2, 0x18, 0x5b)); g.FillEllipse(dot, 19, 19, 11, 11);
            }
            return SD.Icon.FromHandle(bmp.GetHicon());
        }

        async Task AskUpdate(string what)
        {
            if (upAsking) return;
            upAsking = true; DrawUpdates(upNow ?? Updates.Read(Now));
            try
            {
                if (what == "check") { upLine.Text = "Checking for updates"; upSub.Text = "Asking GitHub for the newest Paceline release."; }
                string why = await Updates.Ask(what);
                string msg = why != null ? "Could not do that: " + why + "."
                    : what == "check" ? "Checking for updates."
                    : what == "apply" ? "Restarting into the new version. If a game is running, Paceline waits until it closes."
                    : "Going back to the previous version.";
                Say(msg);
                if (!IsVisible && why != null) Balloon(msg);
            }
            finally { upAsking = false; }
            await Task.Delay(headless ? 0 : 600);
            RefreshUpdates();
        }
        async Task GoBack()
        {
            if ((DateTime.UtcNow - upBackArmed).TotalSeconds >= 8)
            {
                upBackArmed = DateTime.UtcNow; DrawUpdates(upNow ?? Updates.Read(Now));
                var t = new DispatcherTimer { Interval = TimeSpan.FromSeconds(8.2) };
                t.Tick += (s, e) => { t.Stop(); DrawUpdates(upNow ?? Updates.Read(Now)); };
                t.Start();
                return;
            }
            upBackArmed = DateTime.MinValue;
            await AskUpdate("rollback");
        }
        async Task SetUpdateAuto(bool on)
        {
            string why = await Updates.SetAuto(on);
            Say(why == null ? (on ? "Paceline checks for updates when it starts." : "Paceline no longer checks for updates by itself. Check now still works.") : "Could not change it: " + why + ".");
            RefreshUpdates();
        }
        async Task SetUpdateChannel(string ch)
        {
            string why = await Updates.SetChannel(ch);
            Say(why == null ? $"Update channel: {(ch == "beta" ? "Beta" : "Stable")}." : "Could not change the channel: " + why + ".");
            RefreshUpdates();
        }
        // the new PacelineApp.exe is in place: this copy quits (the engine keeps running) and the new one starts
        void RelaunchApp()
        {
            if (exiting) return;
            exiting = true;
            timer.Stop();
            Plugins.StopAdapters();
            bool trayOnly = !IsVisible;
            if (tray != null) { tray.Visible = false; tray.Dispose(); tray = null; }
            try { Updates.Relaunch(trayOnly); } catch (Exception ex) { Program.Log("update: could not start the new app: " + ex.Message); }
            Close(); Application.Current?.Shutdown();
        }
    }
}
// Games. Every
// process Paceline treats or treated as a game (seen with real evidence, known from before, or on your list), why,
// and when it was last seen; per process "Always a game" / "Never a game" (and "Let Paceline decide" once set).
// The list comes from `paceline games --json` (src/main.rs games_cmd, engine::games_list: state.json + config.json);
// a choice runs `paceline games always|never|auto <exe>`, written through the validated config path. Detection and
// the game hold read the same lists (collectors::GameOverrides), so a choice acts within one sample.
using System;
using System.Linq;
using System.Text.Json.Nodes;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;

namespace PacelineApp
{
    public sealed partial class MainWindow
    {
        internal static JsonObject renderGames; // render: ui/fixtures/games.json (a saved `paceline games --json`)
        internal static bool renderDismissAll; // render: every attention card dismissed (the Overview's empty attention state)
        JsonObject gamesData; DateTime gamesReadAt = DateTime.MinValue; bool gamesReading;
        readonly StackPanel gameList = new();
        readonly TextBlock gamesSub = Txt("", Tokens.FsSm, "t2"), gamesSay = Txt("", Tokens.FsSm, "t1", true);

        FrameworkElement BuildGamesPage()
        {
            gamesSub.Margin = new Thickness(0, -Tokens.Sp2, 0, Tokens.Sp3);
            gamesSub.Text = "While a game runs, Paceline pauses your background jobs and gives the game the best cores. A program counts as a game when it fills the screen in front while drawing 3D, draws 3D in front for a minute or more, or was a game before. Your choice here always wins.";
            gamesSay.Margin = new Thickness(0, 0, 0, Tokens.Sp3); gamesSay.Visibility = Visibility.Collapsed;
            var note = Txt("Never a game by default: Paceline itself, your jobs (python, py, node, llama-server, ollama, claude, PowerShell), browsers, chat apps, terminals and editors.", Tokens.FsXs, "t3");
            note.Margin = new Thickness(0, Tokens.Sp3, 0, 0);
            return Card("Games", gamesSub, gamesSay, gameList, note);
        }

        async Task GamesTick(bool force = false)
        {
            if (headless) gamesData = renderGames;
            else if (force || !gamesReading && IsVisible && WindowState != WindowState.Minimized && (DateTime.UtcNow - gamesReadAt).TotalSeconds >= (SettingsStamp() != gamesOf ? 1 : 30))
            {
                gamesReading = true; gamesOf = SettingsStamp();
                try { var r = await Task.Run(() => Rules.Run("games", "--json")); if (r.Ok) gamesData = JsonNode.Parse(r.Out) as JsonObject; }
                catch { }
                finally { gamesReading = false; gamesReadAt = DateTime.UtcNow; }
            }
            DrawGames();
        }

        internal static string GameWhy(JsonObject g, double now)
        {
            string ov = Str(g["override"]), why = Str(g["why"]);
            double? last = Num(g["last"]);
            bool running = g["running"] is JsonValue rv && rv.TryGetValue<bool>(out var run) && run;
            string seen = running ? "running now" : last is double l ? $"last seen {Format.Ago(l, now)}" : "not seen yet";
            if (ov == "always") return $"You marked it a game. {Cap1(seen)}.";
            if (ov == "never") return $"You marked it not a game: Paceline never treats it as one. {Cap1(seen)}.";
            string def = Str(g["never_by_default"]);
            if (!string.IsNullOrEmpty(def)) return $"Never a game by default: {def}. Mark it Always a game to change that. {Cap1(seen)}.";
            return $"{Cap1(why)}. {Cap1(seen)}.";
        }

        void DrawGames()
        {
            gameList.Children.Clear();
            var rows = (gamesData?["games"] as JsonArray)?.OfType<JsonObject>().ToList() ?? new();
            double now = Now;
            if (gamesData == null) { gameList.Children.Add(Txt("The games list shows here once Paceline has read it (paceline.exe next to the app).", Tokens.FsSm, "t2")); return; }
            if (rows.Count == 0) { gameList.Children.Add(Txt("No game seen yet. When a game runs it shows up here, and you can mark any program Always a game or Never a game.", Tokens.FsSm, "t2")); return; }
            for (int i = 0; i < rows.Count; i++) gameList.Children.Add(GameRow(rows[i], now, i == rows.Count - 1));
        }

        FrameworkElement GameRow(JsonObject g, double now, bool last)
        {
            string exe = Str(g["exe"]), ov = Str(g["override"]);
            var sp = new StackPanel { Margin = new Thickness(0, Tokens.Sp2, 0, Tokens.Sp2) };
            var top = new DockPanel();
            var name = Txt(exe, Tokens.FsMd, "t1", true); name.TextWrapping = TextWrapping.NoWrap; name.TextTrimming = TextTrimming.CharacterEllipsis;
            bool byDefault = ov == null && !string.IsNullOrEmpty(Str(g["never_by_default"]));
            var chip = Chip(ov == "always" ? "acc" : ov == "never" || byDefault ? "t2" : "cat.games", ov == "always" ? "Always a game" : ov == "never" ? "Never a game" : byDefault ? "Not a game" : "Detected");
            DockPanel.SetDock(chip, Dock.Right); top.Children.Add(chip); top.Children.Add(name);
            sp.Children.Add(top);
            var why = Txt(GameWhy(g, now), Tokens.FsSm, "t2"); why.Margin = new Thickness(0, 2, 0, Tokens.Sp2);
            sp.Children.Add(why);
            var acts = new WrapPanel();
            void Add(string label, string how)
            {
                var b = SecondaryButton(label); b.Margin = new Thickness(0, 0, Tokens.Sp2, 0);
                AutomationProperties.SetName(b, $"{label}: {exe}");
                b.Click += async (s, e) => await GameAct(exe, how);
                acts.Children.Add(b);
            }
            if (ov != "always") Add("Always a game", "always");
            if (ov != "never" && !byDefault) Add("Never a game", "never");
            if (ov == "always" || ov == "never") Add("Let Paceline decide", "auto");
            sp.Children.Add(acts);
            AutomationProperties.SetName(sp, $"{exe}: {GameWhy(g, now)}");
            if (last) return sp;
            var b2 = new Border { BorderThickness = new Thickness(0, 0, 0, 1), Child = sp };
            b2.SetResourceReference(Border.BorderBrushProperty, "c.line");
            return b2;
        }

        async Task GameAct(string exe, string how)
        {
            var r = await Task.Run(() => Rules.Run("games", how, exe));
            SayGames(r.Ok, how, exe, r.Message);
            await GamesTick(true);
        }
        internal void SayGames(bool ok, string how, string exe, string message)
        {
            gamesSay.Text = !ok ? $"Not saved: {message}. Nothing changed." : how == "always" ? $"{exe} is always a game: while it runs, your jobs are paused." : how == "never" ? $"{exe} is never a game: it never pauses your jobs." : $"Paceline decides about {exe} again.";

            gamesSay.Visibility = Visibility.Visible;
        }
    }
}
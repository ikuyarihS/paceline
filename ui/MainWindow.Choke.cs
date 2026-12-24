// "Did your PC choke today?" on the Overview: one plain answer first (how often, what Paceline did, the measured delay before
// and after), then the last times it happened, each with what Paceline did or why it did nothing. The figures are the
// engine's own (src/pressure.rs, status.choke); nothing is worked out here, so no benefit is claimed that was not measured.
using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Shapes;

namespace PacelineApp
{
    public sealed partial class MainWindow
    {
        readonly TextBlock chokeLead = Txt("", Tokens.FsLg, "t1", true), chokeDid = Txt("", Tokens.FsMd, "t1"), chokeHow = Txt("", Tokens.FsSm, "t2");
        readonly StackPanel chokeList = new(); readonly Ellipse chokeDot = new() { Width = 10, Height = 10 };
        Border chokeCard; string chokeKey = "";
        double noticeSaid;

        Border BuildChokeCard()
        {
            AutomationProperties.SetLiveSetting(chokeLead, AutomationLiveSetting.Polite);
            var head = new DockPanel { LastChildFill = true };
            chokeDot.Margin = new Thickness(0, Tokens.Sp2, Tokens.Sp2, 0); chokeDot.VerticalAlignment = VerticalAlignment.Top;
            DockPanel.SetDock(chokeDot, Dock.Left); head.Children.Add(chokeDot); head.Children.Add(chokeLead);
            chokeDid.Margin = new Thickness(0, Tokens.Sp1, 0, 0);
            chokeList.Margin = new Thickness(0, Tokens.Sp3, 0, 0);
            chokeHow.Margin = new Thickness(0, Tokens.Sp3, 0, 0);
            chokeCard = Gap(Card("Did your PC choke today?", head, chokeDid, chokeList, chokeHow));
            chokeCard.Visibility = Visibility.Collapsed;
            return chokeCard;
        }

        static string Ms(double v) => v >= 1000 ? (v / 1000).ToString("0.0", CultureInfo.InvariantCulture) + " s" : Math.Max(1, Math.Round(v)).ToString(CultureInfo.InvariantCulture) + " ms";
        static string UpFirst(string s) => string.IsNullOrEmpty(s) ? "" : char.ToUpperInvariant(s[0]) + s[1..];
        static List<string> Names(JsonNode a) => (a as JsonArray ?? new JsonArray()).Select(Str).Where(x => x != null).ToList();
        // "msedge.exe (23 processes): 12% CPU" -> "msedge.exe"; the first two by name, the rest as a number
        static string AppsOf(List<string> calmed)
        {
            var n = calmed.Select(c => c.Split(new[] { " (", ": " }, StringSplitOptions.None)[0]).Distinct(StringComparer.OrdinalIgnoreCase).ToList();
            return n.Count <= 2 ? string.Join(" and ", n) : $"{n[0]}, {n[1]} and {Format.Count(n.Count - 2, "more app")}";
        }
        static string DidWords(JsonObject e)
        {
            var c = Names(e["calmed"]); long p = (long)(Num(e["paused"]) ?? 0);
            if (c.Count == 0) return "Nothing: " + (Str(e["nothing"]) ?? "no reason was stored") + ".";
            return (Bool(e["already"]) ? "Already slowed for your game: " : "Slowed ") + AppsOf(c) + (p > 0 ? $", then paused {Format.Count(p, "of your job", "of your jobs")}" : "") + ".";
        }
        static string DelayWords(JsonObject e)
        {
            double? b = Num(e["late_before"]), a = Num(e["late_after"]);
            return b == null || a == null ? "not measured" : $"{Ms(b.Value)} to {Ms(a.Value)}";
        }

        void DrawChoke(JsonObject s, bool on, bool up, double now)
        {
            var c = s?["choke"] as JsonObject;
            // an engine from before this part, or none: no card, never a made-up "no"
            chokeCard.Visibility = c != null && on && up ? Visibility.Visible : Visibility.Collapsed;
            if (c == null) return;
            var cur = c["now"] as JsonObject; var today = c["today"] as JsonObject; var game = Names(c["for_game"]);
            var past = (c["past"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().ToList();
            string key = (cur?.ToJsonString() ?? "") + today?.ToJsonString() + string.Join("|", game) + past.Count + Str(c["on"]) + Bool(c["on"]) + Narrow + (cur == null ? 0 : Math.Floor(now / 5)) + Str(s["game"]);
            if (key == chokeKey) return;
            chokeKey = key;
            long times = (long)(Num(today?["times"]) ?? 0), acted = (long)(Num(today?["acted"]) ?? 0), none = (long)(Num(today?["nothing"]) ?? 0), already = (long)(Num(today?["already"]) ?? 0), held = (long)(Num(today?["held"]) ?? 0);
            acted = Math.Max(0, acted - held);
            double secs = Num(today?["secs"]) ?? 0; double? before = Num(today?["late_before"]), after = Num(today?["late_after"]);
            string role = cur != null ? "bad" : times > 0 ? "warn" : "acc";
            chokeDot.SetResourceReference(Shape.FillProperty, "c." + role);
            chokeLead.Text = cur != null ? $"Your PC is choking now: {Str(cur["words"])}."
                : times == 0 ? "No, nothing has choked your PC so far today." : $"Yes, {(times == 1 ? "once" : times + " times")} today, {Format.Dur(secs)} in all.";
            string did = "";
            if (!Bool(c["on"])) did = "Paceline only watches: background calming is switched off in the settings file (restraint or pressure, enabled), so it slows nothing.";
            else if (cur != null) did = DidWords(cur) + (Num(cur["ts"]) is double t0 ? $" It started {Format.Dur(Math.Max(0, now - t0))} ago." : "");
            else if (times > 0)
            {
                string N(long n) => n == 1 ? "once" : n + " times";
                var said = new List<string>();
                if (acted > 0) said.Add($"slowed background apps {N(acted)}");
                if (held > 0) said.Add($"paused your jobs {N(held)}");
                if (already > 0) said.Add($"found background apps already slowed for your game {N(already)}");
                if (none > 0) said.Add($"did nothing {N(none)}");
                did = already + held > 0 ? "Paceline " + (said.Count == 1 ? said[0] : string.Join(", ", said.Take(said.Count - 1)) + " and " + said[^1]) + "."
                    : acted == 0 ? $"Paceline did nothing{(times > 1 ? $", all {times} times" : "")}: the list says why."
                    : none == 0 ? $"Paceline slowed background apps{(times > 1 ? " each time" : "")}." : $"Paceline slowed background apps {(acted == 1 ? "once" : acted + " times")} and did nothing {(none == 1 ? "once" : none + " times")}.";
                if (acted > 0)
                    did += before == null || after == null ? " Whether it helped was not measured."
                        : after <= before * 0.8 ? $" The wait fell: a normal program waited up to {Ms(before.Value)} for its turn before, and {Ms(after.Value)} after."
                        : before < 15 && after < 15 ? $" There was little to gain: a normal program got its turn within {Ms(Math.Max(before.Value, after.Value))} before and after."
                        : $" The wait did not fall: a normal program waited up to {Ms(before.Value)} for its turn before, and {Ms(after.Value)} after.";
            }
            if (cur == null && game.Count > 0) did = (did + $" {Str(s["game"]) ?? "Your game"} runs, so {AppsOf(game)} {(game.Count == 1 ? "is" : "are")} slowed until it closes.").Trim();
            chokeDid.Text = did; chokeDid.Visibility = did.Length > 0 ? Visibility.Visible : Visibility.Collapsed;

            chokeList.Children.Clear();
            var rows = past.Take(4).ToList();
            if (rows.Count > 0)
            {
                if (!Narrow) chokeList.Children.Add(ChokeRow("When", "What choked", "What Paceline did", "Delay before and after", true));
                foreach (var e in rows)
                {
                    double ts = Num(e["ts"]) ?? 0, end = Num(e["end"]) ?? ts; var l = Format.Local(ts);
                    string when = l.ToString(now - ts < 86400 && l.Day == Format.Local(now).Day ? "HH:mm" : "ddd HH:mm", CultureInfo.CurrentCulture) + ", " + Format.Dur(Math.Max(1, end - ts));
                    chokeList.Children.Add(ChokeRow(when, UpFirst(Str(e["words"])), DidWords(e), DelayWords(e), false));
                }
            }
            chokeHow.Text = "Choking means the CPU is full or keeps programs waiting, disk requests wait, or memory ran out and is read back from disk. The delay is how late a normal program gets its turn (19 of 20 turns come sooner).";
        }
        FrameworkElement ChokeRow(string when, string what, string did, string delay, bool head)
        {
            var g = new Grid { MinHeight = 32 };
            var cells = new[] { when, what, did, delay };
            double[] w = { 0.17, 0.33, 0.33, 0.17 };
            for (int i = 0; i < 4; i++)
            {
                var t = Txt(cells[i], Tokens.FsSm, head ? "t2" : "t1", head);
                if (Narrow)
                {
                    g.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto }); Grid.SetRow(t, i);
                    if (i == 0) t.FontWeight = FontWeights.SemiBold;
                    if (i == 3) t.Text = "Delay: " + t.Text;
                }
                else
                {
                    g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(w[i], GridUnitType.Star) }); Grid.SetColumn(t, i);
                    t.Margin = new Thickness(0, Tokens.Sp1, i < 3 ? Tokens.Sp3 : 0, Tokens.Sp1);
                    if (i == 3) t.TextAlignment = TextAlignment.Right;
                    t.VerticalAlignment = VerticalAlignment.Top;
                }
                g.Children.Add(t);
            }
            var b = new Border { Child = g, BorderThickness = new Thickness(0, 0, 0, 1), Padding = Narrow ? new Thickness(0, Tokens.Sp2, 0, Tokens.Sp2) : new Thickness(0) };
            b.SetResourceReference(Border.BorderBrushProperty, "c.line");
            return b;
        }

        // the engine's one note at the start of a game with little free RAM: said once, only while it is fresh
        void SayNotice(JsonObject s)
        {
            if (s?["notice"] is not JsonObject n || Num(n["id"]) is not double id || id == noticeSaid) return;
            noticeSaid = id;
            if (Now - id < 60) Balloon($"{Str(n["title"])}. {Str(n["text"])}");
        }

        // Plugins > Memory: does a clean help on this PC (src/memory.rs CleanStudy)
        void CleanerRows(JsonObject s)
        {
            if (s?["cleaner"] is not JsonObject c) return;
            if (Str(c["result"]?["text"]) is string t) memSees.Children.Add(Row2("Does cleaning help?", t));
            memSees.Children.Add(Row2("Measurement", !Bool(c["on"]) ? "Off (settings file: pressure, measure_cleaner)."
                : Bool(c["measuring"]) ? "Running now: RAM is over 80% full, so one clean in ten is left out at random to compare." : "Waits until RAM is over 80% full. Then one clean in ten is left out to compare."));
        }
    }
}

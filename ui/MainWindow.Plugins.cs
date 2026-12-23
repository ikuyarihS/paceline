// The Plugins page: one card per plugin (on/off, what it sees now, what it costs, what it changes and how that is undone)
// and the bus's signals live. Data: the hub's own bus (Bus.Instance.Snapshot()), never the engine's HTTP view, so the
// page works while the engine is stopped. Render mode reads ui/fixtures/bus.json instead.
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

namespace PacelineApp
{
    public sealed partial class MainWindow
    {
        sealed class PlugCard { public PluginInfo P; public ToggleButton Sw; public ContentControl Tag; public StackPanel Sees; public TextBlock Cost; }
        readonly List<PlugCard> plugCards = new();
        readonly StackPanel sigList = new();
        readonly TextBlock plugSub = Txt("", Tokens.FsSm, "t2");

        FrameworkElement BuildPluginsPage()
        {
            var page = new StackPanel();
            plugSub.Margin = new Thickness(0, -Tokens.Sp2, 0, Tokens.Sp3);
            var intro = Card("Plugins", plugSub);
            intro.Margin = new Thickness(0, 0, 0, Tokens.Sp4);
            page.Children.Add(intro);
            foreach (var p in Plugins.All)
            {
                var c = new PlugCard { P = p, Sw = Switch(p.Title), Tag = new ContentControl { VerticalAlignment = VerticalAlignment.Center }, Sees = new StackPanel(), Cost = Txt("", Tokens.FsSm, "t2") };
                c.Sw.IsChecked = Plugins.IsOn(p);
                c.Sw.Click += async (s, e) => await SetPlugin(c, c.Sw.IsChecked == true);
                var head = new Grid();
                head.ColumnDefinitions.Add(new ColumnDefinition()); head.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
                var title = new StackPanel { Orientation = Orientation.Horizontal };
                var name = Txt(p.Title, Tokens.FsMd, "t1", true); name.TextWrapping = TextWrapping.NoWrap; name.Margin = new Thickness(0, 0, Tokens.Sp3, 0); name.VerticalAlignment = VerticalAlignment.Center;
                AutomationProperties.SetHeadingLevel(name, AutomationHeadingLevel.Level2);
                title.Children.Add(name); title.Children.Add(c.Tag);
                head.Children.Add(title); Grid.SetColumn(c.Sw, 1); head.Children.Add(c.Sw);
                var desc = Txt(p.Description, Tokens.FsSm, "t2"); desc.Margin = new Thickness(0, Tokens.Sp1, 0, Tokens.Sp3);
                var seesHead = Txt("Sees now", Tokens.FsSm, "t2", true); seesHead.Margin = new Thickness(0, 0, 0, Tokens.Sp1);
                c.Sees.Margin = new Thickness(0, 0, 0, Tokens.Sp3);
                var changes = Txt("", Tokens.FsSm, "t2"); Act(changes, "Changes:", p.Changes + ".");
                var undo = Txt("", Tokens.FsSm, "t2"); Act(undo, "Undo:", p.Undo + "."); undo.Margin = new Thickness(0, Tokens.Sp1, 0, Tokens.Sp2);
                var card = Card(null, head, desc, seesHead, c.Sees, c.Cost, changes, undo);
                card.Margin = new Thickness(0, 0, 0, Tokens.Sp4);
                c.Cost.Margin = new Thickness(0, 0, 0, Tokens.Sp2);
                plugCards.Add(c); page.Children.Add(card);
            }
            if (Plugins.All.Count == 0) page.Children.Add(Card(null, Txt("No plugin manifests in the plugins folder next to PacelineApp.exe.", Tokens.FsMd, "t2")));
            page.Children.Add(BuildMemoryCard());
            var sig = Card("Signals on the bus, live", sigList);
            page.Children.Add(sig);
            return page;
        }

        async Task SetPlugin(PlugCard c, bool on)
        {
            c.Sw.IsEnabled = false;
            // the Process plugin is the engine: its switch is the Paceline on/off switch too (PacelineSwitch.cs)
            string why = null;
            await Task.Run(() => { try { if (c.P.Kind == "engine") PacelineSwitch.Save(on); why = Plugins.SetOn(c.P, on); } catch (Exception ex) { why = ex.Message; } });
            if (why != null) Say($"Could not turn {c.P.Title} {(on ? "on" : "off")}: {why.TrimEnd('.')}.");
            else Say(on ? c.P.Title + " turned on." : c.P.Title + " turned off" + (c.P.Kind == "engine" ? ": its changes are undone." : "."));
            c.Sw.IsEnabled = true;
        }

        // one plugin's own signals, in words: "CPU temperature" "83 C"
        static (string, string) SignalText(string name, JsonNode v)
        {
            string num(string f) => v is JsonValue jv && jv.TryGetValue<double>(out var d) ? d.ToString(f, CultureInfo.InvariantCulture) : "-";
            string yes(string y, string n) => v is JsonValue jv && jv.TryGetValue<bool>(out var b) ? (b ? y : n) : "-";
            switch (name)
            {
                case "temps.cpu": return ("CPU temperature", v == null ? "Not known" : num("0") + " C");
                case "temps.gpu": return ("GPU temperature", v == null ? "Not known" : num("0") + " C");
                case "fans.profile": return ("Fan profile", (string)v ?? "Not known");
                case "fans.speeds":
                    var sp = (v as JsonObject)?.Select(kv => kv.Key + " " + (kv.Value is JsonValue x && x.TryGetValue<double>(out var r) ? r.ToString("0", CultureInfo.InvariantCulture) : "-") + " rpm").ToList();
                    return ("Fan speeds", sp == null || sp.Count == 0 ? "None reported" : string.Join(", ", sp));
                case "fans.warnings":
                    var w = (v as JsonArray)?.OfType<JsonObject>().Select(x => (string)x["message"]).Where(x => x != null).ToList();
                    return ("Fan app warnings", w == null || w.Count == 0 ? "None" : (w.Count == 1 ? w[0] : $"{w.Count}: {w[0]}"));
                case "fans.app_running": return ("Fan app", yes("Running", "Not seen in the last 2 minutes"));
                case "fans.control": return ("Fan speed set by", FanControl(v) ?? "Not known");
                case "game.active": return ("Game in front", (string)v ?? "None");
                case "load": return ("PC load", num("0") + "%");
                case "recording.active": return ("Recording", yes("Yes", "No"));
                case "recording.write_kbps": return ("Writing to disk", v == null ? "-" : num("0") + " KB/s");
                case "recbox.running": return ("RecBox", yes("Running", "Not running"));
                case "recording.pid": return (null, null);
                default: return (name, v?.ToJsonString() ?? "-");
            }
        }

        // who runs the fan, in one plain sentence; null when the fan app left no log
        internal static string FanControl(JsonNode v)
        {
            if (v is not JsonObject o) return null;
            if ((string)o["by"] == "firmware") return "The firmware: the fan app sets no fan speed here, so the PC runs the fan itself.";
            string rpm = o["rpm"] is JsonValue r && r.TryGetValue<double>(out var x) ? x.ToString("0", CultureInfo.InvariantCulture) + " rpm" : "a speed";
            return o["pinned"] is JsonValue p && p.TryGetValue<bool>(out var pin) && pin ? $"The fan app: pinned at {rpm}." : $"The fan app: {rpm} now.";
        }

        internal void RefreshPlugins(JsonObject snap, bool engineUp)
        {
            RefreshMemory();
            var sigs = snap?["signals"] as JsonObject ?? new JsonObject();
            var plugs = snap?["plugins"] as JsonObject ?? new JsonObject();
            int running = 0;
            foreach (var c in plugCards)
            {
                bool on = Plugins.IsOn(c.P);
                var me = plugs[c.P.Name] as JsonObject;
                double age = me?["age_s"] is JsonValue a && a.TryGetValue<double>(out var ad) ? ad : double.MaxValue;
                bool live = age < 15;
                if (live) running++;
                c.Sw.IsChecked = on;
                c.Tag.Content = !on ? StateTag("watch", "Off") : live ? StateTag("acc", "Running") : c.P.Kind == "engine" && engineUp ? StateTag("warn", "Running, not on the bus") : StateTag("warn", "Not responding");
                c.Sees.Children.Clear();
                foreach (var key in c.P.Publishes)
                {
                    var s = sigs[key] as JsonObject;
                    if (s == null || (string)s["from"] != c.P.Name) continue;
                    var (label, text) = SignalText(key, s["value"]);
                    if (label == null) continue;
                    c.Sees.Children.Add(Row2(label, text));
                }
                if (c.Sees.Children.Count == 0) c.Sees.Children.Add(Txt(on ? "Nothing yet." : "Nothing: it is off.", Tokens.FsSm, "t2"));
                c.Cost.Text = live && me != null
                    ? $"Costs {Num(me["cpu_pct"])?.ToString("0.00", CultureInfo.InvariantCulture) ?? "-"}% CPU and {Num(me["ram_mb"])?.ToString("0", CultureInfo.InvariantCulture) ?? "-"} MB of memory."
                    : "Costs nothing while it is not running.";
            }
            plugSub.Text = $"Each plugin is its own program. {running} of {Format.Count(plugCards.Count, "plugin")} running. They only publish and read signals on Paceline's bus (127.0.0.1:{(Bus.Instance.Running ? Bus.Instance.Port : Bus.ReadPort())}); none calls another, and each works alone.";
            sigList.Children.Clear();
            foreach (var kv in sigs.OrderBy(k => k.Key, StringComparer.Ordinal))
            {
                var s = kv.Value as JsonObject;
                var (label, text) = SignalText(kv.Key, s?["value"]);
                if (label == null) continue;
                double age = Num(s?["age_s"]) ?? 0;
                var sp = new StackPanel { Margin = new Thickness(0, 0, 0, Tokens.Sp2) };
                var l1 = Txt("", Tokens.FsMd, "t1"); Act(l1, label, text);
                var l2 = Txt($"{kv.Key} from {(string)s?["from"] ?? "?"}, {Format.Dur(age)} ago", Tokens.FsSm, "t3");
                sp.Children.Add(l1); sp.Children.Add(l2);
                sigList.Children.Add(sp);
            }
            if (sigList.Children.Count == 0) sigList.Children.Add(Txt("No signal yet: plugins publish within a few seconds of starting.", Tokens.FsSm, "t2"));
        }

        static FrameworkElement Row2(string k, string v)
        {
            var g = new Grid { Margin = new Thickness(0, 0, 0, Tokens.Sp1) };
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(140) }); g.ColumnDefinitions.Add(new ColumnDefinition());
            var a = Txt(k, Tokens.FsSm, "t2"); var b = Txt(v, Tokens.FsSm, "t1");
            Grid.SetColumn(b, 1); g.Children.Add(a); g.Children.Add(b);
            return g;
        }
    }
}
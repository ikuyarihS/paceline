// The signal bus the hub runs on 127.0.0.1:<bus.port> (data/config.json "bus", default 47611; src/config.rs BusCfg).
// Plugins only publish their signals and read everyone's; they never call each other (src/bus.rs is the client).
//   POST /publish  {"plugin","pid","signals":{name:value},"cost":{"cpu_pct","ram_mb"}}   needs the X-Paceline header
//   GET  /signals  {"signals":{name:{"value","from","age_s"}},"plugins":{name:{"pid","cpu_pct","ram_mb","age_s"}}}
// Host must be 127.0.0.1 or localhost (the engine view's DNS-rebinding guard, src/web.rs host_ok).
using System;
using System.Collections.Generic;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Text.Json.Nodes;
using System.Threading;

namespace PacelineApp
{
    internal sealed class Bus
    {
        public static readonly Bus Instance = new();
        public const int DefaultPort = 47611;
        readonly object gate = new();
        readonly Dictionary<string, (JsonNode value, string from, DateTime at)> signals = new();
        readonly Dictionary<string, (int pid, double cpu, double ram, DateTime at)> plugins = new();
        TcpListener listener;
        public int Port { get; private set; }
        public string Error { get; private set; }
        public bool Running => listener != null;

        public static int ReadPort()
        {
            try
            {
                var p = Path.Combine(Engine.Root, "data", "config.json");
                if (File.Exists(p) && JsonNode.Parse(File.ReadAllText(p))?["bus"]?["port"] is JsonValue v && v.TryGetValue<int>(out int port) && port >= 1024 && port <= 65535) return port;
            }
            catch { }
            return DefaultPort;
        }

        public void Start(int port)
        {
            try
            {
                var l = new TcpListener(IPAddress.Loopback, port);
                l.Start();
                listener = l; Port = port;
                new Thread(Accept) { IsBackground = true, Name = "bus" }.Start();
            }
            catch (Exception ex) { Error = ex.Message; }
        }

        void Accept()
        {
            while (true)
            {
                TcpClient c;
                try { c = listener.AcceptTcpClient(); } catch { return; }
                ThreadPool.QueueUserWorkItem(_ => Serve(c));
            }
        }

        void Serve(TcpClient c)
        {
            using (c)
            {
                try
                {
                    c.ReceiveTimeout = 2000; c.SendTimeout = 2000;
                    var s = c.GetStream();
                    var buf = new MemoryStream(); var one = new byte[4096]; int headEnd = -1;
                    while (headEnd < 0 && buf.Length < 65536)
                    {
                        int n = s.Read(one, 0, one.Length); if (n <= 0) break;
                        buf.Write(one, 0, n); headEnd = IndexOf(buf.GetBuffer(), (int)buf.Length, "\r\n\r\n");
                    }
                    if (headEnd < 0) return;
                    var head = Encoding.ASCII.GetString(buf.GetBuffer(), 0, headEnd).Split("\r\n");
                    var first = head[0].Split(' ');
                    string method = first.Length > 0 ? first[0] : "", path = first.Length > 1 ? first[1] : "";
                    bool hostOk = false, token = false; int len = 0;
                    foreach (var h in head)
                    {
                        int i = h.IndexOf(':'); if (i < 0) continue;
                        string k = h.Substring(0, i).Trim().ToLowerInvariant(), v = h.Substring(i + 1).Trim();
                        if (k == "host") { var name = v.Contains(':') ? v.Substring(0, v.LastIndexOf(':')) : v; hostOk = name == "127.0.0.1" || name.Equals("localhost", StringComparison.OrdinalIgnoreCase); }
                        else if (k == "x-paceline") token = true;
                        else if (k == "content-length") int.TryParse(v, out len);
                    }
                    len = Math.Min(len, 1 << 20);
                    while (buf.Length - (headEnd + 4) < len) { int n = s.Read(one, 0, one.Length); if (n <= 0) break; buf.Write(one, 0, n); }
                    string body = Encoding.UTF8.GetString(buf.GetBuffer(), headEnd + 4, (int)Math.Min(len, buf.Length - headEnd - 4));
                    var (code, reply) = Route(method, path, hostOk, token, body);
                    var bytes = Encoding.UTF8.GetBytes(reply);
                    var resp = Encoding.ASCII.GetBytes($"HTTP/1.1 {code} {(code == 200 ? "OK" : "Error")}\r\nContent-Type: application/json\r\nContent-Length: {bytes.Length}\r\nConnection: close\r\n\r\n");
                    s.Write(resp, 0, resp.Length); s.Write(bytes, 0, bytes.Length);
                }
                catch { }
            }
        }

        static int IndexOf(byte[] b, int n, string pat)
        {
            for (int i = 0; i + pat.Length <= n; i++) { int k = 0; while (k < pat.Length && b[i + k] == pat[k]) k++; if (k == pat.Length) return i; }
            return -1;
        }

        internal (int, string) Route(string method, string path, bool hostOk, bool token, string body)
        {
            if (!hostOk) return (403, "{\"error\":\"forbidden host\"}");
            if (method == "GET" && path == "/signals") return (200, Snapshot().ToJsonString());
            if (method == "POST" && path == "/publish")
            {
                if (!token) return (403, "{\"error\":\"missing X-Paceline header\"}");
                try { Publish(JsonNode.Parse(body) as JsonObject); return (200, "{\"ok\":true}"); }
                catch (Exception ex) { return (400, new JsonObject { ["error"] = ex.Message }.ToJsonString()); }
            }
            return (404, "{\"error\":\"not found\"}");
        }

        public void Publish(JsonObject o)
        {
            string from = (string)o?["plugin"] ?? throw new ArgumentException("no plugin name");
            var now = DateTime.UtcNow;
            lock (gate)
            {
                if (o["signals"] is JsonObject sig) foreach (var kv in sig) signals[kv.Key] = (kv.Value?.DeepClone(), from, now);
                double cpu = o["cost"]?["cpu_pct"] is JsonValue c && c.TryGetValue<double>(out var cv) ? cv : 0, ram = o["cost"]?["ram_mb"] is JsonValue r && r.TryGetValue<double>(out var rv) ? rv : 0;
                int pid = o["pid"] is JsonValue p && p.TryGetValue<int>(out var pv) ? pv : 0;
                plugins[from] = (pid, cpu, ram, now);
            }
        }

        public JsonObject Snapshot()
        {
            var now = DateTime.UtcNow; var s = new JsonObject(); var p = new JsonObject();
            lock (gate)
            {
                foreach (var kv in signals) s[kv.Key] = new JsonObject { ["value"] = kv.Value.value?.DeepClone(), ["from"] = kv.Value.from, ["age_s"] = Math.Round((now - kv.Value.at).TotalSeconds, 1) };
                foreach (var kv in plugins) p[kv.Key] = new JsonObject { ["pid"] = kv.Value.pid, ["cpu_pct"] = kv.Value.cpu, ["ram_mb"] = kv.Value.ram, ["age_s"] = Math.Round((now - kv.Value.at).TotalSeconds, 1) };
            }
            return new JsonObject { ["signals"] = s, ["plugins"] = p };
        }
    }
}
// svc-c.ps1이 쓰는 측정기. 여러 종류의 패킷을 쉬지 않고 보내고, 차단표가 있는지와 화면이 볼 상태를 기록한다.
// 모든 시각은 게스트의 QPC(Stopwatch)다. 기록 한 줄: 종류, 시작, 끝, 내용(탭으로 나눔)
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.IO.Pipes;
using System.Net;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Security.Principal;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;

public class Reply { public volatile string Text; }

public static class Probe {
    [DllImport("fwpuclnt.dll")] static extern uint FwpmEngineOpen0(IntPtr server, uint service, IntPtr identity, IntPtr session, out IntPtr engine);
    [DllImport("fwpuclnt.dll")] static extern uint FwpmSubLayerGetByKey0(IntPtr engine, ref Guid key, out IntPtr layer);
    [DllImport("fwpuclnt.dll")] static extern void FwpmFreeMemory0(ref IntPtr memory);
    static readonly List<string> lines = new List<string>();
    static volatile bool stop;
    public static volatile string State = "", Reason = "";
    public static long Now { get { return Stopwatch.GetTimestamp(); } }

    public static void Log(string kind, long start, long end, string text) {
        lock (lines) lines.Add(kind + "\t" + start + "\t" + end + "\t" + text);
    }
    public static void Mark(string text) { Log("mark", Now, Now, text); }
    static readonly object file = new object();
    public static void Flush(string path) {
        lock (file) {
            string[] copy;
            lock (lines) { copy = lines.ToArray(); lines.Clear(); }
            File.AppendAllLines(path, copy);
        }
    }
    static void Run(ThreadPriority priority, int pause, Action work) {
        Thread thread = new Thread(delegate() { while (!stop) { work(); Thread.Sleep(pause); } });
        thread.IsBackground = true; thread.Priority = priority; thread.Start();
    }
    static void Timed(string kind, Func<string> work) {
        long start = Now; string result;
        try { result = work(); } catch { result = "실패"; }
        Log(kind, start, Now, result);
    }

    // 패킷 안에 보낸 때를 넣는다. 캡처에 남으면 언제 보낸 것인지 바로 안다
    static void Stamped(string address, int port, int pause) {
        IPEndPoint target = new IPEndPoint(IPAddress.Parse(address), port);
        Socket socket = new Socket(target.AddressFamily, SocketType.Dgram, ProtocolType.Udp);
        int sent = 0, failed = 0; long begin = Now;
        Run(ThreadPriority.Normal, pause, delegate() {
            try { socket.SendTo(BitConverter.GetBytes(Now), target); sent++; } catch { failed++; }
            if (sent + failed >= 25) { Log("udp", begin, Now, address + " 보냄 " + sent + " 거부 " + failed); sent = failed = 0; begin = Now; }
        });
    }
    static string Http(string home) {
        using (Socket socket = new Socket(AddressFamily.InterNetwork, SocketType.Stream, ProtocolType.Tcp)) {
            socket.SendTimeout = socket.ReceiveTimeout = 1000;
            IAsyncResult connecting = socket.BeginConnect(IPAddress.Parse("1.1.1.1"), 80, null, null);
            if (!connecting.AsyncWaitHandle.WaitOne(1000)) return "실패";
            socket.EndConnect(connecting);
            socket.Send(Encoding.ASCII.GetBytes("GET / HTTP/1.1\r\nHost: 1.1.1.1\r\nConnection: close\r\n\r\n"));
            StringBuilder text = new StringBuilder(); byte[] buffer = new byte[4096]; int count;
            while ((count = socket.Receive(buffer)) > 0) text.Append(Encoding.ASCII.GetString(buffer, 0, count));
            return text.Length == 0 ? "실패" : text.ToString().Contains(home) ? "터널" : "밖";
        }
    }
    static string Dns() {
        byte[] query = new byte[] { 0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 7, 101, 120, 97, 109, 112, 108, 101, 3, 99, 111, 109, 0, 0, 1, 0, 1 };
        using (Socket socket = new Socket(AddressFamily.InterNetwork, SocketType.Dgram, ProtocolType.Udp)) {
            socket.ReceiveTimeout = 700;
            socket.SendTo(query, new IPEndPoint(IPAddress.Parse("1.1.1.1"), 53));
            byte[] buffer = new byte[1500];
            int count = socket.Receive(buffer);
            return BitConverter.ToString(buffer, 0, count).Contains("C0-00-02-50") ? "터널" : "밖";   // 집 쪽 DNS만 192.0.2.80이라고 답한다
        }
    }
    static string Tcp6() {
        using (Socket socket = new Socket(AddressFamily.InterNetworkV6, SocketType.Stream, ProtocolType.Tcp)) {
            IAsyncResult connecting = socket.BeginConnect(IPAddress.Parse("2606:4700:4700::1111"), 80, null, null);
            if (!connecting.AsyncWaitHandle.WaitOne(300)) return "실패";
            socket.EndConnect(connecting);
            return "밖";
        }
    }

    static string Exchange(string request) {
        using (NamedPipeClientStream pipe = new NamedPipeClientStream(".", "HomeVPN", PipeDirection.InOut, PipeOptions.None, TokenImpersonationLevel.Anonymous)) {
            pipe.Connect(3000);
            byte[] bytes = Encoding.UTF8.GetBytes(request + "\n");
            pipe.Write(bytes, 0, bytes.Length);
            return new StreamReader(pipe, Encoding.UTF8).ReadLine();
        }
    }
    public static Reply Send(string request) {
        Reply reply = new Reply(); long start = Now;
        Log("request", start, start, request);
        Thread thread = new Thread(delegate() {
            string text;
            try { text = Exchange(request); } catch (Exception error) { text = "예외 " + error.GetType().Name; }
            Log("reply", start, Now, text); reply.Text = text ?? "빈 응답";
        });
        thread.IsBackground = true; thread.Start();
        return reply;
    }

    public static void Start(string home, string log) {
        // 게스트가 도중에 죽어도 그때까지의 기록이 남게 한다
        Run(ThreadPriority.AboveNormal, 2000, delegate() { Flush(log); });
        Stamped("1.1.1.1", 9, 15);
        Stamped("10.0.2.2", 9, 40);              // 같은 서브넷
        Stamped("2606:4700:4700::1111", 9, 40);
        Run(ThreadPriority.Normal, 20, delegate() { Timed("http", delegate() { return Http(home); }); });
        Run(ThreadPriority.Normal, 20, delegate() { Timed("dns", Dns); });
        Run(ThreadPriority.Normal, 100, delegate() { Timed("tcp6", Tcp6); });
        Ping ping = new Ping();
        Run(ThreadPriority.Normal, 20, delegate() { Timed("ping", delegate() { return ping.Send("1.1.1.1", 700).Status == IPStatus.Success ? "됨" : "실패"; }); });

        // 차단표는 한 트랜잭션으로 걸리고 지워지므로 sublayer의 있고 없음이 곧 차단표의 있고 없음이다.
        // 바뀐 때는 "앞에서 확인을 시작한 때 ~ 이번 확인이 끝난 때" 사이로만 안다. 그 폭을 그대로 남긴다
        IntPtr engine; Guid key = new Guid("2b8bd9e1-d16d-4636-a0f6-b6087a93ff8a");
        FwpmEngineOpen0(IntPtr.Zero, uint.MaxValue, IntPtr.Zero, IntPtr.Zero, out engine);
        int present = -1; long before = Now;
        Run(ThreadPriority.Highest, 5, delegate() {
            long start = Now; IntPtr layer = IntPtr.Zero;
            uint code = FwpmSubLayerGetByKey0(engine, ref key, out layer);
            int found = code == 0 ? 1 : code == 0x80320007 ? 0 : 2;
            if (found == 1) FwpmFreeMemory0(ref layer);
            if (found != present) { Log("block", before, Now, found == 1 ? "있음" : found == 0 ? "없음" : "모름 " + code.ToString("x")); present = found; }
            before = start;
        });
        Run(ThreadPriority.AboveNormal, 250, delegate() {
            long start = Now; string text;
            try {
                string reply = Exchange("{\"command\":\"status\"}");
                Match pending = Regex.Match(reply, "\"pending\":\\{\"command\":\"(\\w+)\"");
                text = pending.Success ? "pending:" + pending.Groups[1].Value
                    : Regex.Match(reply, "\"state\":\"(\\w+)\"").Groups[1].Value + "/" + Regex.Match(reply, "\"killswitch_active\":(\\w+)").Groups[1].Value;
                Reason = Regex.Match(reply, "\"error\":\"([^\"]*)\"").Groups[1].Value;
            } catch (Exception error) { text = "예외 " + error.GetType().Name; }
            if (text != State) { Log("state", start, Now, text); if (Reason != "") Log("reason", start, Now, Reason); }
            State = text;
        });
    }
    public static void Stop() { stop = true; Thread.Sleep(1500); }
}

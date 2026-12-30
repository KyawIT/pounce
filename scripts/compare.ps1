# Compares Pounce with Windows Search on this PC. Results are in docs/PERFORMANCE.md.
#   -What index   asks both indexes the same questions, without any window
#   -What fresh   how long until a new file is found
#   -What screen  experimental: types into both windows and watches the screen. Leave mouse and keyboard alone meanwhile.
#   -What memory  what the running programs hold
# Prints times and counts only, no file names. Makes files of its own in the public documents and removes them.
param([ValidateSet('index', 'fresh', 'screen', 'memory')][string]$What = 'index', [int]$Rounds = 3)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -ReferencedAssemblies System.Drawing, System.Data, System.Core -TypeDefinition @'
using System; using System.Collections.Generic; using System.Data.OleDb; using System.Diagnostics; using System.Drawing;
using System.IO; using System.IO.Pipes; using System.Runtime.InteropServices; using System.Security.Principal; using System.Text; using System.Threading;

public static class Ask {
    static NamedPipeClientStream pipe;
    static OleDbConnection db;
    public static int Pounce(string q) {
        if (pipe == null) { pipe = new NamedPipeClientStream(".", "pounce-index", PipeDirection.InOut, PipeOptions.None, TokenImpersonationLevel.Identification); pipe.Connect(2000); }
        byte[] text = Encoding.UTF8.GetBytes(q), all = new byte[6 + text.Length];
        BitConverter.GetBytes(2 + text.Length).CopyTo(all, 0); BitConverter.GetBytes((ushort)20).CopyTo(all, 4); text.CopyTo(all, 6);
        pipe.Write(all, 0, all.Length);
        byte[] r = Read(BitConverter.ToInt32(Read(4), 0));
        int n = 0;
        for (int at = 5; at < r.Length; n++) { int len = BitConverter.ToInt32(r, at + 1); Encoding.UTF8.GetString(r, at + 5, len); at += 5 + len; }
        return n;
    }
    static byte[] Read(int n) { var b = new byte[n]; for (int at = 0; at < n;) { int got = pipe.Read(b, at, n - at); if (got == 0) throw new IOException("The index service has gone."); at += got; } return b; }
    // anywhere: also in the middle of a word, as Pounce does; otherwise only where a word begins, which Windows has an index for
    public static int Windows(string q, bool anywhere) {
        if (db == null) { db = new OleDbConnection("Provider=Search.CollatorDSO;Extended Properties='Application=Windows';"); db.Open(); }
        string test = anywhere ? "System.FileName LIKE '%" + q + "%'" : "CONTAINS(System.FileName, '\"" + q + "*\"')";
        int n = 0;
        using (var c = new OleDbCommand("SELECT TOP 20 System.ItemPathDisplay FROM SystemIndex WHERE " + test, db)) using (var r = c.ExecuteReader()) while (r.Read()) { r.GetValue(0); n++; }
        return n;
    }
    public static double Until(Func<int> ask, Stopwatch t, int most) { while (t.ElapsedMilliseconds < most) { if (ask() > 0) return t.Elapsed.TotalMilliseconds; Thread.Sleep(5); } return -1; }
    public static double[] Fresh(string file, string name, int most) {
        Pounce("e"); Windows("e", false);
        double a = 0, b = 0;
        File.WriteAllText(file, "test"); var t = Stopwatch.StartNew();
        var one = new Thread(() => a = Until(() => Pounce(name), t, most)); var two = new Thread(() => b = Until(() => Windows(name, false), t, most));
        one.Start(); two.Start(); one.Join(); two.Join();
        return new[] { a, b };
    }
}

public static class Screen1 {
    [StructLayout(LayoutKind.Explicit, Size = 40)] struct Input { [FieldOffset(0)] public uint type; [FieldOffset(8)] public ushort key; [FieldOffset(10)] public ushort scan; [FieldOffset(12)] public uint flags; }
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] static extern uint SendInput(uint n, Input[] i, int size);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr w, out uint p);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr w, int what, out Rect r, int size);
    [DllImport("user32.dll")] static extern bool SetProcessDPIAware();
    static Screen1() { SetProcessDPIAware(); }
    static void Send(ushort key, ushort scan, uint flags) { if (SendInput(1, new[] { new Input { type = 1, key = key, scan = scan, flags = flags } }, 40) != 1) throw new Exception("Windows does not accept keys now."); }
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr w);
    // Windows lets a program come to the front only if it had the last input; an empty mouse movement is one
    public static bool ToFront(IntPtr w) { SendInput(1, new Input[1], 40); SetForegroundWindow(w); Thread.Sleep(250); return GetForegroundWindow() == w; }
    public static void Key(ushort k) { Send(k, 0, 0); Send(k, 0, 2); }
    public static void With(ushort held, ushort k) { Send(held, 0, 0); Key(k); Send(held, 0, 2); }
    public static void Type(char c) { Send(0, c, 4); Send(0, c, 6); }
    public static string Front() { uint p; GetWindowThreadProcessId(GetForegroundWindow(), out p); try { return Process.GetProcessById((int)p).ProcessName; } catch { return ""; } }
    public static Rectangle Place() { Rect r; DwmGetWindowAttribute(GetForegroundWindow(), 9, out r, 16); return Rectangle.FromLTRB(r.Left, r.Top, r.Right, r.Bottom); }
    public static Bitmap Shot(Rectangle at) { var b = new Bitmap(at.Width, at.Height, System.Drawing.Imaging.PixelFormat.Format32bppRgb); using (var g = Graphics.FromImage(b)) g.CopyFromScreen(at.Location, Point.Empty, at.Size); return b; }
    static byte[] Few(Rectangle at) {
        using (var b = Shot(at)) {
            var d = b.LockBits(new Rectangle(0, 0, b.Width, b.Height), System.Drawing.Imaging.ImageLockMode.ReadOnly, b.PixelFormat);
            var line = new byte[d.Stride]; var few = new byte[(b.Width / 4) * (b.Height / 4)]; int i = 0;
            for (int y = 0; y + 4 <= b.Height; y += 4) { Marshal.Copy(d.Scan0 + y * d.Stride, line, 0, d.Stride); for (int x = 0; x + 4 <= b.Width; x += 4) few[i++] = line[4 * x + 1]; }
            b.UnlockBits(d); return few;
        }
    }
    // how many of the points looked at; the caret and the typed letter are fewer than MOVED
    const int MOVED = 40;
    static int Differs(byte[] a, byte[] b) { int n = 0; for (int i = 0; i < a.Length; i++) if (Math.Abs(a[i] - b[i]) > 6) n++; return n; }
    // Types a letter; ms until the results begin to change, until they stay as they are, and between two looks at the screen
    public static double[] Watch(Rectangle at, char c, int ms) {
        var before = Few(at); var times = new List<double>(); var seen = new List<byte[]>();
        var t = Stopwatch.StartNew(); Type(c);
        while (t.ElapsedMilliseconds < ms) { seen.Add(Few(at)); times.Add(t.Elapsed.TotalMilliseconds); }
        double first = -1, last = -1; var end = seen[seen.Count - 1];
        for (int i = 0; i < seen.Count && first < 0; i++) if (Differs(seen[i], before) > MOVED) first = times[i];
        for (int i = seen.Count - 1; i >= 0 && Differs(seen[i], end) <= MOVED; i--) last = times[i];
        return new[] { first, last, ms / (double)seen.Count };
    }
}
'@

function Show-Times([string]$Name, [double[]]$Times) {
    $s = @($Times | Sort-Object)
    if (-not $s) { return "$Name  nothing measured" }
    $at = { param($p) $s[[int][math]::Round(($s.Count - 1) * $p)] }
    '{0,-34} n={1,-4} median {2,8:n1} ms   95% {3,8:n1} ms   slowest {4,8:n1} ms' -f $Name, $s.Count, (& $at 0.5), (& $at 0.95), $s[-1]
}

$folder = "$env:PUBLIC\Documents\Pounce comparison"
switch ($What) {
    'index' {
        $typed = 'chrome', 'windows', 'settings', 'report', 'readme', 'config', 'notepad', 'setup', 'photo', 'zzqxnotfound'
        $asked = foreach ($t in $typed) { 1..$t.Length | ForEach-Object { $t.Substring(0, $_) } }
        [void][Ask]::Pounce('a'); [void][Ask]::Windows('a', $false); [void][Ask]::Windows('a', $true)
        $times = @{ p = @(); w = @(); a = @() }
        foreach ($round in 1..$Rounds) {
            foreach ($q in $asked) {
                $t = [Diagnostics.Stopwatch]::StartNew(); [void][Ask]::Pounce($q); $times.p += $t.Elapsed.TotalMilliseconds
                $t.Restart(); [void][Ask]::Windows($q, $false); $times.w += $t.Elapsed.TotalMilliseconds
                if ($round -eq 1) { $t.Restart(); [void][Ask]::Windows($q, $true); $times.a += $t.Elapsed.TotalMilliseconds }
            }
        }
        Show-Times 'Pounce, anywhere in the name' $times.p
        Show-Times 'Windows Search, start of a word' $times.w
        Show-Times 'Windows Search, anywhere' $times.a
    }
    'fresh' {
        New-Item -ItemType Directory -Force $folder | Out-Null
        try {
            $p = @(); $w = @(); $late = 0
            foreach ($i in 1..$Rounds) {
                $name = 'quorvexa' + [guid]::NewGuid().ToString('n').Substring(0, 8)
                $r = [Ask]::Fresh("$folder\$name.txt", $name, 20000)
                $p += $r[0]; if ($r[1] -lt 0) { $late++ } else { $w += $r[1] }
                Start-Sleep -Milliseconds 500
            }
            Show-Times 'Pounce finds a new file after' $p
            Show-Times 'Windows Search after' $w
            "Windows Search, not within 20 s: $late"
        } finally { Remove-Item -Recurse -Force $folder }
    }
    'screen' {
        New-Item -ItemType Directory -Force $folder | Out-Null
        $back = New-Object Windows.Forms.Form -Property @{ TopMost = $true; FormBorderStyle = 'None'; StartPosition = 'Manual'; BackColor = 'DimGray'; ShowInTaskbar = $false; Bounds = [Windows.Forms.Screen]::PrimaryScreen.WorkingArea }
        try {
            'a', 'b', 'c', 'd' | ForEach-Object { Set-Content "$folder\quorvexa$_.txt" 'test' }
            Start-Sleep 5
            if ([Ask]::Windows('quorvexa', $false) -lt 4) { Start-Sleep 15 }
            "in the index: Pounce $([Ask]::Pounce('quorvexa')), Windows Search $([Ask]::Windows('quorvexa', $false))"
            $back.Show(); [Windows.Forms.Application]::DoEvents()
            $times = @{ pounce = @(); SearchHost = @() }; $skipped = 0; $look = @()
            foreach ($who in 'pounce', 'SearchHost') {
                foreach ($round in 0..$Rounds) {
                    if (-not ([Screen1]::ToFront($back.Handle) -or [Screen1]::ToFront($back.Handle))) { $skipped++; continue }; [Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 300
                    if ($who -eq 'pounce') { [Screen1]::Key(0x11); Start-Sleep -Milliseconds 80; [Screen1]::Key(0x11) } else { [Screen1]::With(0x5B, 0x53) }
                    $t = [Diagnostics.Stopwatch]::StartNew()
                    while ([Screen1]::Front() -ne $who -and $t.ElapsedMilliseconds -lt 3000) { Start-Sleep -Milliseconds 20 }
                    Start-Sleep -Milliseconds 700
                    foreach ($c in 'quorvexa'.ToCharArray()) {
                        if ([Screen1]::Front() -ne $who) { break } # never type into another program
                        [Screen1]::Type($c); Start-Sleep -Milliseconds 90
                    }
                    Start-Sleep -Milliseconds 1200
                    if ([Screen1]::Front() -eq $who) {
                        $r = [Screen1]::Watch([Screen1]::Place(), [char]('a', 'b', 'c', 'd')[$round % 4], 1500)
                        if ($round -gt 0) { $times[$who] += , $r; $look += $r[2] } # the first is to warm up
                        [Screen1]::Key(0x1B); Start-Sleep -Milliseconds 150
                        if ([Screen1]::Front() -eq $who) { [Screen1]::Key(0x1B) }
                    } else { $skipped++ }
                }
            }
            foreach ($who in 'pounce', 'SearchHost') {
                $all = $times[$who]
                Show-Times "$who, results begin to change" @($all | ForEach-Object { $_[0] } | Where-Object { $_ -ge 0 })
                Show-Times "$who, results complete" @($all | Where-Object { $_[0] -ge 0 } | ForEach-Object { $_[1] })
                "  no visible change: $(@($all | Where-Object { $_[0] -lt 0 }).Count)"
            }
            "skipped: $skipped; looked at the screen every $([math]::Round(($look | Measure-Object -Average).Average, 1)) ms"
        } finally { $back.Close(); Remove-Item -Recurse -Force $folder }
    }
    'memory' {
        $sum = { param($names) $p = @(Get-Process $names -ErrorAction SilentlyContinue); '{0} processes, {1:n0} MB private memory' -f $p.Count, (($p | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB) }
        "Pounce:         $(& $sum 'pounce', 'pounce-content', 'pounce-service', 'pounce-plugin')"
        "Windows Search: $(& $sum 'SearchHost', 'SearchIndexer', 'SearchProtocolHost', 'SearchFilterHost')"
    }
}

# The Windows half of try-windows: runs in the user's desktop session
# (a one-off scheduled task with /IT) and acts only on the processes it
# started, by the ids it wrote. One step per run, named in the run folder's
# job-<n>.txt; done-<n>.txt (or failed-<n>.txt) says when it is over.
#
#   start <app> <exe> [args...]  start the app with the run's scratch settings,
#                                its window placed off every screen
#   shot <app> <png>             capture the app's window, wherever it is
#   click <app> <x> <y>          a left click at the screenshot's pixel x, y
#   dblclick <app> <x> <y>       a double click there, as click's
#   rclick <app> <x> <y>         a right click there, as click's
#   select <app> <x> <y> <x2> <y2>  the left button held from x, y to x2, y2
#                                and let go there, as selecting words
#   copied <app> <x> <y> <x2> <y2>  select's drag, and the text the app then
#                                put on the clipboard, as JSON in result.txt
#                                (null for none); the clipboard is put back
#   hover <app> <selector>       the mouse over the middle of that element
#                                of the app's web page, through DevTools
#   drag <app> <selector> <dx> <dy>  a left-button drag from the middle of
#                                that element by dx, dy pixels, through
#                                DevTools
#   wheel <app> <selector> <dy>  the mouse wheel turned dy pixels over the
#                                middle of that element (negative: away from
#                                you, zooming in), through DevTools
#   type <app> <text>            the text, as typed characters
#   key <app> <key>              one key without modifiers (enter, escape...)
#   eval <app> <script>          the value of a script in the app's web page,
#                                as JSON in result.txt
#   launched <app> <name>        the program the app opened its copy of the
#                                file <name> in, under the run's TEMP: which
#                                program and how large the copy is, in
#                                result.txt; it closes nothing
#   stop                         stop every app this run started
#
# Clicks and keys are posted to the app's own windows, so it need not be in
# front and nothing else on the desktop sees them. A click goes to the
# deepest child window under its pixel, such as a web view's, as a real one
# would. A posted key carries no Alt or Ctrl: Windows reads those from the
# keyboard itself, and goes to the window that has the keyboard, the app's
# or a child's.
#
# An app's web view answers eval through its DevTools port: start gives each
# app a free one (WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS), kept in
# <app>.devtools.
param([string]$Run)
$ErrorActionPreference = "Stop"
# Words cross between WSL and here as UTF-8 without a BOM, both ways:
# Windows PowerShell's own default is the system code page, which turns a
# page's or a step's other characters into "?".
function Write-Utf8([string]$name, [string]$text) {
    [IO.File]::WriteAllText((Join-Path $Run $name), $text, (New-Object Text.UTF8Encoding $false))
}
# The answer to one script in a page, through its DevTools socket.
function Invoke-Page($page, [string]$script) {
    Invoke-DevTools $page "Runtime.evaluate" @{ expression = $script; returnByValue = $true; awaitPromise = $true }
}
# The answer to one DevTools command in a page.
function Invoke-DevTools($page, [string]$method, $params) {
    $ws = New-Object System.Net.WebSockets.ClientWebSocket
    $none = [Threading.CancellationToken]::None
    $ws.ConnectAsync([Uri]$page.webSocketDebuggerUrl, $none).Wait() | Out-Null
    $ask = @{ id = 1; method = $method; params = $params } | ConvertTo-Json -Compress -Depth 5
    $bytes = [Text.Encoding]::UTF8.GetBytes($ask)
    $ws.SendAsync((New-Object ArraySegment[byte] (,$bytes)), "Text", $true, $none).Wait() | Out-Null
    # Events may come first: read messages until the answer to id 1.
    $answer = $null
    while (-not $answer) {
        $text = New-Object System.Text.StringBuilder
        do {
            $buffer = New-Object byte[] 65536
            $got = $ws.ReceiveAsync((New-Object ArraySegment[byte] (,$buffer)), $none)
            if (-not $got.Wait(20000)) { throw "the page did not answer the script in 20 s" }
            $text.Append([Text.Encoding]::UTF8.GetString($buffer, 0, $got.Result.Count)) | Out-Null
        } until ($got.Result.EndOfMessage)
        $message = $text.ToString() | ConvertFrom-Json
        if ($message.id -eq 1) { $answer = $message }
    }
    $ws.Dispose()
    $answer
}
# The app's web page that is shown.
function Shown-Page([string]$app) {
    $port = [int](Get-Content -LiteralPath (Join-Path $Run "$app.devtools"))
    # The app's pages, once its web views have loaded one; of
    # several, the one shown (a hidden view's page is hidden).
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $pages = @()
    while ($pages.Count -eq 0 -and $clock.Elapsed.TotalSeconds -lt 20) {
        try {
            # Windows PowerShell hands a JSON array on as one object:
            # assigned first, it is taken apart item by item.
            $list = Invoke-RestMethod -Uri "http://127.0.0.1:$port/json/list" -TimeoutSec 2
            $pages = @($list | ForEach-Object { $_ } |
                Where-Object { $_.type -eq "page" -and $_.url -notlike "about:*" })
        } catch { }
        if ($pages.Count -eq 0) { Start-Sleep -Milliseconds 250 }
    }
    if ($pages.Count -eq 0) { throw "$app has no web page loaded (DevTools port $port)" }
    $page = $pages[0]
    if ($pages.Count -gt 1) {
        foreach ($p in $pages) {
            $seen = (Invoke-Page $p "document.visibilityState").result.result.value
            if ($seen -eq "visible") { $page = $p; break }
        }
    }
    $page
}
# The user's clipboard, held in this process's memory alone while a step reads
# what an app copied. Kept whole or not at all: what cannot be put back as it
# was stops the step before anything is changed.
function Add-Clip {
    Add-Type @"
using System; using System.Collections.Generic; using System.ComponentModel;
using System.Runtime.InteropServices; using System.Text; using System.Threading;
public static class Clip {
  [DllImport("user32.dll", SetLastError = true)] static extern bool OpenClipboard(IntPtr h);
  [DllImport("user32.dll")] static extern bool CloseClipboard();
  [DllImport("user32.dll", SetLastError = true)] static extern bool EmptyClipboard();
  [DllImport("user32.dll", SetLastError = true)] static extern uint EnumClipboardFormats(uint format);
  [DllImport("user32.dll", SetLastError = true)] static extern IntPtr GetClipboardData(uint format);
  [DllImport("user32.dll", SetLastError = true)] static extern IntPtr SetClipboardData(uint format, IntPtr data);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClipboardFormatName(uint format, StringBuilder name, int max);
  [DllImport("user32.dll")] static extern uint GetClipboardSequenceNumber();
  [DllImport("user32.dll")] static extern IntPtr GetClipboardOwner();
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("kernel32.dll")] static extern IntPtr GlobalAlloc(uint flags, UIntPtr size);
  [DllImport("kernel32.dll")] static extern IntPtr GlobalLock(IntPtr m);
  [DllImport("kernel32.dll")] static extern bool GlobalUnlock(IntPtr m);
  [DllImport("kernel32.dll")] static extern UIntPtr GlobalSize(IntPtr m);
  [DllImport("user32.dll")] static extern IntPtr CopyImage(IntPtr image, uint type, int w, int h, uint flags);
  [DllImport("gdi32.dll")] static extern IntPtr CopyEnhMetaFile(IntPtr m, IntPtr none);
  const uint Text = 13, Bitmap = 2, MetafilePict = 3, Palette = 9, EnhMetafile = 14;
  static List<KeyValuePair<uint, object>> held;
  static uint kept;

  // Another program has the clipboard for moments: asked again until then.
  static void Open(IntPtr window, int seconds) {
    for (int i = 0; !OpenClipboard(window); i++) {
      int error = Marshal.GetLastWin32Error();
      if (i >= seconds * 10) throw new Win32Exception(error, "Windows refused the clipboard (OpenClipboard error " + error + ")");
      Thread.Sleep(100);
    }
  }
  static string Name(uint format) {
    var name = new StringBuilder(256);
    return GetClipboardFormatName(format, name, 256) > 0 ? name.ToString() : "format " + format;
  }
  static byte[] Bytes(IntPtr memory) {
    IntPtr at = memory == IntPtr.Zero ? IntPtr.Zero : GlobalLock(memory);
    if (at == IntPtr.Zero) return null;
    try {
      var bytes = new byte[(long)GlobalSize(memory)];
      Marshal.Copy(at, bytes, 0, bytes.Length);
      return bytes;
    } finally { GlobalUnlock(memory); }
  }

  // Holds all the clipboard has; changes nothing.
  public static void Keep(IntPtr window) {
    var all = new List<KeyValuePair<uint, object>>();
    Open(window, 2);
    try {
      for (uint f = EnumClipboardFormats(0); f != 0; f = EnumClipboardFormats(f)) {
        // Windows makes these again from the bitmap and the enhanced
        // metafile it lists beside them.
        if (f == Palette || f == MetafilePict) continue;
        // OLE's notes on the program that copied, not something copied.
        if (Name(f) == "DataObject" || Name(f) == "Ole Private Data") continue;
        // 0x80 to 0x8F and 0x200 to 0x3FF mean something to their owner alone.
        bool own = (f >= 0x80 && f < 0x90) || (f >= 0x200 && f < 0x400);
        object data = null;
        if (f == EnhMetafile || f == Bitmap) {
          IntPtr from = GetClipboardData(f);
          IntPtr copy = f == Bitmap ? CopyImage(from, 0, 0, 0, 0) : CopyEnhMetaFile(from, IntPtr.Zero);
          if (copy != IntPtr.Zero) data = copy;
        } else if (!own) data = Bytes(GetClipboardData(f));
        if (data == null) throw new Exception("the clipboard holds what this step could not put back (" + Name(f) + "): left as it is, nothing selected");
        all.Add(new KeyValuePair<uint, object>(f, data));
      }
    } finally { CloseClipboard(); }
    held = all;
    kept = GetClipboardSequenceNumber();
  }

  // The text put there since Keep, null for none, with what was held put
  // back. A clipboard nobody wrote to is not touched; one that another
  // program than those named wrote to is the user's, so neither read nor
  // changed.
  public static string TakeAndPutBack(IntPtr window, string[] programs) {
    for (int i = 0; GetClipboardSequenceNumber() == kept; i++) {
      if (i >= 20) return null;
      Thread.Sleep(100);
    }
    // Long, since what is held is lost if Windows locks just now.
    Open(window, 60);
    try {
      uint pid; GetWindowThreadProcessId(GetClipboardOwner(), out pid);
      // gpui copies without an owner.
      if (GetClipboardOwner() != IntPtr.Zero) {
        string by = System.Diagnostics.Process.GetProcessById((int)pid).ProcessName;
        if (Array.IndexOf(programs, by) < 0) throw new Exception(by + " wrote to the clipboard meanwhile: left as it is, not read");
      }
      byte[] bytes = Bytes(GetClipboardData(Text));
      string text = bytes == null ? null : Encoding.Unicode.GetString(bytes);
      if (text != null && text.IndexOf('\0') >= 0) text = text.Substring(0, text.IndexOf('\0'));
      if (!EmptyClipboard()) throw new Win32Exception(Marshal.GetLastWin32Error());
      var lost = new List<string>();
      foreach (var one in held) {
        IntPtr data;
        if (one.Value is IntPtr) data = (IntPtr)one.Value;
        else {
          var was = (byte[])one.Value;
          data = GlobalAlloc(2, (UIntPtr)(ulong)was.Length);  // GMEM_MOVEABLE
          IntPtr at = GlobalLock(data);
          if (at != IntPtr.Zero) { Marshal.Copy(was, 0, at, was.Length); GlobalUnlock(data); }
        }
        if (SetClipboardData(one.Key, data) == IntPtr.Zero) lost.Add(Name(one.Key));
      }
      if (lost.Count > 0) throw new Exception("NOT put back on the clipboard: " + string.Join(", ", lost));
      return text;
    } finally { CloseClipboard(); }
  }
}
"@
}
# Taken by one run only: a step whose start had to be asked for again is not
# done twice.
$n = $null
foreach ($f in Get-ChildItem -LiteralPath $Run -Filter "job-*.txt") {
    $taken = Join-Path $Run ("taken" + $f.BaseName.Substring(3) + ".txt")
    try { [IO.File]::Move($f.FullName, $taken); $n = $f.BaseName.Substring(4); break } catch { }
}
if (-not $n) { exit }
try {
    $words = [IO.File]::ReadAllText($taken, (New-Object Text.UTF8Encoding $false)) -split "`t"
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    Add-Type @"
using System; using System.Runtime.InteropServices;
public static class Win {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool ScreenToClient(IntPtr h, ref POINT p);
  [DllImport("user32.dll")] public static extern IntPtr ChildWindowFromPointEx(IntPtr h, POINT p, uint flags);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern uint GetClassLong(IntPtr h, int index);
  [DllImport("user32.dll")] public static extern bool GetGUIThreadInfo(uint thread, ref GUITHREADINFO info);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, System.Text.StringBuilder name, int max);
  [DllImport("rstrtmgr.dll", CharSet = CharSet.Unicode)] public static extern int RmStartSession(out uint session, int flags, System.Text.StringBuilder key);
  [DllImport("rstrtmgr.dll")] public static extern int RmEndSession(uint session);
  [DllImport("rstrtmgr.dll", CharSet = CharSet.Unicode)] public static extern int RmRegisterResources(uint session, uint files, string[] names, uint apps, IntPtr none, uint services, string[] none2);
  [DllImport("rstrtmgr.dll")] public static extern int RmGetList(uint session, out uint needed, ref uint count, [In, Out] RM_PROCESS_INFO[] info, ref uint reasons);
  [StructLayout(LayoutKind.Sequential)] public struct RM_UNIQUE_PROCESS { public int pid; public System.Runtime.InteropServices.ComTypes.FILETIME started; }
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] public struct RM_PROCESS_INFO {
    public RM_UNIQUE_PROCESS process;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string app;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string service;
    public int type, status, session; [MarshalAs(UnmanagedType.Bool)] public bool restartable;
  }
  // The ids of the processes that have the file open now.
  public static int[] Holders(string file) {
    uint session; var key = new System.Text.StringBuilder(64);
    if (RmStartSession(out session, 0, key) != 0) return new int[0];
    try {
      if (RmRegisterResources(session, 1, new[] { file }, 0, IntPtr.Zero, 0, null) != 0) return new int[0];
      uint needed = 0, count = 0, reasons = 0;
      RmGetList(session, out needed, ref count, null, ref reasons);
      if (needed == 0) return new int[0];
      var info = new RM_PROCESS_INFO[needed]; count = needed;
      if (RmGetList(session, out needed, ref count, info, ref reasons) != 0) return new int[0];
      var ids = new int[count];
      for (int i = 0; i < count; i++) ids[i] = info[i].process.pid;
      return ids;
    } finally { RmEndSession(session); }
  }
  public struct RECT { public int L, T, R, B; }
  public struct POINT { public int X, Y; }
  [StructLayout(LayoutKind.Sequential)] public struct GUITHREADINFO {
    public int cbSize; public uint flags; public IntPtr active, focus, capture, menuOwner, moveSize, caret; public RECT caretRect;
  }
}
"@
    [Win]::SetProcessDPIAware() | Out-Null

    # The window of process $id, once it shows. $script:polled is how long
    # the last look took with the wait before it: the longest a window can
    # have shown before it was seen.
    function Window-Of([int]$id) {
        $p = Get-Process -Id $id
        $clock = [Diagnostics.Stopwatch]::StartNew()
        while ($clock.Elapsed.TotalSeconds -lt 60) {
            $lap = $clock.Elapsed.TotalMilliseconds
            $p.Refresh()
            if ($p.HasExited) { throw "process $id exited before its window opened" }
            if ($p.MainWindowHandle -ne 0) {
                $script:polled = $clock.Elapsed.TotalMilliseconds - $lap + 20
                return $p.MainWindowHandle
            }
            Start-Sleep -Milliseconds 20
        }
        throw "process $id opened no window in 60 s"
    }

    # The deepest visible child of window $h under screen point $x, $y, or
    # $h itself, as the point in that window's client area.
    function Target-At([IntPtr]$h, [int]$x, [int]$y) {
        while ($true) {
            $p = New-Object Win+POINT; $p.X = $x; $p.Y = $y
            [Win]::ScreenToClient($h, [ref]$p) | Out-Null
            # 1 | 4: skip invisible and transparent children.
            $c = [Win]::ChildWindowFromPointEx($h, $p, 0x0001 -bor 0x0004)
            if ($c -eq [IntPtr]::Zero -or $c -eq $h) { return $h, $p }
            $h = $c
        }
    }

    function Class-Of([IntPtr]$h) {
        $name = New-Object System.Text.StringBuilder 256
        [Win]::GetClassName($h, $name, 256) | Out-Null
        $name.ToString()
    }

    # The window of the app's that has the keyboard (a web view's child when
    # it does), else its own.
    function Focus-Of([IntPtr]$h) {
        $id = 0
        $thread = [Win]::GetWindowThreadProcessId($h, [ref]$id)
        $info = New-Object Win+GUITHREADINFO
        $info.cbSize = [Runtime.InteropServices.Marshal]::SizeOf($info)
        if ([Win]::GetGUIThreadInfo($thread, [ref]$info) -and $info.focus -ne [IntPtr]::Zero) { return $info.focus }
        $h
    }

    switch ($words[0]) {
        "start" {
            $app, $exe = $words[1], $words[2]
            $rest = @($words | Select-Object -Skip 3)
            # Everything the app keeps goes to the run: its settings, log,
            # web view data and caches.
            foreach ($line in Get-Content -LiteralPath (Join-Path $Run "env.txt")) {
                $k, $v = $line -split "=", 2
                [Environment]::SetEnvironmentVariable($k, $v, "Process")
            }
            # A free port for the app's web views' DevTools, for eval.
            $l = New-Object System.Net.Sockets.TcpListener ([Net.IPAddress]::Loopback), 0
            $l.Start(); $devtools = $l.LocalEndpoint.Port; $l.Stop()
            [Environment]::SetEnvironmentVariable("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "--remote-debugging-port=$devtools", "Process")
            Set-Content -LiteralPath (Join-Path $Run "$app.devtools") -Value $devtools
            $right = [System.Windows.Forms.SystemInformation]::VirtualScreen.Right
            $p = if ($rest.Count) { Start-Process -FilePath $exe -ArgumentList $rest -PassThru } else { Start-Process -FilePath $exe -PassThru }
            Set-Content -LiteralPath (Join-Path $Run "$app.pid") -Value $p.Id, $p.Path
            $h = Window-Of $p.Id
            # The app opens on a screen (gpui puts a window it is placed off
            # every screen back on the main one), so move it right of the
            # rightmost screen at once, without activating it. Windows keeps
            # drawing it there, and PrintWindow reads it.
            $move = [Diagnostics.Stopwatch]::StartNew()
            [Win]::SetWindowPos($h, [IntPtr]::Zero, $right + 400, 0, 0, 0, 0x0001 -bor 0x0004 -bor 0x0010) | Out-Null
            $shown = [int]($script:polled + $move.Elapsed.TotalMilliseconds)
            $fg = [Win]::GetForegroundWindow(); $fgpid = 0
            [Win]::GetWindowThreadProcessId($fg, [ref]$fgpid) | Out-Null
            $r = New-Object Win+RECT; [Win]::GetWindowRect($h, [ref]$r) | Out-Null
            "pid $($p.Id) window $($r.L),$($r.T),$($r.R),$($r.B) screens-right $right on-screen-at-most ${shown}ms took-focus $($fgpid -eq $p.Id)" |
                Set-Content -LiteralPath (Join-Path $Run "$app.start.txt")
        }
        "shot" {
            $app, $png = $words[1], $words[2]
            $id = [int]((Get-Content -LiteralPath (Join-Path $Run "$app.pid"))[0])
            $h = Window-Of $id
            $r = New-Object Win+RECT; [Win]::GetWindowRect($h, [ref]$r) | Out-Null
            $w, $ht = ($r.R - $r.L), ($r.B - $r.T)
            $b = New-Object System.Drawing.Bitmap $w, $ht
            $g = [System.Drawing.Graphics]::FromImage($b)
            $dc = $g.GetHdc()
            # 2: PW_RENDERFULLCONTENT, which draws what DirectComposition
            # shows, off screen or covered as well.
            $ok = [Win]::PrintWindow($h, $dc, 2)
            $g.ReleaseHdc($dc); $g.Dispose()
            if (-not $ok) { throw "PrintWindow refused $app's window" }
            $b.Save($png, [System.Drawing.Imaging.ImageFormat]::Png); $b.Dispose()
        }
        { $_ -in "click", "dblclick" } {
            $app, $x, $y = $words[1], [int]$words[2], [int]$words[3]
            $h = Window-Of ([int]((Get-Content -LiteralPath (Join-Path $Run "$app.pid"))[0]))
            # A screenshot is the whole window: its pixel is the window's
            # corner plus x, y on the screen, made the client area's of the
            # deepest child there.
            $r = New-Object Win+RECT; [Win]::GetWindowRect($h, [ref]$r) | Out-Null
            $h, $p = Target-At $h ($r.L + $x) ($r.T + $y)
            Write-Utf8 "result.txt" (Class-Of $h)
            $at = [IntPtr](($p.Y -shl 16) -bor ($p.X -band 0xffff))
            [Win]::PostMessage($h, 0x0200, [IntPtr]::Zero, $at) | Out-Null  # WM_MOUSEMOVE
            Start-Sleep -Milliseconds 150
            [Win]::PostMessage($h, 0x0201, [IntPtr]1, $at) | Out-Null       # WM_LBUTTONDOWN
            Start-Sleep -Milliseconds 80
            [Win]::PostMessage($h, 0x0202, [IntPtr]::Zero, $at) | Out-Null  # WM_LBUTTONUP
            if ($words[0] -eq "dblclick") {
                # The second press as Windows itself sends it: a message of
                # its own to a window whose class asks for one (CS_DBLCLKS, a
                # web view's), a plain press to the others, which count.
                $asks = [Win]::GetClassLong($h, -26) -band 0x0008           # GCL_STYLE
                $press = if ($asks) { 0x0203 } else { 0x0201 }              # WM_LBUTTONDBLCLK
                Start-Sleep -Milliseconds 40
                [Win]::PostMessage($h, $press, [IntPtr]1, $at) | Out-Null
                Start-Sleep -Milliseconds 40
                [Win]::PostMessage($h, 0x0202, [IntPtr]::Zero, $at) | Out-Null
            }
            Start-Sleep -Milliseconds 700
        }
        { $_ -in "rclick", "select", "copied" } {
            # Posted as click's are, to the deepest child under the first
            # pixel; a held button's moves carry MK_LBUTTON, as a real
            # drag's do, so the app sees the button held.
            $app, $x, $y = $words[1], [int]$words[2], [int]$words[3]
            $h = Window-Of ([int]((Get-Content -LiteralPath (Join-Path $Run "$app.pid"))[0]))
            $r = New-Object Win+RECT; [Win]::GetWindowRect($h, [ref]$r) | Out-Null
            $h, $p = Target-At $h ($r.L + $x) ($r.T + $y)
            Write-Utf8 "result.txt" (Class-Of $h)
            $lp = { param($px, $py) [IntPtr](($py -shl 16) -bor ($px -band 0xffff)) }
            $at = & $lp $p.X $p.Y
            if ($words[0] -eq "copied") {
                Add-Clip
                # Windows lets only a program with a window put data there.
                $own = New-Object System.Windows.Forms.Form
                try { [Clip]::Keep($own.Handle) } catch {
                    $here = (Get-Process -Id $PID).SessionId
                    if (Get-Process LogonUI -ErrorAction SilentlyContinue | Where-Object { $_.SessionId -eq $here }) {
                        throw "Windows is locked, and no program gets the clipboard then: nothing selected, the clipboard not touched. Run it when it is unlocked."
                    }
                    throw $_.Exception.GetBaseException().Message
                }
            }
            [Win]::PostMessage($h, 0x0200, [IntPtr]::Zero, $at) | Out-Null  # WM_MOUSEMOVE
            Start-Sleep -Milliseconds 150
            if ($words[0] -eq "rclick") {
                [Win]::PostMessage($h, 0x0204, [IntPtr]2, $at) | Out-Null   # WM_RBUTTONDOWN
                Start-Sleep -Milliseconds 80
                [Win]::PostMessage($h, 0x0205, [IntPtr]::Zero, $at) | Out-Null  # WM_RBUTTONUP
            } else {
                $dx, $dy = ([int]$words[4] - $x), ([int]$words[5] - $y)
                [Win]::PostMessage($h, 0x0201, [IntPtr]1, $at) | Out-Null   # WM_LBUTTONDOWN
                foreach ($i in 1..12) {
                    Start-Sleep -Milliseconds 30
                    $to = & $lp ($p.X + [int]($dx * $i / 12)) ($p.Y + [int]($dy * $i / 12))
                    [Win]::PostMessage($h, 0x0200, [IntPtr]1, $to) | Out-Null  # WM_MOUSEMOVE, MK_LBUTTON
                }
                Start-Sleep -Milliseconds 80
                [Win]::PostMessage($h, 0x0202, [IntPtr]::Zero, $to) | Out-Null  # WM_LBUTTONUP
            }
            if ($words[0] -eq "copied") {
                try { $text = [Clip]::TakeAndPutBack($own.Handle, @("ahjo-$app", "msedgewebview2")) }
                catch { throw $_.Exception.GetBaseException().Message }
                Write-Utf8 "result.txt" $(if ($null -eq $text) { "null" } else { ConvertTo-Json -InputObject $text -Compress })
            }
            Start-Sleep -Milliseconds 700
        }
        "hover" {
            # The mouse over the middle of the element, given to the page
            # as real input through DevTools (a posted move does not reach
            # a web view: it follows the cursor itself, off screen here).
            $app, $selector = $words[1], ($words[2..($words.Count - 1)] -join " ")
            $page = Shown-Page $app
            $at = (Invoke-Page $page "(() => { const r = document.querySelector($(ConvertTo-Json $selector)).getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2] })()").result.result.value
            foreach ($dx in 0, 4, 8) {
                Invoke-DevTools $page "Input.dispatchMouseEvent" @{ type = "mouseMoved"; x = $at[0] + $dx; y = $at[1] } | Out-Null
                Start-Sleep -Milliseconds 60
            }
            Write-Utf8 "result.txt" "$($at -join ', ')"
            Start-Sleep -Milliseconds 400
        }
        { $_ -in "drag", "wheel" } {
            # Real input to the page through DevTools, as hover's is.
            $app, $selector = $words[1], $words[2]
            $page = Shown-Page $app
            $at = (Invoke-Page $page "(() => { const r = document.querySelector($(ConvertTo-Json $selector)).getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2] })()").result.result.value
            $mouse = { param($type, $x, $y, $more) Invoke-DevTools $page "Input.dispatchMouseEvent" (@{ type = $type; x = $x; y = $y } + $more) | Out-Null }
            if ($words[0] -eq "wheel") {
                & $mouse "mouseMoved" $at[0] $at[1] @{}
                & $mouse "mouseWheel" $at[0] $at[1] @{ deltaX = 0; deltaY = [double]$words[3] }
            } else {
                $dx, $dy = [double]$words[3], [double]$words[4]
                & $mouse "mouseMoved" $at[0] $at[1] @{}
                & $mouse "mousePressed" $at[0] $at[1] @{ button = "left"; buttons = 1; clickCount = 1 }
                foreach ($i in 1..10) {
                    & $mouse "mouseMoved" ($at[0] + $dx * $i / 10) ($at[1] + $dy * $i / 10) @{ button = "left"; buttons = 1 }
                    Start-Sleep -Milliseconds 20
                }
                & $mouse "mouseReleased" ($at[0] + $dx) ($at[1] + $dy) @{ button = "left"; buttons = 0; clickCount = 1 }
            }
            Write-Utf8 "result.txt" "$($at -join ', ')"
            Start-Sleep -Milliseconds 400
        }
        "type" {
            $app, $text = $words[1], ($words[2..($words.Count - 1)] -join " ")
            $h = Focus-Of (Window-Of ([int]((Get-Content -LiteralPath (Join-Path $Run "$app.pid"))[0])))
            Write-Utf8 "result.txt" (Class-Of $h)
            foreach ($c in $text.ToCharArray()) {
                [Win]::PostMessage($h, 0x0102, [IntPtr][int]$c, [IntPtr]1) | Out-Null  # WM_CHAR
                Start-Sleep -Milliseconds 20
            }
            Start-Sleep -Milliseconds 300
        }
        "key" {
            $app, $name = $words[1], $words[2]
            $vk = @{ enter = 0x0D; escape = 0x1B; tab = 0x09; backspace = 0x08; space = 0x20;
                     pageup = 0x21; pagedown = 0x22; end = 0x23; home = 0x24;
                     left = 0x25; up = 0x26; right = 0x27; down = 0x28 }[$name]
            if ($name -match '^f([1-9]|1[0-2])$') { $vk = 0x6F + [int]$Matches[1] }
            if (-not $vk) { throw "no key '$name'" }
            $h = Focus-Of (Window-Of ([int]((Get-Content -LiteralPath (Join-Path $Run "$app.pid"))[0])))
            Write-Utf8 "result.txt" (Class-Of $h)
            [Win]::PostMessage($h, 0x0100, [IntPtr]$vk, [IntPtr]1) | Out-Null           # WM_KEYDOWN
            Start-Sleep -Milliseconds 50
            [Win]::PostMessage($h, 0x0101, [IntPtr]$vk, [IntPtr]0xC0000001) | Out-Null  # WM_KEYUP
            Start-Sleep -Milliseconds 500
        }
        "eval" {
            $app, $script = $words[1], ($words[2..($words.Count - 1)] -join " ")
            $page = Shown-Page $app
            $answer = Invoke-Page $page $script
            if ($answer.result.exceptionDetails) {
                throw "the script threw: $($answer.result.exceptionDetails.exception.description)"
            }
            Write-Utf8 "result.txt" (ConvertTo-Json -InputObject $answer.result.result.value -Compress -Depth 10)
        }
        "launched" {
            $name = $words[2]
            $copies = Join-Path $Run "temp\ahjo-open"
            # The newest copy: each open of a file makes its own.
            $copy = Get-ChildItem -LiteralPath $copies -Recurse -File -Filter $name -ErrorAction SilentlyContinue |
                Sort-Object CreationTime -Descending | Select-Object -First 1
            if (-not $copy) { throw "no copy of $name under $copies" }
            # The handler it believes took the copy: a program with the
            # copy's path on its command line or holding it open, an
            # Explorer window on it (an archive), or else a packaged app
            # (Media Player, which gets no path and, while his session is
            # locked, shows no window) or Windows' Open with, started since
            # the copy was made. Reported only: he works on this desktop,
            # so nothing it did not start itself is closed.
            $shell = New-Object -ComObject Shell.Application
            $clock = [Diagnostics.Stopwatch]::StartNew()
            $found = @()
            while ($found.Count -eq 0 -and $clock.Elapsed.TotalSeconds -lt 60) {
                $ids = @([Win]::Holders($copy.FullName))
                $found = @(Get-CimInstance Win32_Process | Where-Object {
                    $ids -contains [int]$_.ProcessId -or
                    ($_.CommandLine -and $_.CommandLine.IndexOf($copy.FullName, [StringComparison]::OrdinalIgnoreCase) -ge 0) } |
                    ForEach-Object { $p = Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue
                        "$($_.Name) (pid $($_.ProcessId), started $(if ($p) { $p.StartTime.ToString('HH:mm:ss') }))" })
                $found += @($shell.Windows() | Where-Object {
                    ([Uri]::UnescapeDataString("$($_.LocationURL)") -replace '^file:///', '' -replace '/', '\') -ieq $copy.FullName } |
                    ForEach-Object { "an Explorer window on it" })
                if ($found.Count -eq 0 -and $clock.Elapsed.TotalSeconds -gt 15) {
                    $found = @(Get-Process | Where-Object {
                        ($_.Path -like "*\WindowsApps\*" -or $_.ProcessName -eq "OpenWith") -and
                        $_.StartTime -ge $copy.CreationTime } |
                        ForEach-Object { "$($_.ProcessName) (pid $($_.Id), started $($_.StartTime.ToString('HH:mm:ss')), since the copy)" })
                }
                if ($found.Count -eq 0) { Start-Sleep -Milliseconds 250 }
            }
            if ($found.Count -eq 0) { throw "no program opened $($copy.FullName) in 60 s" }
            Write-Utf8 "result.txt" "$($found -join ', ') took $($copy.FullName), a copy of $($copy.Length) bytes; left running"
        }
        "stop" {
            foreach ($f in Get-ChildItem -LiteralPath $Run -Filter "*.pid") {
                $id, $path = Get-Content -LiteralPath $f.FullName
                # Only the process this run started: the same id and program.
                $p = Get-Process -Id ([int]$id) -ErrorAction SilentlyContinue
                if ($p -and $p.Path -eq $path) {
                    Stop-Process -Id $p.Id -Force
                    Wait-Process -Id $p.Id -Timeout 10 -ErrorAction SilentlyContinue
                }
                Remove-Item -LiteralPath $f.FullName
            }
            # A killed app leaves its web view's processes holding the run's
            # folder for a while: only those whose data is in this run.
            $mine = { @(Get-CimInstance Win32_Process -Filter "Name = 'msedgewebview2.exe'" |
                Where-Object { $_.CommandLine -and $_.CommandLine.IndexOf($Run, [StringComparison]::OrdinalIgnoreCase) -ge 0 }) }
            foreach ($w in & $mine) { Stop-Process -Id $w.ProcessId -Force -ErrorAction SilentlyContinue }
            $clock = [Diagnostics.Stopwatch]::StartNew()
            while ((& $mine).Count -gt 0 -and $clock.Elapsed.TotalSeconds -lt 10) { Start-Sleep -Milliseconds 250 }
        }
        default { throw "unknown step '$($words[0])'" }
    }
    Set-Content -LiteralPath (Join-Path $Run "done-$n.txt") -Value "ok"
} catch {
    Write-Utf8 "failed-$n.txt" "$($words[0]): $_"
}

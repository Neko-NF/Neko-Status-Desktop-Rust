#requires -Version 7.0
# Run only in a clean Windows session. Never fall back to capturing the desktop.
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$OutDir, [switch]$IncludePages)
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'This probe requires Windows.' }
$Exe = (Resolve-Path -LiteralPath $Exe).Path
$OutDir = (New-Item -ItemType Directory -Path $OutDir -ErrorAction Stop).FullName
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class NekoDesktopProbe {
    [StructLayout(LayoutKind.Sequential)]
    public struct Rect { public int left, top, right, bottom; }
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr mode);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int w, int h, uint flags);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr dc, uint flags);
}
'@

function Assert-Demo($App, $Handle) {
    $App.Refresh()
    if ($App.HasExited) { throw "GPUI demo exited unexpectedly ($($App.ExitCode))." }
    [uint32]$ownerId = 0
    [void][NekoDesktopProbe]::GetWindowThreadProcessId($Handle, [ref]$ownerId)
    if ($ownerId -ne $App.Id -or $App.MainWindowHandle -ne $Handle -or $App.MainWindowTitle -cne 'Neko Desktop · 演示') {
        throw 'Cannot verify a new synthetic GPUI window. Refusing capture.'
    }
}

# Poll for both lines and the asynchronously decoded SVG. This only rejects
# missing content and wrong themes. A person must still review the six images.
function Test-Frame($Bitmap, $Mode, $Accent, $Page) {
    $w = $Bitmap.Width
    $h = $Bitmap.Height
    $header = $Bitmap.GetPixel(4,4)
    $colors = [Collections.Generic.HashSet[int]]::new()
    $scene = [Collections.Generic.HashSet[int]]::new()
    $blue = $warm = $left = $right = 0
    # Check image pixels using the quantized accent, not the uncorrected input seed.
    $primary = if ($Mode -eq 'light') {
        @(0x4767c4,0x6658cf,0x475569,0x7e5aae,0xac511b,0xb0456e,0x1e6eb0)[$Accent]
    } else {
        @(0x91aeff,0xaea2ff,0xc8d2de,0xc5a7f0,0xf5ad79,0xf39abb,0x83c5ff)[$Accent]
    }
    $step = [Math]::Max(4,[int]($w / 210))
    for ($x=4; $x -lt $w; $x+=$step) {
        for ($y=4; $y -lt $h; $y+=$step) {
            $pixel = $Bitmap.GetPixel($x,$y)
            # GDI leaves the alpha byte undefined. Count distinct RGB values only.
            $rgb = $pixel.ToArgb() -band 0xffffff
            [void]$colors.Add($rgb)
            if ($Page -and $y -gt 0.25*$h -and $y -lt 0.72*$h -and
                [Math]::Abs($header.GetBrightness() - $pixel.GetBrightness()) -gt 0.25) {
                if ($x -lt 0.5*$w) { $left++ } else { $right++ }
            }
            if ($x -gt 0.72*$w -and $y -gt 0.78*$h) { [void]$scene.Add($rgb) }
            if ($x -gt 0.14*$w -and $x -lt 0.60*$w -and $y -gt 0.45*$h -and $y -lt 0.80*$h) {
                if ($pixel.B -gt $pixel.R+48) { $blue++ }
                if ($pixel.R -gt $pixel.B+48) { $warm++ }
            }
        }
    }
    if ($colors.Count -lt 2) { return 'blank' }
    if (($Mode -eq 'light') -ne ($header.GetBrightness() -gt 0.5)) { return 'wrong theme' }
    if ($Page) {
        if ($colors.Count -lt 40 -or $left -lt 15 -or $right -lt 15) { return 'missing panel contents' }
        return 'ready'
    }
    if ($Accent -gt 0) {
        if (!$colors.Contains($primary) -or $scene.Count -lt 40) { return 'wrong accent or missing illustration' }
        return 'ready'
    }
    if ($scene.Count -lt 40 -or $blue -lt 3 -or $warm -lt 3) { return 'incomplete chart or scene' }
    return 'ready'
}

function Save-Demo($App, $Handle, $Mode, $Width, $Height, $Accent, $Page) {
    Assert-Demo $App $Handle
    $outer = New-Object NekoDesktopProbe+Rect
    $inner = New-Object NekoDesktopProbe+Rect
    $dpi = [NekoDesktopProbe]::GetDpiForWindow($Handle)
    if (!$dpi -or ![NekoDesktopProbe]::GetWindowRect($Handle,[ref]$outer) -or ![NekoDesktopProbe]::GetClientRect($Handle,[ref]$inner)) {
        throw 'Cannot measure GPUI client.'
    }
    $w = [int]($Width * $dpi / 96.0)
    $h = [int]($Height * $dpi / 96.0)
    $frameW = $w + $outer.right - $outer.left - $inner.right
    $frameH = $h + $outer.bottom - $outer.top - $inner.bottom
    if (![NekoDesktopProbe]::SetWindowPos($Handle,[IntPtr]::Zero,0,0,$frameW,$frameH,0x16)) {
        throw 'Cannot resize GPUI window.'
    }
    $name = "${Width}x${Height}-$Mode"
    if ($Accent -gt 0) { $name += "-accent-$Accent" }
    if ($Page) { $name += "-$Page" }
    Write-Host "$name client $w x $h at $dpi DPI"
    if (![NekoDesktopProbe]::GetClientRect($Handle,[ref]$inner)) { throw 'Cannot read resized client.' }
    if ($inner.right -ne $w -or $inner.bottom -ne $h) {
        # A hosted desktop may be only 1024x768. DefWindowProc normally limits
        # tracking to this desktop. For an off-screen layout sample only, ask
        # Windows to size our own demo without WM_WINDOWPOSCHANGING. WM_SIZE
        # and the renderer still run. This cannot validate Snap or drag sizing.
        # https://learn.microsoft.com/windows/win32/winmsg/wm-windowposchanging
        Write-Host "Desktop constrained $name to $($inner.right)x$($inner.bottom). Retrying as an off-screen layout sample."
        Assert-Demo $App $Handle
        if (![NekoDesktopProbe]::GetWindowRect($Handle,[ref]$outer)) { throw 'No window rectangle.' }
        $frameW = $w + $outer.right - $outer.left - $inner.right
        $frameH = $h + $outer.bottom - $outer.top - $inner.bottom
        if (![NekoDesktopProbe]::SetWindowPos($Handle,[IntPtr]::Zero,0,0,$frameW,$frameH,0x416)) {
            throw 'Cannot size off-screen demo.'
        }
    }
    $bitmap = [System.Drawing.Bitmap]::new($w,$h,[System.Drawing.Imaging.PixelFormat]::Format32bppRgb)
    try {
        $reason = 'blank'
        $timer = [Diagnostics.Stopwatch]::StartNew()
        do {
            Start-Sleep -Milliseconds 400
            Assert-Demo $App $Handle
            if (![NekoDesktopProbe]::GetClientRect($Handle,[ref]$inner) -or $inner.right -ne $w -or $inner.bottom -ne $h) {
                throw "Unexpected GPUI client size for $name. Actual $($inner.right)x$($inner.bottom)."
            }
            $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
            try {
                $graphics.Clear([System.Drawing.Color]::Black)
                $dc = $graphics.GetHdc()
                try {
                    # PW_CLIENTONLY | PW_RENDERFULLCONTENT
                    $ok = [NekoDesktopProbe]::PrintWindow($Handle,$dc,3)
                } finally { $graphics.ReleaseHdc($dc) }
            } finally { $graphics.Dispose() }
            Assert-Demo $App $Handle
            if (!$ok) { continue }
            $result = Test-Frame $bitmap $Mode $Accent $Page
            if ($result -eq 'ready') {
                $bitmap.Save((Join-Path $OutDir "$name.png"),[System.Drawing.Imaging.ImageFormat]::Png)
                return $true
            }
            if ($result -ne 'blank') { $reason = $result }
        } while ($timer.Elapsed.TotalSeconds -lt 10)
        if ($reason -ne 'blank') { throw "$name has $reason." }
        return $false
    } finally { $bitmap.Dispose() }
}

function Invoke-Demo($Mode, $Accent = 0, $Page = '') {
    $arguments = @('--demo','--ci-probe',"--$Mode")
    if ($Accent -gt 0) { $arguments += "--accent=$Accent" }
    if ($Page) { $arguments += "--demo-$Page" }
    $app = Start-Process -FilePath $Exe -ArgumentList $arguments -PassThru
    try {
        $timer = [Diagnostics.Stopwatch]::StartNew()
        do {
            Start-Sleep -Milliseconds 100
            $app.Refresh()
            if ($app.HasExited) {
                # Only an explicit windowing initialization failure uses code 77.
                if ($app.ExitCode -eq 77) { return 'graphics-unavailable' }
                throw "GPUI startup failed ($($app.ExitCode))."
            }
            $handle = $app.MainWindowHandle
        } while (($handle -eq [IntPtr]::Zero -or $app.MainWindowTitle -cne 'Neko Desktop · 演示') -and $timer.Elapsed.TotalSeconds -lt 20)
        Assert-Demo $app $handle
        $status = 'captured'
        foreach ($size in @(@(960,640),@(1120,720),@(1280,800))) {
            if ($Accent -gt 0 -and $size[0] -ne 1120) { continue }
            if (!(Save-Demo $app $handle $Mode $size[0] $size[1] $Accent $Page)) {
                if ($size[0] -ne 960) { throw "GPUI capture became blank after resizing ($Mode)." }
                $status = 'capture-unavailable'
                break
            }
        }
        Assert-Demo $app $handle
        if (!$app.CloseMainWindow() -or !$app.WaitForExit(8000) -or $app.ExitCode -ne 0) {
            throw 'GPUI demo did not exit cleanly.'
        }
        return $status
    } finally {
        if (!$app.HasExited) { $app.Kill() }
        $app.Dispose()
    }
}

# Query and resize in physical pixels. Restore the caller's per-thread mode.
$prior = [NekoDesktopProbe]::SetThreadDpiAwarenessContext([IntPtr](-4))
if (!$prior) { throw 'Cannot establish per-monitor DPI awareness.' }
try {
    $light = Invoke-Demo 'light'
    $dark = Invoke-Demo 'dark'
    if ($light -ne $dark) { throw "Inconsistent GPUI results (light $light, dark $dark)." }
    $views = $light -eq 'captured'
    if ($env:GITHUB_OUTPUT) {
        "views=$($views.ToString().ToLowerInvariant())" >> $env:GITHUB_OUTPUT
        "result=$light" >> $env:GITHUB_OUTPUT
    }
    if ($views) {
        foreach ($index in 1..6) {
            foreach ($mode in 'light','dark') {
                if ((Invoke-Demo $mode $index) -ne 'captured') {
                    throw "Missing $mode accent $index."
                }
            }
        }
        if ($IncludePages) {
            foreach ($pageName in 'privacy','settings') {
                foreach ($mode in 'light','dark') {
                    if ((Invoke-Demo $mode 0 $pageName) -ne 'captured') { throw "Missing $mode $pageName." }
                }
            }
            Write-Host 'Additional privacy and settings views captured in both themes.'
        }
        Write-Host 'Six base views plus twelve palette views captured. Visual and interactive review still required.'
    } else {
        $detail = if ($light -eq 'graphics-unavailable') {
            'GPUI could not initialize windowing in this session.'
        } else {
            'PrintWindow produced no usable pixels. A blank app or unsupported compositor requires interactive verification.'
        }
        Write-Warning "$detail No Windows visual acceptance."
        if (!$env:GITHUB_OUTPUT) { throw "No GPUI evidence ($light)." }
    }
} finally {
    [void][NekoDesktopProbe]::SetThreadDpiAwarenessContext($prior)
}

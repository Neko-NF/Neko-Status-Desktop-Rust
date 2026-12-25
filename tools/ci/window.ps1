# Run in a clean Windows session. No desktop/screen capture or user profiles.
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$OutDir)
$ErrorActionPreference = 'Stop'
$Exe = (Resolve-Path -LiteralPath $Exe).Path
New-Item -ItemType Directory -Path $OutDir -ErrorAction Stop | Out-Null
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class NekoWindow {
    [StructLayout(LayoutKind.Sequential)]
    public struct Rect { public int left, top, right, bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int w, int h, uint flags);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);
    [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr window, int id);
    [DllImport("user32.dll")] public static extern bool IsWindowEnabled(IntPtr window);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern IntPtr SendMessageTimeoutW(IntPtr window, uint msg, UIntPtr w, IntPtr l, uint flags, uint timeout, out UIntPtr result);
}
'@

function Assert-Window($App, $Handle) {
    $App.Refresh()
    [uint32]$ownerId = 0
    [void][NekoWindow]::GetWindowThreadProcessId($Handle, [ref]$ownerId)
    if ($App.HasExited) { throw "Synthetic process stopped before verification ($($App.ExitCode)). Close other demos." }
    if ($Handle -eq [IntPtr]::Zero -or !$ownerId) { throw 'Timed out waiting for synthetic window handle' }
    if ($ownerId -ne $App.Id) { throw 'Unexpected window owner' }
    if ($App.MainWindowTitle -cne 'Neko Status · 演示') { throw 'Synthetic title missing' }
}
function Invoke-Button($App, $Id) {
    $button = [NekoWindow]::GetDlgItem($App.MainWindowHandle, $Id)
    Assert-Window $App $button
    if (![NekoWindow]::IsWindowEnabled($button)) { throw 'Button unavailable. Check forced colors.' }
    [UIntPtr]$result = [UIntPtr]::Zero
    if ([NekoWindow]::SendMessageTimeoutW($button,0xf5,[UIntPtr]::Zero,[IntPtr]::Zero,2,3000,[ref]$result) -eq [IntPtr]::Zero) {
        throw 'BM_CLICK failed'
    }
}
# Check the app's work-area fitting first, then exercise a fixed client size.
# Only resize the newly launched demo. PrintWindow also works beyond screen edges.
function Set-TestSize($App, $Size) {
    $handle = $App.MainWindowHandle
    Assert-Window $App $handle
    $outer = New-Object NekoWindow+Rect
    $inner = New-Object NekoWindow+Rect
    if (![NekoWindow]::GetWindowRect($handle,[ref]$outer) -or ![NekoWindow]::GetClientRect($handle,[ref]$inner)) { throw 'Cannot measure window' }
    $dpi = [NekoWindow]::GetDpiForWindow($handle)
    Write-Host "Startup $Size $($inner.right) x $($inner.bottom) at $dpi DPI"
    $sizes = @{ compact=@(344,401); standard=@(520,716); wide=@(900,560) }
    $width = [math]::Round($sizes[$Size][0] * $dpi / 96.0)
    $height = [math]::Round($sizes[$Size][1] * $dpi / 96.0)
    $w = $width + $outer.right - $outer.left - $inner.right
    $h = $height + $outer.bottom - $outer.top - $inner.bottom
    if (![NekoWindow]::SetWindowPos($handle,[IntPtr]::Zero,0,0,$w,$h,0x16)) { throw 'Resize failed' }
    if (![NekoWindow]::GetClientRect($handle,[ref]$inner) -or $inner.right -ne $width -or $inner.bottom -ne $height) { throw 'Unexpected layout dimensions' }
}
function Save-View($App, $Name) {
    Start-Sleep -Milliseconds 350
    $handle = $App.MainWindowHandle
    Assert-Window $App $handle
    $rect = New-Object NekoWindow+Rect
    if (![NekoWindow]::GetClientRect($handle,[ref]$rect)) { throw 'No client area' }
    $dpi = [NekoWindow]::GetDpiForWindow($handle)
    Write-Host "$Name client $($rect.right) x $($rect.bottom) at $dpi DPI"
    $bitmap = [System.Drawing.Bitmap]::new($rect.right, $rect.bottom)
    try {
        $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
        try {
            $dc = $graphics.GetHdc()
            try {
                if (![NekoWindow]::PrintWindow($handle,$dc,1)) { throw 'Client render failed' }
            } finally { $graphics.ReleaseHdc($dc) }
        } finally { $graphics.Dispose() }
        Assert-Window $App $handle
        $colors = [Collections.Generic.HashSet[int]]::new()
        for ($x=4; $x -lt $bitmap.Width; $x+=7) {
            for ($y=4; $y -lt $bitmap.Height; $y+=7) { [void]$colors.Add($bitmap.GetPixel($x,$y).ToArgb()) }
        }
        if ($colors.Count -lt 8) { throw 'View is blank or incomplete' }
        $bitmap.Save((Join-Path $OutDir "$Name.png"), [System.Drawing.Imaging.ImageFormat]::Png)
        return $bitmap.GetPixel(4,4).ToArgb()
    } finally { $bitmap.Dispose() }
}
foreach ($size in 'compact','standard','wide') {
    $arguments = @('--demo','--no-tray')
    if ($size -ne 'standard') { $arguments += "--$size" }
    $app = Start-Process -FilePath $Exe -ArgumentList $arguments -PassThru
    try {
        for ($i=0; $i -lt 50 -and !$app.HasExited -and ($app.MainWindowHandle -eq [IntPtr]::Zero); $i++) {
            Start-Sleep -Milliseconds 100
            $app.Refresh()
        }
        Assert-Window $app $app.MainWindowHandle
        Set-TestSize $app $size
        $light = Save-View $app "$size-light"
        Invoke-Button $app 0x8005
        $dark = Save-View $app "$size-dark"
        if ($light -eq $dark) { throw 'Theme did not change' }
        Invoke-Button $app 0x8004
        if (!$app.WaitForExit(5000) -or $app.ExitCode -ne 0) { throw 'Exit failed' }
    } finally {
        if (!$app.HasExited) { $app.Kill() }
        $app.Dispose()
    }
}

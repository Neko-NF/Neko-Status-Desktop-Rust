#requires -Version 7.0
# Never start the live host or examine a user's windows. No desktop captures.
param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'Run the resident probe on Windows.' }
$Exe = (Resolve-Path -LiteralPath $Exe).Path
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class NekoResidentProbe {
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    public static extern IntPtr FindWindow(string cls, string title);
    // PowerShell coerces $null to an empty string for a string parameter.
    // The native lookup needs a null pointer to match either diagnostic title.
    public static IntPtr Host(string cls) { return FindWindow(cls, null); }
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr window);
    [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr window, int cmd);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr window, uint msg, IntPtr wp, IntPtr lp);
}
'@

function Test-Owner($App, [IntPtr]$Window) {
    [uint32]$ownerId = 0
    [void][NekoResidentProbe]::GetWindowThreadProcessId($Window, [ref]$ownerId)
    return !$App.HasExited -and $ownerId -eq $App.Id
}

function Get-DemoWindow($App) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Milliseconds 100
        $App.Refresh()
        if ($App.HasExited) { throw "Resident exited ($($App.ExitCode))." }
        $handle = $App.MainWindowHandle
        if ((Test-Owner $App $handle) -and $App.MainWindowTitle -ceq 'Neko Desktop · 演示' -and
            ![NekoResidentProbe]::IsIconic($handle)) { return $handle }
    } while ($timer.Elapsed.TotalSeconds -lt 15)
    throw 'Resident did not present its synthetic window.'
}

function Invoke-SecondLaunch($Options) {
    $second = Start-Process -FilePath $Exe -ArgumentList $Options -PassThru
    try {
        if (!$second.WaitForExit(6000) -or $second.ExitCode -ne 0) {
            throw 'A second resident instance did not hand off and exit.'
        }
    } finally {
        if (!$second.HasExited) { $second.Kill() }
        $second.Dispose()
    }
}

function Test-Resident([bool]$Disabled) {
    $cls = 'NekoDesktop.Demo.v1'
    if ([NekoResidentProbe]::Host($cls) -ne [IntPtr]::Zero) {
        throw 'A demo host already exists. Use a clean test session.'
    }
    $options = @('--demo','--ci-probe','--tray','--light')
    if ($Disabled) { $options += '--no-tray' }
    $app = Start-Process -FilePath $Exe -ArgumentList $options -PassThru
    try {
        $window = Get-DemoWindow $app
        $sink = [NekoResidentProbe]::Host($cls)
        if (!(Test-Owner $app $sink)) { throw 'No owned demo host.' }
        [void][NekoResidentProbe]::ShowWindowAsync($window,6)
        $timer = [Diagnostics.Stopwatch]::StartNew()
        while (![NekoResidentProbe]::IsIconic($window)) {
            if ($timer.Elapsed.TotalSeconds -gt 5) { throw 'Could not minimize demo.' }
            Start-Sleep -Milliseconds 100
        }
        Invoke-SecondLaunch $options
        if ((Get-DemoWindow $app) -ne $window) { throw 'Second launch replaced the window.' }
        $registered = [NekoResidentProbe]::FindWindow($cls,'Neko.Demo.Tray') -eq $sink
        if (!$registered -and [NekoResidentProbe]::FindWindow($cls,'Neko.Demo.Fallback') -ne $sink) {
            throw 'Cannot determine shell registration status.'
        }
        if ($Disabled -and $registered) { throw 'Unexpected tray registration.' }
        if (!(Test-Owner $app $window) -or !$app.CloseMainWindow()) { throw 'Close failed.' }
        if (!$registered) {
            if (!$app.WaitForExit(8000) -or $app.ExitCode -ne 0) { throw 'No-tray exit failed.' }
            if ($Disabled) { Write-Host 'Forced no-tray minimize, second launch, restore and exit passed.' }
            else { Write-Warning 'Session has no usable tray. Only fallback behavior was exercised.' }
            return
        }
        if ($app.WaitForExit(2500)) { throw 'Registered tray process exited with its window.' }
        if ([NekoResidentProbe]::IsWindow($window)) { throw 'Closed GPUI window was retained.' }
        Invoke-SecondLaunch $options
        $reopened = Get-DemoWindow $app
        if (!(Test-Owner $app $reopened) -or !(Test-Owner $app $sink) -or
            ![NekoResidentProbe]::PostMessageW($sink,16,[IntPtr]::Zero,[IntPtr]::Zero) -or
            !$app.WaitForExit(8000) -or $app.ExitCode -ne 0) { throw 'Resident shutdown failed.' }
        Write-Host 'Synthetic shell registration, close, HWND release, reopen and exit passed.'
    } finally {
        if (!$app.HasExited) { $app.Kill() }
        $app.Dispose()
    }
}

Test-Resident $true
Test-Resident $false

#requires -Version 7.0
<#
.SYNOPSIS
Measure a trusted Windows x64 GPUI release-profile EXE in a clean desktop session.
.EXAMPLE
./tools/ci/desktop-soak.ps1 -Exe ./out/desktop-evaluation/unpacked/neko-desktop.exe -OutDir ./out/desktop-soak -Cycles 3 -IdleSeconds 5
.NOTES
Leave the demo untouched. The four idle periods surround repeated close/reopen
cycles. The first and last hidden windows are measured under the same conditions.
The synthetic resident skips live sampling and networking. Startup follows
a file hash read. Visibility is polled every 25 ms and does not measure first
paint. CPU is relative to one logical processor. Private bytes are committed
memory. Private working set is null when the extended counter is unavailable.
No capture, global input, performance threshold or release verdict.
#>
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$OutDir,
    [ValidateRange(2, 1000)][int]$Cycles = 10,
    [ValidateRange(5, 3600)][int]$IdleSeconds = 30,
    [ValidatePattern('^[0-9A-Fa-f]{64}$')][string]$ExpectedSha256
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
# Determine actual shell availability through the owned synthetic HWND.
if (!$IsWindows -or ![Environment]::Is64BitProcess) {
    throw 'Use 64-bit PowerShell 7 on an interactive Windows desktop with Explorer.'
}

$binary = Get-Item -LiteralPath $Exe
if ($binary -isnot [IO.FileInfo] -or $binary.Name -ine 'neko-desktop.exe' -or
    ($binary.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Select the trusted GPUI release binary neko-desktop.exe.'
}
$hash = (Get-FileHash -LiteralPath $binary.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
if ($ExpectedSha256 -and $hash -ine $ExpectedSha256) { throw 'Unexpected EXE digest.' }

Add-Type @'
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
public static class NekoSoak {
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    private static extern IntPtr FindWindow(string cls, string title);
    public static IntPtr Host() { return FindWindow("NekoDesktop.Demo.v1", null); }
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr w, out uint pid);
    [DllImport("user32.dll")] private static extern bool PostMessageW(IntPtr w, uint message, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr w);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr w);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr w);
    [DllImport("user32.dll", SetLastError=true)] private static extern uint GetGuiResources(IntPtr process, uint flags);

    public static bool Owned(Process p, IntPtr w) {
        uint pid;
        return w != IntPtr.Zero && GetWindowThreadProcessId(w, out pid) != 0 && pid == p.Id && !p.HasExited;
    }
    public static bool Registered(Process p, IntPtr sink) {
        return Owned(p, sink) && FindWindow("NekoDesktop.Demo.v1", "Neko.Demo.Tray") == sink;
    }
    public static void Post(Process p, IntPtr w, uint message) {
        if (!Owned(p, w) || !PostMessageW(w, message, IntPtr.Zero, IntPtr.Zero))
            throw new InvalidOperationException("Demo window lost or message failed.");
    }
    public static uint? Gui(Process p, uint flags) {
        uint value = GetGuiResources(p.Handle, flags);
        if (value == 0 && Marshal.GetLastWin32Error() != 0) return null;
        return value;
    }

    // PROCESS_MEMORY_COUNTERS_EX2 on 64-bit Windows. Older kernels can
    // ignore the extended fields or reject the call. Never substitute commit.
    [StructLayout(LayoutKind.Sequential)]
    private struct Counters {
        public uint size, faults;
        public ulong peakWorking, working, peakPaged, paged, peakNonpaged, nonpaged;
        public ulong pageFile, peakPageFile, privateUsage, privateWorking, sharedCommit;
    }
    [DllImport("kernel32.dll")] private static extern bool K32GetProcessMemoryInfo(
        IntPtr process, out Counters counters, uint bytes);
    public static ulong? PrivateWorkingSet(Process p) {
        Counters counters;
        uint size = (uint)Marshal.SizeOf<Counters>();
        if (!K32GetProcessMemoryInfo(p.Handle, out counters, size) ||
            counters.size != size || counters.privateWorking == 0) return null;
        return counters.privateWorking;
    }
}
'@

function Wait-DemoWindow {
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    do {
        $app.Refresh()
        if ($app.HasExited) {
            if ($app.ExitCode -eq 77) { throw 'GPUI could not initialize graphics on this desktop.' }
            throw "Synthetic host exited during startup or reopen ($($app.ExitCode))."
        }
        $handle = $app.MainWindowHandle
        if ([NekoSoak]::Owned($app, $handle) -and $app.MainWindowTitle -ceq 'Neko Desktop · 演示' -and
            ![NekoSoak]::IsIconic($handle)) { return $handle }
        Start-Sleep -Milliseconds 25
    } while ($deadline.Elapsed.TotalSeconds -lt 20)
    throw 'Timed out waiting for a visible demo window.'
}

function Assert-DemoState([IntPtr]$Expected) {
    $app.Refresh()
    if ($app.HasExited) { throw "Synthetic host exited early ($($app.ExitCode))." }
    if (![NekoSoak]::Registered($app, $sink)) {
        throw 'Owned demo tray registration required. A no-tray fallback cannot measure residency.'
    }
    if ($app.MainWindowHandle -ne $Expected -or ($Expected -ne [IntPtr]::Zero -and
        (![NekoSoak]::Owned($app, $Expected) -or $app.MainWindowTitle -cne 'Neko Desktop · 演示' -or
         [NekoSoak]::IsIconic($Expected)))) {
        throw 'Demo visibility or ownership changed unexpectedly.'
    }
}

function Get-DemoSample([IntPtr]$Expected) {
    Assert-DemoState $Expected
    [pscustomobject]@{
        elapsedMs = $clock.ElapsedMilliseconds
        cpuMs = $app.TotalProcessorTime.TotalMilliseconds
        privateBytes = $app.PrivateMemorySize64
        privateWorkingSetBytes = [NekoSoak]::PrivateWorkingSet($app)
        workingSetBytes = $app.WorkingSet64
        handles = $app.HandleCount
        gdiObjects = [NekoSoak]::Gui($app, 0)
        userObjects = [NekoSoak]::Gui($app, 1)
    }
}

function Measure-Idle([string]$Phase, [IntPtr]$Expected) {
    Write-Host "Measuring $Phase for $IdleSeconds seconds."
    $points = [Collections.Generic.List[object]]::new()
    $points.Add((Get-DemoSample $Expected))
    for ($n = 0; $n -lt $IdleSeconds; $n++) {
        Start-Sleep -Seconds 1
        $points.Add((Get-DemoSample $Expected))
    }
    $elapsed = $points[-1].elapsedMs - $points[0].elapsedMs
    $cpu = $points[-1].cpuMs - $points[0].cpuMs
    if ($elapsed -le 0 -or $cpu -lt 0) { throw 'Invalid elapsed time or process counter.' }
    $private = @($points.privateBytes | Sort-Object)
    $middle = [int][Math]::Floor($private.Count / 2)
    $median = $private[$middle]
    if ($private.Count % 2 -eq 0) { $median = ($private[$middle - 1] + $median) / 2 }
    [pscustomobject]@{
        phase = $Phase
        elapsedMs = $elapsed
        cpuPercentOfOneCore = [Math]::Round(100.0 * $cpu / $elapsed, 4)
        medianPrivateBytes = $median
        samples = $points
    }
}

# Avoid even requesting a handoff to an existing demo. Only start one child.
[Threading.Mutex]$existing = $null
if ([Threading.Mutex]::TryOpenExisting('Local\NekoDesktop.Demo.v1', [ref]$existing)) {
    $existing.Dispose()
    throw 'A demo is already running. Use a clean session.'
}
if ([NekoSoak]::Host() -ne [IntPtr]::Zero) { throw 'Demo host already exists.' }
$directory = (New-Item -ItemType Directory -Path $OutDir).FullName
$start = [Diagnostics.ProcessStartInfo]::new($binary.FullName)
$start.UseShellExecute = $false
$start.WorkingDirectory = $binary.DirectoryName
$start.Arguments = '--demo --ci-probe --tray --light'
$periods = [Collections.Generic.List[object]]::new()
$transitions = [Collections.Generic.List[object]]::new()
$step = 'startup'
$started = [DateTime]::UtcNow.ToString('o')
$clock = [Diagnostics.Stopwatch]::StartNew()
$app = [Diagnostics.Process]::Start($start)
try {
    $window = Wait-DemoWindow
    $startup = $clock.ElapsedMilliseconds
    $sink = [NekoSoak]::Host()
    Assert-DemoState $window
    $dpi = [NekoSoak]::GetDpiForWindow($window)
    if (!$dpi) { throw 'No valid DPI for the new window.' }
    $step = 'initial idle period'
    Start-Sleep -Seconds 1
    $periods.Add((Measure-Idle 'visible-before' $window))
    for ($i = 1; $i -le $Cycles; $i++) {
        $step = "cycle $i close"
        Assert-DemoState $window
        $timer = [Diagnostics.Stopwatch]::StartNew()
        [NekoSoak]::Post($app, $window, 0x0010) # WM_CLOSE
        while ([NekoSoak]::IsWindow($window)) {
            if ($timer.Elapsed.TotalSeconds -ge 8) { throw 'Closed HWND was not released.' }
            Start-Sleep -Milliseconds 25
        }
        $close = $timer.ElapsedMilliseconds
        $step = "cycle $i tray residency"
        Start-Sleep -Seconds 1
        $hidden = Get-DemoSample ([IntPtr]::Zero)
        if ($i -eq 1) { $periods.Add((Measure-Idle 'tray-first' ([IntPtr]::Zero))) }
        if ($i -eq $Cycles) { $periods.Add((Measure-Idle 'tray-last' ([IntPtr]::Zero))) }

        $step = "cycle $i reopen"
        Assert-DemoState ([IntPtr]::Zero)
        $timer.Restart()
        [NekoSoak]::Post($app, $sink, 0x8001) # resident::SHOW, same command as second launch
        $window = Wait-DemoWindow
        $reopen = $timer.ElapsedMilliseconds
        Start-Sleep -Seconds 1
        $transitions.Add([pscustomobject]@{
            cycle = $i
            closeToReleaseMs = $close
            reopenToVisibleMs = $reopen
            hidden = $hidden
            visible = Get-DemoSample $window
        })
    }
    $step = 'final idle period'
    $periods.Add((Measure-Idle 'visible-after' $window))
    $step = 'shutdown'
    Assert-DemoState $window
    $timer.Restart()
    [NekoSoak]::Post($app, $sink, 0x0010)
    if (!$app.WaitForExit(8000) -or $app.ExitCode -ne 0) { throw 'Demo failed to exit normally.' }
    $exitMs = $timer.ElapsedMilliseconds
} catch {
    throw "Synthetic soak failed during $step. $($_.Exception.Message)"
} finally {
    # Use the retained process handle. Never kill by name, a discovered PID or a tree.
    try {
        if (!$app.HasExited) {
            $app.Kill()
            [void]$app.WaitForExit(5000)
        }
    } finally { $app.Dispose() }
}

if ((Get-FileHash -LiteralPath $binary.FullName -Algorithm SHA256).Hash -ine $hash) {
    throw 'The measured EXE changed during the run.'
}
$report = [ordered]@{
    scenario = 'synthetic-single-process'
    executableSha256 = $hash
    startedUtc = $started
    windowsBuild = [Environment]::OSVersion.Version.ToString()
    osArchitecture = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
    initialDpi = $dpi
    arguments = $start.Arguments
    requestedIdleSeconds = $IdleSeconds
    cycles = $Cycles
    startupToVisibleMs = $startup
    idlePeriods = $periods
    transitions = $transitions
    exitMs = $exitMs
}
$release = $transitions.closeToReleaseMs | Measure-Object -Minimum -Maximum
$restore = $transitions.reopenToVisibleMs | Measure-Object -Minimum -Maximum
$destination = Join-Path $directory 'desktop-soak.json'
$report | ConvertTo-Json -Depth 6 | Out-File -LiteralPath "$destination.partial" -Encoding utf8 -NoClobber
[IO.File]::Move("$destination.partial", $destination)
Write-Host "Synthetic EXE SHA-256 $hash"
Write-Host "Visible after $startup ms. Close $($release.Minimum)-$($release.Maximum) ms. Reopen $($restore.Minimum)-$($restore.Maximum) ms. Exit $exitMs ms."
foreach ($period in $periods) {
    Write-Host ('{0,-15} CPU {1,8:N3}%    median private {2,8:N2} MiB    final handles {3}' -f
        $period.phase, $period.cpuPercentOfOneCore, ($period.medianPrivateBytes / 1MB), $period.samples[-1].handles)
}
Write-Host "Recorded $Cycles synthetic reopen cycles. Review desktop-soak.json against a comparable run."

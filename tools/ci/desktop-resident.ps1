#requires -Version 7.0
# Never start the live host or examine a user's windows. No desktop captures.
# -IsolatedShell requires an unattended, clean Windows desktop with Explorer.
# It removes only the new demo's notification icon and opens its native popup.
param(
    [Parameter(Mandatory)][string]$Exe,
    [switch]$IsolatedShell = ($env:GITHUB_ACTIONS -ceq 'true' -and $env:RUNNER_ENVIRONMENT -ceq 'github-hosted')
)
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'Run the resident probe on Windows.' }
$Exe = (Resolve-Path -LiteralPath $Exe).Path
if ($IsolatedShell) {
    $binary = Get-Item -LiteralPath $Exe
    if ($binary -isnot [IO.FileInfo] -or $binary.Name -ine 'neko-desktop.exe' -or
        ($binary.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Select the trusted GPUI binary neko-desktop.exe for isolated shell tests.'
    }
}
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
    [DllImport("user32.dll")] private static extern bool PostMessageW(IntPtr window, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    public static extern uint RegisterWindowMessage(string message);

    [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)]
    private struct NotifyIconData {
        public uint size;
        public IntPtr window;
        public uint id, flags, callback;
        public IntPtr icon;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst=128)] public string tip;
        public uint state, mask;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst=256)] public string info;
        public uint version;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst=64)] public string title;
        public uint infoFlags;
        public Guid guid;
        public IntPtr balloonIcon;
    }
    [DllImport("shell32.dll")] private static extern bool Shell_NotifyIconW(uint op, ref NotifyIconData data);
    [StructLayout(LayoutKind.Sequential)]
    private struct GuiThreadInfo {
        public uint size, flags;
        public IntPtr active, focus, capture, menuOwner, moveSize, caret;
        public int left, top, right, bottom;
    }
    [DllImport("user32.dll")] private static extern bool GetGUIThreadInfo(uint thread, ref GuiThreadInfo info);

    private static uint DemoThread(System.Diagnostics.Process app, IntPtr sink) {
        uint pid;
        uint thread = GetWindowThreadProcessId(sink, out pid);
        if (thread == 0 || pid != app.Id || app.HasExited || Host("NekoDesktop.Demo.v1") != sink)
            throw new InvalidOperationException("The owned synthetic host was lost.");
        return thread;
    }
    public static void Escape(System.Diagnostics.Process app, IntPtr sink, IntPtr window) {
        DemoThread(app, sink);
        uint pid;
        app.Refresh();
        if (window == IntPtr.Zero || window != app.MainWindowHandle ||
            GetWindowThreadProcessId(window, out pid) == 0 || pid != app.Id || app.HasExited ||
            !PostMessageW(window, 0x100, (IntPtr)0x1b, (IntPtr)0x00010001))
            throw new InvalidOperationException("Could not post Escape to the demo window.");
    }
    public static void RemoveIcon(System.Diagnostics.Process app, IntPtr sink) {
        // The app uses (hWnd, uID=1), never NIF_GUID. Leave its cached state
        // unchanged so a real failed NIM_MODIFY must trigger fallback.
        var data = new NotifyIconData { size = (uint)Marshal.SizeOf<NotifyIconData>(), window = sink, id = 1 };
        DemoThread(app, sink);
        if (!Shell_NotifyIconW(2, ref data)) throw new InvalidOperationException("Demo NIM_DELETE failed.");
    }
    public static bool MenuActive(System.Diagnostics.Process app, IntPtr sink) {
        var info = new GuiThreadInfo { size = (uint)Marshal.SizeOf<GuiThreadInfo>() };
        uint thread = DemoThread(app, sink);
        return GetGUIThreadInfo(thread, ref info) && (info.flags & 4) != 0 && info.menuOwner == sink;
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct MenuBarInfo {
        public uint size;
        public int left, top, right, bottom;
        public IntPtr menu, submenu;
        public uint focus;
    }
    private delegate bool ThreadWindow(IntPtr window, IntPtr data);
    [DllImport("user32.dll")] private static extern bool EnumThreadWindows(uint thread, ThreadWindow callback, IntPtr data);
    [DllImport("user32.dll")] private static extern bool GetMenuBarInfo(IntPtr hwnd, int id, int item, ref MenuBarInfo info);
    [DllImport("user32.dll")] private static extern int GetMenuItemCount(IntPtr menu);
    [DllImport("user32.dll")] private static extern uint GetMenuItemID(IntPtr menu, int position);
    [DllImport("user32.dll")] private static extern uint GetMenuState(IntPtr menu, uint command, uint flags);
    private static IntPtr Popup(System.Diagnostics.Process app, IntPtr sink, out int child) {
        child = 0;
        int command = 0;
        uint thread = DemoThread(app, sink);
        IntPtr popup = IntPtr.Zero;
        if (!MenuActive(app, sink)) return popup;
        EnumThreadWindows(thread, (window, data) => {
            var info = new MenuBarInfo { size = (uint)Marshal.SizeOf<MenuBarInfo>() };
            // OBJID_CLIENT identifies a native popup. Check the enabled
            // Exit command (tray::EXIT) on this demo thread only.
            if (!GetMenuBarInfo(window, -4, 0, ref info) || info.menu == IntPtr.Zero) return true;
            if ((GetMenuState(info.menu, 11, 0) & 3) != 0) return true;
            // Win32 accessible child IDs start at one and include separators.
            int count = GetMenuItemCount(info.menu);
            if (count < 1 || GetMenuItemID(info.menu, count - 1) != 11) return true;
            command = count;
            popup = window;
            return false;
        }, IntPtr.Zero);
        child = command;
        return popup;
    }

    [DllImport("oleacc.dll", PreserveSig=false)]
    private static extern void AccessibleObjectFromWindow(IntPtr hwnd, uint id, ref Guid iid,
        [MarshalAs(UnmanagedType.Interface)] out object accessible);

    // Standard MSAA popup provider. Dispatch through its own IAccessible
    // interface; do not search the desktop or post input into a modal loop.
    public static bool InvokeExit(System.Diagnostics.Process app, IntPtr sink) {
        int child;
        IntPtr popup = Popup(app, sink, out child);
        if (popup == IntPtr.Zero) return false;
        Guid iid = new Guid("618736E0-3C3D-11CF-810C-00AA00389B71");
        object menu;
        AccessibleObjectFromWindow(popup, 0xfffffffc, ref iid, out menu);
        try {
            var type = menu.GetType();
            object[] args = { child };
            var get = System.Reflection.BindingFlags.GetProperty;
            object role = type.InvokeMember("accRole", get, null, menu, args);
            object name = type.InvokeMember("accName", get, null, menu, args);
            if (Convert.ToInt32(role) != 12 || !String.Equals(name as string, "退出 Neko", StringComparison.Ordinal))
                throw new InvalidOperationException("Accessible popup child did not match the native Exit command.");
            int current;
            if (Popup(app, sink, out current) != popup || current != child)
                throw new InvalidOperationException("The native demo popup changed.");
            type.InvokeMember("accDoDefaultAction", System.Reflection.BindingFlags.InvokeMethod, null, menu, args);
            return true;
        } finally {
            Marshal.ReleaseComObject(menu);
        }
    }
    public static void Post(System.Diagnostics.Process app, IntPtr sink, uint msg, int wp, int lp) {
        DemoThread(app, sink);
        if (!PostMessageW(sink, msg, (IntPtr)wp, (IntPtr)lp))
            throw new InvalidOperationException("Failed to post to the owned demo host.");
    }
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

function Invoke-SecondLaunch($Options, $App, [IntPtr]$Sink) {
    if (!(Test-Owner $App $Sink) -or [NekoResidentProbe]::Host('NekoDesktop.Demo.v1') -ne $Sink) {
        throw 'Original demo host lost before second launch.'
    }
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

function Wait-TrayState($App, [IntPtr]$Sink, [string]$State) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        if (!(Test-Owner $App $Sink)) { throw "Demo host lost waiting for $State." }
        if ([NekoResidentProbe]::FindWindow('NekoDesktop.Demo.v1',"Neko.Demo.$State") -eq $Sink) { return }
        Start-Sleep -Milliseconds 50
    } while ($timer.Elapsed.TotalSeconds -lt 8)
    throw "Timed out waiting for $State on the original demo host."
}

function Assert-Hidden($App, [IntPtr]$Window) {
    if ($App.WaitForExit(2500)) { throw 'Registered tray process exited with its window.' }
    $App.Refresh()
    if ([NekoResidentProbe]::IsWindow($Window) -or $App.MainWindowHandle -ne [IntPtr]::Zero) {
        throw 'Closed GPUI window was retained or replaced.'
    }
}

function Test-TrayRecovery($App, [IntPtr]$Sink) {
    Wait-TrayState $App $Sink Tray
    [NekoResidentProbe]::RemoveIcon($App, $Sink)
    [NekoResidentProbe]::Post($App, $Sink, 0x8006, 0, 0) # resident::REFRESH
    Wait-TrayState $App $Sink Fallback
    $fallback = Get-DemoWindow $App
    Write-Host 'Real demo icon loss restored a visible window.'

    # Exercise the normal restart handler on this demo only. Never broadcast
    # or terminate Explorer. The tray was demonstrably absent before restore.
    $created = [NekoResidentProbe]::RegisterWindowMessage('TaskbarCreated')
    if (!$created) { throw 'Could not register TaskbarCreated.' }
    [NekoResidentProbe]::Post($App, $Sink, $created, 0, 0)
    Wait-TrayState $App $Sink Tray
    if ((Get-DemoWindow $App) -ne $fallback) {
        throw 'Restored tray did not keep the fallback window until close.'
    }
    # Allow the GPUI thread to consume the re-registration event before Esc.
    Start-Sleep -Milliseconds 650
    [NekoResidentProbe]::Escape($App, $Sink, $fallback)
    Assert-Hidden $App $fallback
    Write-Host 'Targeted TaskbarCreated re-registered the icon. Escape released the window.'

    # V4 callback: uID=1 in the high word, NIN_KEYSELECT or WM_CONTEXTMENU
    # in the low word. Exercise tray::event instead of the second-launch command.
    [NekoResidentProbe]::Post($App, $Sink, 0x8028, 0, 0x10401)
    $reopened = Get-DemoWindow $App
    Wait-TrayState $App $Sink Tray
    Write-Host 'Synthetic NIN_KEYSELECT reopened the same resident.'

    [NekoResidentProbe]::Post($App, $Sink, 0x8028, 0x00400040, 0x1007b)
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($timer.Elapsed.TotalSeconds -gt 5) { throw 'No owned native demo popup with Exit.' }
        Start-Sleep -Milliseconds 250
    } while (![NekoResidentProbe]::InvokeExit($App, $Sink))
    Write-Host 'Invoked the named native Exit command through the owned MSAA popup.'
    if (!$App.WaitForExit(8000)) {
        $active = [NekoResidentProbe]::MenuActive($App, $Sink)
        throw "Demo still running after menu selection. Popup active: $active."
    }
    if ($App.ExitCode -ne 0 -or [NekoResidentProbe]::IsWindow($Sink) -or
        [NekoResidentProbe]::IsWindow($reopened)) {
        throw 'Selecting Exit in the native popup did not shut down the demo cleanly.'
    }
    Write-Host 'Owned demo popup selection and normal exit passed.'
}

function Test-Resident([bool]$Disabled, [bool]$Recovery = $false) {
    $cls = 'NekoDesktop.Demo.v1'
    [Threading.Mutex]$existing = $null
    if ([Threading.Mutex]::TryOpenExisting("Local\$cls", [ref]$existing)) {
        $existing.Dispose()
        throw 'A demo is already running. Use a clean test session.'
    }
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
        Invoke-SecondLaunch $options $app $sink
        if ((Get-DemoWindow $app) -ne $window) { throw 'Second launch replaced the window.' }
        $registered = [NekoResidentProbe]::FindWindow($cls,'Neko.Demo.Tray') -eq $sink
        if (!$registered -and [NekoResidentProbe]::FindWindow($cls,'Neko.Demo.Fallback') -ne $sink) {
            throw 'Cannot determine shell registration status.'
        }
        if ($Disabled -and $registered) { throw 'Unexpected tray registration.' }
        if ($Recovery -and !$registered) { throw 'Isolated shell probe requires a usable tray.' }
        if (!(Test-Owner $app $window) -or !$app.CloseMainWindow()) { throw 'Close failed.' }
        if (!$registered) {
            if (!$app.WaitForExit(8000) -or $app.ExitCode -ne 0) { throw 'No-tray exit failed.' }
            if ($Disabled) { Write-Host 'Forced no-tray minimize, second launch, restore and exit passed.' }
            else { Write-Warning 'Session has no usable tray. Only fallback behavior was exercised.' }
            return
        }
        Assert-Hidden $app $window
        if ($Recovery) {
            Test-TrayRecovery $app $sink
            return
        }
        Invoke-SecondLaunch $options $app $sink
        $reopened = Get-DemoWindow $app
        if (!(Test-Owner $app $reopened)) { throw 'Lost reopened demo window.' }
        [NekoResidentProbe]::Post($app, $sink, 16, 0, 0) # WM_CLOSE
        if (!$app.WaitForExit(8000) -or $app.ExitCode -ne 0) { throw 'Resident shutdown failed.' }
        Write-Host 'Synthetic shell registration, close, HWND release, reopen and exit passed.'
    } finally {
        if (!$app.HasExited) { $app.Kill() }
        $app.Dispose()
    }
}

Test-Resident $true
Test-Resident $false
if ($IsolatedShell) { Test-Resident $false $true }
else { Write-Host 'Icon loss, re-registration and native menu selection require -IsolatedShell.' }

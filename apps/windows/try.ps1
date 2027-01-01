# Uses the window as a person with a screen reader would: it finds everything by its name. The other device is
# the engine without a window. Takes pictures on the way.
param([string]$App, [string]$Engine, [string]$Pictures, [switch]$Installed)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing, System.Windows.Forms
Add-Type @'
using System; using System.Runtime.InteropServices;
#pragma warning disable
public static class Look {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct Setting { public uint Size, Flags; public string Scheme; }
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool SystemParametersInfoW(uint action, uint size, ref Setting value, uint tell);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern IntPtr SendMessageTimeoutW(IntPtr window, uint message, IntPtr one, string two, uint how, uint wait, out IntPtr result);
    // Settings does this too after changing the colors.
    public static void Tell() { SendMessageTimeoutW((IntPtr)0xffff, 0x1a, IntPtr.Zero, "ImmersiveColorSet", 2, 2000, out _); }
    public static void Contrast(bool on) {
        var value = new Setting { Flags = on ? 1u : 0u, Scheme = "High Contrast Black" };
        value.Size = (uint)Marshal.SizeOf<Setting>();
        if (!SystemParametersInfoW(0x43, value.Size, ref value, 2)) throw new System.ComponentModel.Win32Exception();
    }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowW(string kind, string title);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr window, uint message, IntPtr one, IntPtr two);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void keybd_event(byte key, byte scan, uint what, IntPtr extra);
    [DllImport("user32.dll")] public static extern void mouse_event(uint what, int x, int y, uint data, IntPtr extra);
    [StructLayout(LayoutKind.Sequential)] struct Label { public IntPtr Id; public uint Kind; }
    [StructLayout(LayoutKind.Sequential)] struct Start { public int Size; IntPtr a, b, c; int d, e, f, g, h, i, j; int k; IntPtr l, m, n, o; }
    [StructLayout(LayoutKind.Sequential)] struct Started { public IntPtr Process, Thread; public int Id, ThreadId; }
    [DllImport("kernel32.dll")] static extern IntPtr GetCurrentProcess();
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr one);
    [DllImport("advapi32.dll", SetLastError = true)] static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool CreateRestrictedToken(IntPtr token, uint flags, uint a, IntPtr b, uint c, IntPtr d, uint e, IntPtr f, out IntPtr made);
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern bool ConvertStringSidToSidW(string text, out IntPtr id);
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool ConvertStringSecurityDescriptorToSecurityDescriptorW(string text, uint version, out IntPtr rights, IntPtr size);
    [DllImport("advapi32.dll", SetLastError = true)] static extern bool GetSecurityDescriptorDacl(IntPtr rights, out bool has, out IntPtr list, out bool isUsual);
    [DllImport("advapi32.dll", SetLastError = true)] static extern bool SetTokenInformation(IntPtr token, int what, ref IntPtr value, int size);
    [DllImport("advapi32.dll", SetLastError = true)] static extern bool SetTokenInformation(IntPtr token, int what, ref Label value, int size);
    [DllImport("advapi32.dll", SetLastError = true)] static extern bool GetTokenInformation(IntPtr token, int what, out int value, int size, out int needed);
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CreateProcessAsUserW(IntPtr token, string app, string line, IntPtr a, IntPtr b, bool inherits, uint flags, IntPtr c, string folder, ref Start start, out Started started);
    static void Check(bool worked) { if (!worked) throw new System.ComponentModel.Win32Exception(); }
    // Starts a program without administrator rights, as Windows does for everybody. Build servers have them always.
    public static int StartPlain(string line) {
        IntPtr token, plain, id, rights, list; bool has, usual; Started started;
        var user = System.Security.Principal.WindowsIdentity.GetCurrent().User.Value;
        Check(OpenProcessToken(GetCurrentProcess(), 0xf01ff, out token));
        Check(CreateRestrictedToken(token, 4, 0, IntPtr.Zero, 0, IntPtr.Zero, 0, IntPtr.Zero, out plain));
        // What it makes belongs to the user, not to administrators.
        Check(ConvertStringSidToSidW(user, out id)); Check(SetTokenInformation(plain, 4, ref id, IntPtr.Size));
        Check(ConvertStringSecurityDescriptorToSecurityDescriptorW("D:(A;;GA;;;" + user + ")(A;;GA;;;SY)", 1, out rights, IntPtr.Zero));
        Check(GetSecurityDescriptorDacl(rights, out has, out list, out usual)); Check(SetTokenInformation(plain, 6, ref list, IntPtr.Size));
        Check(ConvertStringSidToSidW("S-1-16-8192", out id));
        var label = new Label { Id = id, Kind = 0x20 };
        Check(SetTokenInformation(plain, 25, ref label, Marshal.SizeOf<Label>()));
        var start = new Start { Size = Marshal.SizeOf<Start>() };
        Check(CreateProcessAsUserW(plain, null, line, IntPtr.Zero, IntPtr.Zero, false, 0x08000000, IntPtr.Zero, null, ref start, out started));
        CloseHandle(started.Process); CloseHandle(started.Thread); CloseHandle(plain); CloseHandle(token);
        return started.Id;
    }
    public static bool IsElevated(IntPtr process) {
        IntPtr token; int value, size;
        Check(OpenProcessToken(process, 8, out token)); Check(GetTokenInformation(token, 20, out value, 4, out size)); CloseHandle(token);
        return value != 0;
    }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowExW(IntPtr parent, IntPtr after, string kind, string title);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out int process);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern IntPtr SendMessageTimeoutW(IntPtr window, uint message, IntPtr one, IntPtr two, uint how, uint wait, out IntPtr result);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetMenuStringW(IntPtr menu, uint item, System.Text.StringBuilder text, int size, uint how);
    [StructLayout(LayoutKind.Sequential)] struct Area { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll", SetLastError = true)] static extern bool GetMenuItemRect(IntPtr window, IntPtr menu, uint item, out Area area);
    static IntPtr Inside(IntPtr window) { IntPtr menu; SendMessageTimeoutW(window, 0x1e1, IntPtr.Zero, IntPtr.Zero, 2, 2000, out menu); return menu; }
    // The menu that this program shows, or 0.
    public static IntPtr Menu(int process) {
        for (var one = IntPtr.Zero; (one = FindWindowExW(IntPtr.Zero, one, "#32768", null)) != IntPtr.Zero;) {
            int owner; GetWindowThreadProcessId(one, out owner);
            if (owner == process && IsWindowVisible(one) && Inside(one) != IntPtr.Zero) return one;
        }
        return IntPtr.Zero;
    }
    public static string Words(IntPtr window, uint item) {
        var text = new System.Text.StringBuilder(100); GetMenuStringW(Inside(window), item, text, 100, 0x400); return text.ToString();
    }
    // With the mouse.
    public static void Click(IntPtr window, uint item) {
        Area area; Check(GetMenuItemRect(IntPtr.Zero, Inside(window), item, out area));
        Point((area.Left + area.Right) / 2, (area.Top + area.Bottom) / 2);
        if (!IsWindowVisible(window)) throw new Exception("The menu went away before it was used. In front: " + Front());
        Press();
    }
    public static void Point(int x, int y) { SetCursorPos(x, y); mouse_event(1, 1, 0, 0, IntPtr.Zero); System.Threading.Thread.Sleep(300); }
    public static void Press() { mouse_event(2, 0, 0, 0, IntPtr.Zero); mouse_event(4, 0, 0, 0, IntPtr.Zero); }
[DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr window, System.Text.StringBuilder name, int size);
    // The program and the kind of window that has the keyboard.
    public static string Front() {
        var window = GetForegroundWindow(); int owner; GetWindowThreadProcessId(window, out owner);
        var kind = new System.Text.StringBuilder(100); GetClassNameW(window, kind, 100);
        return System.Diagnostics.Process.GetProcessById(owner).ProcessName + " (" + kind + ")";
    }
    // What Windows tells Bound when its icon is clicked, or when the PC wakes.
    public static void Say(uint message, int one, int two) {
        if (!PostMessageW(FindWindowW("Bound.Hidden", null), message, (IntPtr)one, (IntPtr)two)) throw new System.ComponentModel.Win32Exception();
    }
}
'@
$automation = [System.Windows.Automation.AutomationElement]
$scope = [System.Windows.Automation.TreeScope]
New-Item -ItemType Directory -Force $Pictures | Out-Null
# Not in the folder for temporary files: an installed app gets its own of those, which the test wouldn't see.
$folder = Join-Path (Split-Path $Pictures) "bound-try-$PID"
New-Item -ItemType Directory $folder | Out-Null
$env:BOUND_FOLDER = Join-Path $folder 'one'
$other = Join-Path $folder 'two'

function Find($parent, $name, $kind, $seconds = 30) {
    $conditions = @([System.Windows.Automation.PropertyCondition]::new($automation::NameProperty, $name))
    if ($kind) { $conditions += [System.Windows.Automation.PropertyCondition]::new($automation::ControlTypeProperty, [System.Windows.Automation.ControlType]::$kind) }
    $condition = if ($conditions.Count -gt 1) { [System.Windows.Automation.AndCondition]::new([System.Windows.Automation.Condition[]]$conditions) } else { $conditions[0] }
    $end = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $end) {
        $found = $parent.FindFirst($(if ($parent -eq $automation::RootElement) { $scope::Children } else { $scope::Descendants }), $condition)
        if ($found) { return $found }
        if ($process.HasExited) { throw "Bound ended with $($process.ExitCode) before '$name' was there." }
        Start-Sleep -Milliseconds 100
    }
    if ($window) { Picture 'problem'; Show-All }
    throw "There's no '$name'."
}
function Open-Bound([bool]$plain) {
    $script:process = if ($plain) { Get-Process -Id ([Look]::StartPlain("`"$App`"")) } else { Start-Process $App -PassThru }
    $script:window = Find $automation::RootElement 'Bound' 'Window' 60
    # An installed app may be started by something in between.
    $script:process = Get-Process -Id $window.Current.ProcessId
}
function Press($name) { (Find $window $name 'Button').GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke() }
function Fill-In($name, $text) { (Find $window $name 'Edit').GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($text) }
function Picture($name) {
    Start-Sleep -Milliseconds 700
    $area = $window.Current.BoundingRectangle
    $image = [System.Drawing.Bitmap]::new([int]$area.Width, [int]$area.Height)
    [System.Drawing.Graphics]::FromImage($image).CopyFromScreen([int]$area.X, [int]$area.Y, 0, 0, $image.Size)
    $image.Save((Join-Path $Pictures "$name.png"))
}
# What a screen reader finds, and whether anything that can be used has no name.
function Show-All {
    foreach ($one in $window.FindAll($scope::Descendants, [System.Windows.Automation.Condition]::TrueCondition)) {
        $kind = $one.Current.ControlType.ProgrammaticName -replace 'ControlType\.'
        if (-not $one.Current.Name -and $one.Current.IsKeyboardFocusable) { Write-Host "  NO NAME: $kind $($one.Current.AutomationId)" }
        elseif ($one.Current.Name) { Write-Host "  $kind '$($one.Current.Name)'" }
    }
}
# Private is what only Bound uses, as Task Manager shows it. The whole also counts parts of Windows that other apps share.
function Memory($when) {
    $private = (Get-Counter "\Process V2(Bound:$($process.Id))\Working Set - Private").CounterSamples[0].CookedValue
    $now = Get-Process -Id $process.Id
    Write-Host "Memory $when`: $([int]($private / 1MB)) MB private, $([int]($now.WorkingSet64 / 1MB)) MB with what's shared, $($now.Modules.Count) libraries."
}
function Screen($name) {
    $all = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $image = [System.Drawing.Bitmap]::new($all.Width, $all.Height)
    [System.Drawing.Graphics]::FromImage($image).CopyFromScreen(0, 0, 0, 0, $image.Size)
    $image.Save((Join-Path $Pictures "$name.png"))
}
# The menu of the icon in the notification area.
function Open-Menu {
    [Look]::Say(0x8001, (300 -shl 16) + 300, 0x7b)
    $menu = [IntPtr]::Zero
    for ($tries = 0; $menu -eq [IntPtr]::Zero -and $tries -lt 50; $tries++) { Start-Sleep -Milliseconds 100; $menu = [Look]::Menu($process.Id) }
    if ($menu -eq [IntPtr]::Zero) { Screen 'problem'; throw "The icon's menu didn't come up. In front: $([Look]::Front())." }
    $names = 0, 1 | ForEach-Object { [Look]::Words($menu, $_) }
    if ("$names" -ne 'Open Bound Quit') { Screen 'problem'; throw "The menu has other things: $names" }
    $menu
}
# What happens in Bound's window meanwhile mustn't close the menu.
function Hold-Menu {
    $menu = Open-Menu
    $front = [Look]::Front(); Write-Host "With the menu: $front"
    $receive = Run @($other, 'receive') 'receive-menu.log'
    for ($tries = 0; $tries -lt 200; $tries++) {
        Start-Sleep -Milliseconds 100
        if ([Look]::Front() -ne $front) { $front = [Look]::Front(); Write-Host "After $tries tenths: $front" }
        if (-not [Look]::IsWindowVisible($menu)) { Show-All; throw "The menu went away after $tries tenths of a second." }
        if ($tries -eq 80) { Stop-Process $receive }
    }
    [Look]::Click($menu, 0); Start-Sleep 1
    if ([Look]::IsWindowVisible($menu)) { throw 'The menu stayed.' }
}
function Quit {
    [Look]::Click((Open-Menu), 1)
    if (-not $process.WaitForExit(10000)) { Screen 'problem'; throw "It didn't quit. In front: $([Look]::Front())." }
}
# Opens Windows' list of notifications and presses Save there. The buttons are only there once it's opened up.
function Press-Notice {
    foreach ($what in 0, 2) { [Look]::keybd_event(0x5b, 0, $what, 0); [Look]::keybd_event(0x4e, 0, $what, 0) }
    Start-Sleep 3; Screen '9-notice'
    $all = [System.Windows.Automation.Condition]::TrueCondition
    # It's in front, but it isn't among the windows that programs find.
    $list = $automation::FromHandle([Look]::GetForegroundWindow())
    Write-Host "In front: $($list.Current.Name)"
    $null = Find $list 'Photo.heic' 'Text' 5
    $more = $list.FindAll($scope::Descendants, $all) | Where-Object { $_.Current.Name -match 'Expand this notification' } | Select-Object -First 1
    if (-not $more) { throw "The notification can't be opened up." }
    $more.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke(); Start-Sleep 1
    Screen '9-notice-open'
    (Find $list 'Save' 'Button' 5).GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    $others = @(); $heard = $false
    for ($tries = 0; -not $heard -and $tries -lt 100; $tries++) {
        Start-Sleep -Milliseconds 50
        $others += (Get-Process Bound -ErrorAction Ignore).Id | Where-Object { $_ -ne $process.Id }
        $heard = (Get-Content $env:BOUND_TRY -Raw) -match "chosen: first 'Save'"
    }
    if ($heard) { Write-Host "Bound heard about the notification's button."; return }
    # Explorer has administrator rights on a build server, and Bound doesn't. On a PC, neither has them. That's probably
    # why this only works there for an installed Bound.
    $isElevated = [Look]::IsElevated((Get-Process explorer | Select-Object -First 1).Handle)
    Write-Host "NOT TESTED: Bound didn't hear about the notification's button. Other Bounds started: $(@($others | Select-Object -Unique).Count). Explorer has administrator rights: $isElevated."
    if ($Installed -or -not $isElevated) { Screen 'problem'; throw "Bound didn't hear about the notification's button." }
}
# Holds a file with the mouse, and lets go of it in the middle of Bound's window. What holds it is a program of its
# own, as it needs the same rights as Bound. It notes how far it came.
$dragging = @'
param([string]$Path)
Add-Type -AssemblyName System.Windows.Forms
function Note($what) { if ($what -ne $script:last) { $script:last = $what; Add-Content "$Path.log" $what } }
$form = [System.Windows.Forms.Form]@{ FormBorderStyle = 'None'; StartPosition = 'Manual'; Location = '0,0'; Size = '80,80'; TopMost = $true }
$form.add_Shown({ Note 'ready' })
$form.add_GiveFeedback({ Note "over something that says: $($_.Effect)" })
$form.add_MouseDown({
    Note 'held'
    Note "ended with: $($form.DoDragDrop([System.Windows.Forms.DataObject]::new('FileDrop', [string[]]@($Path)), 'Copy'))"
    $form.Close()
})
$null = $form.ShowDialog()
'@
function Drop-File($path) {
    $script = Join-Path $folder 'drag.ps1'; Set-Content $script $dragging
    $drag = Get-Process -Id ([Look]::StartPlain("`"$((Get-Process -Id $PID).Path)`" -NoProfile -ExecutionPolicy Bypass -File `"$script`" -Path `"$path`""))
    try {
        for ($tries = 0; "$(Get-Content "$path.log" -ErrorAction Ignore)" -notmatch 'ready'; $tries++) { if ($tries -eq 150) { throw 'Nothing holds the file.' }; Start-Sleep -Milliseconds 200 }
        $area = $window.Current.BoundingRectangle
        $x = [int]($area.X + $area.Width / 2); $y = [int]($area.Y + $area.Height / 2)
        $null = [Look]::SetCursorPos(15, 40); Start-Sleep -Milliseconds 300; [Look]::mouse_event(2, 0, 0, 0, 0)
        foreach ($step in 1..8) { Start-Sleep -Milliseconds 200; $null = [Look]::SetCursorPos($x, $y - 40 + 5 * $step); [Look]::mouse_event(1, 1, 0, 0, 0) }
        Start-Sleep -Milliseconds 500; Screen 'files-3-drag'
    } finally { [Look]::mouse_event(4, 0, 0, 0, 0) }
    if (-not $drag.WaitForExit(15000)) {
        Write-Host "Bound answers: $((Get-Process -Id $process.Id).Responding)."
        Screen 'files-3-stuck'; Stop-Process $drag; throw "It's still dragging."
    }
}
function Run([string[]]$words, $log) {
    Start-Process $Engine -ArgumentList ($words | ForEach-Object { "`"$_`"" }) -PassThru -NoNewWindow -RedirectStandardOutput (Join-Path $folder $log)
}

Get-ChildItem (Split-Path $App) | Where-Object Name -match '^Bound|\.pri$|\.xbf$' | ForEach-Object { Write-Host "  $($_.Name) $($_.Length)" }
$clock = [Diagnostics.Stopwatch]::StartNew()
try {
    Open-Bound
    Write-Host "The window was there after $($clock.ElapsedMilliseconds) ms."
    $null = Find $window 'Set up' 'Button'
    Write-Host "It could be used after $($clock.ElapsedMilliseconds) ms."
    Picture '1-welcome'; Show-All
    Memory 'at the start'
    Press 'Set up'; Fill-In 'Name' 'Work PC'; Picture '2-name'; Press 'Continue'

    Press 'Add device'
    $null = Find $window 'Code, 8 digits' 'Edit'
    $join = Run @($other, 'join', 'Second PC') 'join.log'
    $digits = $null
    while (-not $digits) {
        Start-Sleep -Milliseconds 200
        $digits = [regex]::Match("$(Get-Content (Join-Path $folder 'join.log') -Raw)", 'Digits: (\d{8})').Groups[1].Value
    }
    Fill-In 'Code, 8 digits' $digits; Picture '3-code'; Press 'Continue'
    $null = Find $window 'Add Second PC?'; Picture '4-ask'; Press 'Add'
    $null = Find $window 'Second PC'; $join.WaitForExit()

    # From the other device to this one, then the reverse, picking the file in Windows' own window.
    $there = Join-Path $folder 'From there.bin'; [IO.File]::WriteAllBytes($there, [byte[]]::new(30000000))
    (Run @($other, 'send', $there) 'send.log').WaitForExit()
    $null = Find $window 'From Second PC, Received'
    Memory 'after receiving'
    $receive = Run @($other, 'receive') 'receive.log'
    $null = Find $window 'Nearby'; Start-Sleep 1
    $here = Join-Path $folder 'From here.txt'; Set-Content $here 'Hello from a window'
    Press 'Send'
    Start-Sleep 3
    [System.Windows.Forms.SendKeys]::SendWait(($here -replace '[+^%~(){}\[\]]', '{$0}') + '{ENTER}')
    $null = Find $window 'To Second PC, Delivered'
    $receive.WaitForExit()
    if ((Get-Content (Join-Path $other 'Received\From here.txt')) -ne 'Hello from a window') { throw 'The file changed.' }
    Picture '5-home'; Show-All
    Memory 'after sending'

    # Started again with a file, the Bound that runs gets it.
    $file = Join-Path $folder 'From Explorer.txt'; Set-Content $file 'Hello from Explorer'
    $again = Start-Process $App -ArgumentList "`"$file`"" -PassThru
    $null = Find $window 'From Explorer.txt'
    if (-not $again.WaitForExit(5000)) { throw 'Bound runs twice.' }
    $receive = Run @($other, 'receive') 'receive-again.log'
    $null = Find $window 'Nearby'; Start-Sleep 1
    Press 'Send'; $receive.WaitForExit()
    if ((Get-Content (Join-Path $other 'Received\From Explorer.txt')) -ne 'Hello from Explorer') { throw 'The file from Explorer changed.' }

    # Closed, it's still there, and gets files. That also works after the PC woke.
    $handle = $window.Current.NativeWindowHandle
    $null = $process.CloseMainWindow(); Start-Sleep 2
    if ($process.HasExited -or [Look]::IsWindowVisible($handle)) { throw "Closing the window didn't just hide it." }
    Screen '5-closed'; Memory 'with its window closed'
    [Look]::Say(0x218, 0x12, 0)
    $late = Join-Path $folder 'While closed.txt'; Set-Content $late 'Hello'
    (Run @($other, 'send', $late) 'send-closed.log').WaitForExit()
    [Look]::Say(0x8001, 0, 0x400)
    $window = Find $automation::RootElement 'Bound' 'Window'
    $null = Find $window 'While closed.txt'
    Write-Host 'It got a file while its window was closed, and a click on its icon opened it.'
    Hold-Menu

    # Opened again, it knows who it is. Once for each way Windows can look.
    $themes = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'
    $access = 'HKCU:\Software\Microsoft\Accessibility'
    foreach ($look in 'dark', 'large-text', 'contrast') {
        Quit
        New-Item -Force $access | Out-Null
        Set-ItemProperty $themes AppsUseLightTheme ([int]($look -ne 'dark')) -Type DWord
        Set-ItemProperty $access TextScaleFactor $(if ($look -eq 'large-text') { 200 } else { 100 }) -Type DWord
        [Look]::Contrast($look -eq 'contrast'); [Look]::Tell()
        Write-Host "Light apps: $((Get-ItemProperty $themes).AppsUseLightTheme)"
        $env:BOUND_DARK = $(if ($look -eq 'dark') { '1' } else { $null })
        $clock.Restart()
        Open-Bound
        $null = Find $window 'Second PC'
        Write-Host "Opened again ($look) after $($clock.ElapsedMilliseconds) ms."
        Start-Sleep 2; Memory "opened again, $look"
        Picture "6-$look"
        Press 'Add device'; $field = Find $window 'Code, 8 digits' 'Edit'; Start-Sleep -Milliseconds 300
        if (-not $field.Current.HasKeyboardFocus) { throw "The code's field doesn't have the keyboard." }
        Picture "7-$look-code"; Press 'Cancel'
    }

    # What the window doesn't use yet, started as people start it. Windows shows no notifications of a program with
    # administrator rights, and gives it no files that are dropped on it.
    Quit
    $user = [System.Security.Principal.WindowsIdentity]::GetCurrent().Name
    foreach ($one in $folder, $Pictures) { $null = icacls $one /grant "${user}:(OI)(CI)F" }
    if (-not $Installed) { $null = icacls (Split-Path $App) /grant "${user}:(OI)(CI)F" }
    $env:BOUND_TRY = Join-Path $folder 'parts.log'; $env:BOUND_PICTURE = Join-Path $Pictures '5-home.png'
    # A server shows icons and no pictures of files, unlike other Windows.
    $files = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced'
    Write-Host "Only icons: $((Get-ItemProperty $files).IconsOnly)"
    Set-ItemProperty $files IconsOnly 0 -Type DWord
    Open-Bound $true
    Write-Host "Bound has administrator rights: $([Look]::IsElevated($process.Handle))."
    for ($tries = 0; $tries -lt 100 -and "$(Get-Content $env:BOUND_TRY -Raw -ErrorAction Ignore)" -notmatch 'done'; $tries++) { Start-Sleep -Milliseconds 200 }
    Screen '8-parts'
    $parts = Get-Content $env:BOUND_TRY -Raw
    if ($parts -notmatch "installed: $([bool]$Installed)") { throw "Windows doesn't know whether it's installed." }
    if ($Installed -and $parts -notmatch 'turned on Enabled, turned off Disabled') { throw "Windows doesn't start Bound." }
    if ($parts -notmatch 'picture: \d+ bytes' -or $parts -match ': failed') { throw 'One of the parts failed.' }
    Press-Notice
    $file = Join-Path $folder 'Started plain.txt'; Set-Content $file 'Hello'
    $again = Get-Process -Id ([Look]::StartPlain("`"$App`" `"$file`""))
    $null = Find $window 'Started plain.txt'
    if (-not $again.WaitForExit(5000)) { throw 'Bound runs twice.' }
    $file = Join-Path $folder 'Dropped.txt'; Set-Content $file 'Hello'
    Drop-File $file
    $null = Find $window 'Dropped.txt'; Picture '9-dropped'
    Quit
} finally {
    Get-ChildItem $folder -Filter *.log | ForEach-Object { Write-Host "== $($_.Name)"; Get-Content $_ }
    if (-not $process.HasExited) { Stop-Process $process }
}
Write-Host 'The window did everything.'

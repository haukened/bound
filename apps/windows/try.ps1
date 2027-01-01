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
    public static void Close(IntPtr window) { PostMessageW(window, 0x10, IntPtr.Zero, IntPtr.Zero); }
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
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
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint what, int x, int y, uint data, IntPtr extra);
    [DllImport("user32.dll")] public static extern void keybd_event(byte key, byte scan, uint what, IntPtr extra);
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
    [DllImport("user32.dll")] static extern int GetMenuItemCount(IntPtr menu);
    [DllImport("user32.dll")] static extern uint GetMenuState(IntPtr menu, uint item, uint how);
    // All of its lines, from the top. What can't be chosen has a - in front.
    public static string[] Words(IntPtr window) {
        var menu = Inside(window); var all = new string[GetMenuItemCount(menu)];
        for (var item = 0; item < all.Length; item++) {
            var text = new System.Text.StringBuilder(200); GetMenuStringW(menu, (uint)item, text, 200, 0x400);
            all[item] = (text.Length > 0 && (GetMenuState(menu, (uint)item, 0x400) & 3) != 0 ? "-" : "") + text;
        }
        return all;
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
    public static bool IsThere() { return FindWindowW("Bound.Hidden", null) != IntPtr.Zero; }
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
# The first whose name is like this.
function Find-Like($pattern, $kind = 'Button', $seconds = 30) {
    $condition = [System.Windows.Automation.PropertyCondition]::new($automation::ControlTypeProperty, [System.Windows.Automation.ControlType]::$kind)
    $end = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $end) {
        foreach ($one in $window.FindAll($scope::Descendants, $condition)) { try { if ($one.Current.Name -match $pattern) { return $one } } catch {} }
        Start-Sleep -Milliseconds 100
    }
    Picture 'problem'; Show-All
    throw "There's nothing like '$pattern'."
}
# Until no button's name is like this.
function Wait-Gone($pattern) {
    $condition = [System.Windows.Automation.PropertyCondition]::new($automation::ControlTypeProperty, [System.Windows.Automation.ControlType]::Button)
    for ($tries = 0; $tries -lt 50; $tries++) {
        $left = @($window.FindAll($scope::Descendants, $condition) | Where-Object { $_.Current.Name -match $pattern })
        if (-not $left) { return }
        Start-Sleep -Milliseconds 100
    }
    Picture 'problem'; throw "'$pattern' is still there."
}
function Find-Id($id) {
    $found = $null
    for ($tries = 0; -not $found -and $tries -lt 100; $tries++) {
        Start-Sleep -Milliseconds 100
        $found = $window.FindFirst($scope::Descendants, [System.Windows.Automation.PropertyCondition]::new($automation::AutomationIdProperty, $id))
    }
    if (-not $found) { Picture 'problem'; Show-All; throw "There's no $id." }
    $found
}
function Use($button) {
    for ($tries = 0; -not $button.Current.IsEnabled -and $tries -lt 100; $tries++) { Start-Sleep -Milliseconds 100 }
    if (-not $button.Current.IsEnabled) { Picture 'problem'; throw "'$($button.Current.Name)' can't be pressed." }
    $pattern = $null
    foreach ($kind in 'InvokePattern', 'SelectionItemPattern', 'TogglePattern') {
        if (-not $button.TryGetCurrentPattern(([type]"System.Windows.Automation.$kind")::Pattern, [ref]$pattern)) { continue }
        switch ($kind) { InvokePattern { $pattern.Invoke() } SelectionItemPattern { $pattern.Select() } TogglePattern { $pattern.Toggle() } }
        return
    }
    throw "'$($button.Current.Name)' can't be used."
}
function Press($name) { Use (Find $window $name 'Button') }
# Something in a menu that's open. Menus have a window of their own.
function Choose($name) {
    $ours = [System.Windows.Automation.PropertyCondition]::new($automation::ProcessIdProperty, $process.Id)
    $called = [System.Windows.Automation.PropertyCondition]::new($automation::NameProperty, $name)
    for ($tries = 0; $tries -lt 50; $tries++) {
        Start-Sleep -Milliseconds 100
        foreach ($one in $automation::RootElement.FindAll($scope::Children, $ours)) {
            foreach ($found in $one.FindAll($scope::Descendants, $called)) {
                if ($found.Current.ControlType -ne [System.Windows.Automation.ControlType]::Text -and $found.Current.ControlType -ne [System.Windows.Automation.ControlType]::Button) { Use $found; return }
            }
        }
    }
    Screen 'problem'; throw "There's no '$name' in the menu."
}
function Is-On($name) { (Find $window $name 'Button').GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Current.ToggleState -eq 'On' }
function Switch-To($name, [bool]$on) {
    if ((Is-On $name) -ne $on) { Press $name }
    for ($tries = 0; $tries -lt 100; $tries++) { if ((Is-On $name) -eq $on) { return }; Start-Sleep -Milliseconds 100 }
    Picture 'problem'; throw "'$name' didn't change."
}
function Fill-In($name, $text) { (Find $window $name 'Edit').GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($text) }
# Types into Windows' own window for files, which is in front then.
function Type-Path($path) {
    Start-Sleep 3
    [System.Windows.Forms.SendKeys]::SendWait(($path -replace '[+^%~(){}\[\]]', '{$0}') + '{ENTER}')
}
function Digits($log) {
    for ($tries = 0; $tries -lt 100; $tries++) {
        Start-Sleep -Milliseconds 200
        $digits = [regex]::Match("$(Get-Content (Join-Path $folder $log) -Raw -ErrorAction Ignore)", 'Digits: (\d{8})').Groups[1].Value
        if ($digits) { return $digits }
    }
    throw 'The other device shows no digits.'
}
# Waits for the other device, which ends by itself.
function Wait-For($other) { if (-not $other.WaitForExit(60000)) { Picture 'problem'; throw 'The other device is still busy.' } }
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
        if (-not $one.Current.Name -and $one.Current.IsKeyboardFocusable) { $script:unnamed = $true; Write-Host "  NO NAME: $kind $($one.Current.AutomationId)" }
        elseif ($one.Current.Name) { Write-Host "  $kind '$($one.Current.Name)'" }
    }
}
# Every screen that's always there, as it looks now.
function Look-Around($look) {
    function Keep($name) { Picture "$look-$name"; Write-Host "$look, $name`:"; Show-All; if ($look -eq 'light') { Memory "on $name" } }
    Keep '1-home'
    Press 'History'; $null = Find $window 'Today' 'Text'; Keep '2-history'
    Use (Find-Like '^From here.txt,'); $null = Find $window 'To Second PC' 'Text'; Keep '3-file'; Press 'Back'; $null = Find $window 'Today' 'Text'; Press 'Back'
    Press 'Devices'; $null = Find $window 'This PC' 'Text'; Keep '4-devices'
    Use (Find-Like '^Second PC'); $null = Find $window 'Last contact' 'Text'; Keep '5-device'
    # Escape goes back too.
    [System.Windows.Forms.SendKeys]::SendWait('{ESC}'); $null = Find $window 'This PC' 'Text'
    Press 'Add a device'; $null = Find-Like '^Pairing code' 'Image'; Start-Sleep 1; Keep '6-qr'
    Press 'Use a code instead'; $null = Find $window 'Enter this code'; Start-Sleep 1; Keep '7-digits'
    Press 'Enter a code'; $field = Find $window 'Code, 8 digits' 'Edit'; Start-Sleep -Milliseconds 500
    if (-not $field.Current.HasKeyboardFocus) {
        $has = $automation::FocusedElement.Current; Picture "$look-no-keyboard"
        $script:wrong += "$look`: the code's field doesn't have the keyboard, but $($has.ControlType.ProgrammaticName) '$($has.Name)'. In front: $([Look]::Front())."
    }
    Fill-In 'Code, 8 digits' '123'; Keep '8-typing'; Press 'Cancel'; $null = Find $window 'This PC' 'Text'; Press 'Back'
    Press 'Settings'; $null = Find-Like '^Files expire after'; Keep '9-settings'
    Press 'Licenses'; $null = Find $window '.NET' 'Text'; Keep '13-licenses'; Press 'Back'
    Press 'Share log'; $null = Find-Like 'Bound \d' 'Text'; Keep '14-log'; Press 'Back'; Press 'Back'
    Start-Process $App -ArgumentList "`"$toShow`""; $null = Find $window 'Send to' 'Text'; Keep '10-send'; Press 'Cancel'
    Press 'People'; $null = Find $window 'People' 'Text'; Keep '11-people'; Use (Find-Like '^Kim'); $null = Find $window 'Sends through' 'Text'; Keep '12-person'; Press 'Back'; Press 'Back'
}
# Private is what only Bound uses, as Task Manager shows it. The whole also counts parts of Windows that other apps share.
# With a limit, more than that is wrong.
function Memory($when, $most) {
    # Right after something else started or ended, Windows may have no numbers.
    for ($tries = 0; -not $counted; $tries++) {
        try { $counted = Get-Counter "\Process V2(Bound:$($process.Id))\Working Set - Private" } catch { if ($tries -eq 5) { throw }; Start-Sleep 1 }
    }
    $private = $counted.CounterSamples[0].CookedValue
    $now = Get-Process -Id $process.Id
    Write-Host "Memory $when`: $([int]($private / 1MB)) MB private, $([int]($now.PrivateMemorySize64 / 1MB)) MB asked for, $([int]($now.WorkingSet64 / 1MB)) MB with what's shared, $($now.Modules.Count) libraries, $($now.Threads.Count) threads."
    if ($most -and $private -gt $most) { $script:wrong += "Bound needs $([int]($private / 1MB)) MB $when." }
}
function Is-Open { $null -ne $automation::RootElement.FindFirst($scope::Children, [System.Windows.Automation.PropertyCondition]::new($automation::ProcessIdProperty, $process.Id)) }
# Once nothing happens after its window was closed, Bound ends and starts again without it, which gives back what the
# window needed.
function Wait-Again {
    if (-not $process.WaitForExit(90000)) { Screen 'problem'; throw "Bound didn't start again without its window." }
    for ($tries = 0; -not ($new = Get-Process Bound -ErrorAction Ignore) -or -not [Look]::IsThere(); $tries++) {
        if ($tries -eq 100) { Screen 'problem'; throw 'Bound ended after its window was closed.' }
        Start-Sleep -Milliseconds 200
    }
    $script:process = $new | Select-Object -First 1
    Write-Host "Bound was away for less than $(200 * ($tries + 1)) ms."
    Start-Sleep 5
    if (Is-Open) { Screen 'problem'; throw 'Bound opened its window again.' }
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
    $menu
}
# Opens the menu, and chooses the line that starts with this.
function Use-Menu($what) {
    $menu = Open-Menu; $lines = [Look]::Words($menu)
    $place = 0; while ($place -lt $lines.Count -and -not $lines[$place].StartsWith($what)) { $place++ }
    if ($place -eq $lines.Count) { Screen 'problem'; throw "The menu has no '$what': $($lines -join ' | ')" }
    [Look]::Click($menu, $place)
}
# What the menu has has to be this. Escape closes it.
function Check-Menu([string[]]$expected, $name) {
    $lines = @()
    # The engine may be a moment behind.
    for ($tries = 0; $tries -lt 20 -and ($lines -join "`n") -ne ($expected -join "`n"); $tries++) {
        Start-Sleep -Milliseconds 300; $menu = Open-Menu; $lines = [Look]::Words($menu)
        if ($name) { Screen $name }
        [System.Windows.Forms.SendKeys]::SendWait('{ESC}'); Start-Sleep -Milliseconds 300
    }
    if (($lines -join "`n") -ne ($expected -join "`n")) { $script:wrong += "The menu is '$($lines -join ' | ')' instead of '$($expected -join ' | ')'." }
}
# Presses what opens one of Windows' own windows, which is in front then, and closes that again.
function Look-At-Theirs($button, $name) {
    $ours = [Look]::GetForegroundWindow(); Press $button
    for ($tries = 0; [Look]::GetForegroundWindow() -eq $ours -and $tries -lt 75; $tries++) { Start-Sleep -Milliseconds 200 }
    # It fills itself bit by bit.
    Start-Sleep 5; Screen $name; Write-Host "$name, in front: $([Look]::Front())"
    if ([Look]::GetForegroundWindow() -eq $ours) { $script:wrong += "'$button' opened nothing."; Show-All; return }
    # Escape closes the one for printing. The one for sharing needs more.
    $theirs = [Look]::GetForegroundWindow()
    for ($tries = 0; [Look]::GetForegroundWindow() -eq $theirs -and $tries -lt 6; $tries++) {
        if ($tries -lt 2) { [System.Windows.Forms.SendKeys]::SendWait('{ESC}') } else { [Look]::Close($theirs) }
        Start-Sleep 1
    }
    if ([Look]::GetForegroundWindow() -eq $theirs) { Screen "$name-stays"; $script:wrong += "$name stays. In front: $([Look]::Front())." }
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
    [Look]::Click($menu, [Look]::Words($menu).IndexOf('Open Bound')); Start-Sleep 1
    if ([Look]::IsWindowVisible($menu)) { throw 'The menu stayed.' }
}
function Quit {
    Use-Menu 'Quit'
    if (-not $process.WaitForExit(10000)) { Screen 'problem'; throw "It didn't quit. In front: $([Look]::Front())." }
}
# Opens Windows' list of notifications and presses Save in the one about a file. The buttons are only there once it's
# opened up. Returns whether Bound heard of it.
function Press-Notice($name) {
    for ($tries = 0; $tries -lt 3; $tries++) {
        foreach ($what in 0, 2) { [Look]::keybd_event(0x5b, 0, $what, 0); [Look]::keybd_event(0x4e, 0, $what, 0) }
        Start-Sleep 3
        # It's in front, but it isn't among the windows that programs find.
        $list = $automation::FromHandle([Look]::GetForegroundWindow())
        if ($list.Current.Name -match 'otification') { break }
    }
    Screen '9-notice'; Write-Host "In front: $($list.Current.Name)"
    $null = Find $list 'From Second PC' 'Text' 5; $null = Find $list "$name, TXT, 7 bytes" 'Text' 5
    $more = $list.FindAll($scope::Descendants, [System.Windows.Automation.Condition]::TrueCondition) | Where-Object { $_.Current.Name -match 'Expand this notification' } | Select-Object -First 1
    if (-not $more) { throw "The notification can't be opened up." }
    $more.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke(); Start-Sleep 1
    Screen '9-notice-open'; $null = Find $list 'Decline' 'Button' 5
    (Find $list 'Save' 'Button' 5).GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    $others = @(); $saved = Join-Path $env:BOUND_FOLDER "Received\$name"
    for ($tries = 0; -not (Test-Path $saved) -and $tries -lt 100; $tries++) {
        Start-Sleep -Milliseconds 50
        $others += (Get-Process Bound -ErrorAction Ignore).Id | Where-Object { $_ -ne $process.Id }
    }
    [System.Windows.Forms.SendKeys]::SendWait('{ESC}')
    if (Test-Path $saved) { Write-Host "The notification's button saved the file."; return $true }
    # Explorer has administrator rights on a build server, and Bound doesn't. On a PC, neither has them. That's probably
    # why this only works there for an installed Bound.
    $isElevated = [Look]::IsElevated((Get-Process explorer | Select-Object -First 1).Handle)
    Write-Host "NOT TESTED: Bound didn't hear about the notification's button. Other Bounds started: $(@($others | Select-Object -Unique).Count). Explorer has administrator rights: $isElevated."
    if ($Installed -or -not $isElevated) { Screen 'problem'; throw "Bound didn't hear about the notification's button." }
    $false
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
$script:unnamed = $false
# What went wrong, without keeping the rest from being tried.
$wrong = @()
$mostClosed = 40MB
# Windows Server shows only icons unless it's told otherwise. Other Windows show small pictures of files.
$explorer = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced'
Write-Host "Explorer shows only icons: $((Get-ItemProperty $explorer).IconsOnly)"
Set-ItemProperty $explorer IconsOnly 0 -Type DWord
$toShow = Join-Path $folder 'Picture.png'
$image = [System.Drawing.Bitmap]::new(900, 600); $paint = [System.Drawing.Graphics]::FromImage($image)
$paint.Clear([System.Drawing.Color]::SteelBlue); $paint.FillEllipse([System.Drawing.Brushes]::Gold, 300, 150, 300, 300); $image.Save($toShow)
$clock = [Diagnostics.Stopwatch]::StartNew()
# TEMPORARY: where Bound ends if Windows changes its colors meanwhile.
$dumps = Join-Path $folder 'dumps'; $null = New-Item -ItemType Directory $dumps
$keep = 'HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps\Bound.exe'
$null = New-Item -Force $keep; Set-ItemProperty $keep DumpFolder $dumps; Set-ItemProperty $keep DumpType 2 -Type DWord; Set-ItemProperty $keep DumpCount 4 -Type DWord
$usual = $env:BOUND_FOLDER; $env:BOUND_FOLDER = Join-Path $folder 'colors'; $ended = 0
[Look]::Contrast($true); [Look]::Tell(); Start-Sleep 3
foreach ($round in 1..24) {
    [Look]::Contrast($round % 2 -eq 0); if ($round % 3) { [Look]::Tell() }
    Start-Sleep -Milliseconds (($round % 4) * 150)
    $started = Start-Process $App -PassThru; $clock.Restart()
    while (-not $started.HasExited -and -not $started.MainWindowHandle -and $clock.ElapsedMilliseconds -lt 15000) { Start-Sleep -Milliseconds 50; $started.Refresh() }
    # An installed app may be started by something in between.
    if ($started.HasExited -and -not $started.ExitCode) { $started = Get-Process Bound -ErrorAction Ignore | Select-Object -First 1 }
    if (-not $started) { Write-Host "COLORS ${round}: it's gone"; $ended++; continue }
    $there = $clock.ElapsedMilliseconds
    # While the window is open too.
    if (-not $started.HasExited -and $round -gt 12) { foreach ($on in ($round % 2), (1 - $round % 2)) { [Look]::Contrast([bool]$on); [Look]::Tell(); Start-Sleep -Milliseconds 400 } }
    Start-Sleep 1
    if ($started.HasExited) { $ended++; Write-Host ("COLORS ${round}: ended with {0:x} after $there ms" -f $started.ExitCode) } else { Write-Host "COLORS ${round}: there after $there ms"; Stop-Process $started; $started.WaitForExit() }
}
Write-Host "COLORS ended $ended times."
Get-Content "$($env:BOUND_FOLDER)-crash.log" -ErrorAction Ignore | ForEach-Object { Write-Host "COLORS $_" }
$env:BOUND_FOLDER = $usual; [Look]::Contrast($false); [Look]::Tell(); Start-Sleep 5
$cdb = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\Debuggers\x64\cdb.exe' -ErrorAction Ignore
Write-Host "COLORS cdb: $cdb, dumps: $((Get-ChildItem $dumps).Count)"
if ($cdb) { Get-ChildItem $dumps | Select-Object -First 2 | ForEach-Object { & $cdb -z $_.FullName -y "srv*$folder\symbols*https://msdl.microsoft.com/download/symbols" -c '.ecxr; !analyze -v; k 60; ~*k 30; q' 2>&1 | Select-Object -First 700 | ForEach-Object { Write-Host "DUMP $_" } } }
Remove-Item $keep; Remove-Item -Recurse $dumps, (Join-Path $folder 'symbols') -ErrorAction Ignore
$clock.Restart()
try {
    Open-Bound
    Write-Host "The window was there after $($clock.ElapsedMilliseconds) ms."
    $null = Find $window 'Set up' 'Button'
    Write-Host "It could be used after $($clock.ElapsedMilliseconds) ms."
    Picture 'setup-1'; Show-All
    Memory 'at the start'
    Check-Menu '-Not set up', '', 'Open Bound', 'Quit'

    # Getting devices back finds typos before it asks anyone, and says when a relay doesn't answer.
    Press 'Use recovery key'; $null = Find $window 'Enter your 24 words' 'Text'
    Fill-In 'Recovery key' ('abandon ' * 24); Press 'Continue'; $null = Find $window 'Recovery key, Wrong words' 'Edit'; Picture 'recover-1-words'; Show-All
    Fill-In 'Recovery key, Wrong words' ('abandon ' * 23 + 'art'); Press 'Continue'
    $null = Find $window "Enter your relay's address" 'Text'; Fill-In 'Address' 'not an address'; Press 'Continue'
    $null = Find $window 'Address, Not an address' 'Edit'; Picture 'recover-2-address'; Show-All
    Fill-In 'Address, Not an address' '127.0.0.1:9'; Press 'Continue'
    $null = Find $window 'Relay offline'; Picture 'recover-3-offline'; Use (Find-Id 'CloseButton')
    Press 'Back'; $null = Find $window 'Enter your 24 words' 'Text'; Press 'Back'
    Press 'Set up'; Fill-In 'Name' 'Work PC'; Picture 'setup-2-name'; Press 'Continue'

    # It asks for three of the words, and doesn't take a wrong one.
    $null = Find $window 'Recovery key'
    $words = 1..24 | ForEach-Object { (Find-Id "word-$_").Current.Name -replace '^\d+ ' }
    Picture 'setup-3-words'; Show-All; Press 'Continue'
    $asked = [regex]::Matches((Find-Like '^Enter words' 'Text').Current.Name, '\d+') | ForEach-Object { [int]$_.Value }
    foreach ($number in $asked) { Fill-In "Word $number" $words[$number - 1] }
    Fill-In "Word $($asked[1])" 'wrong'; Press 'Continue'
    $null = Find $window "Word $($asked[1]), Wrong word" 'Edit'; Picture 'setup-4-check'; Show-All
    Fill-In "Word $($asked[1]), Wrong word" $words[$asked[1] - 1]; Press 'Continue'
    $null = Find $window 'Inbox folder'; Switch-To 'Save automatically' $false; Picture 'setup-5-folder'; Show-All; Press 'Continue'
    $null = Find $window 'No devices'; Picture 'setup-6-no-devices'; Show-All

    # Someone may be interfering if the digits are wrong. With the right ones, the device joins.
    Press 'Add a device'; $null = Find-Like '^Pairing code' 'Image'; Press 'Use a code instead'; Press 'Enter a code'
    $join = Run @($other, 'join', 'Second PC') 'join-wrong.log'
    $digits = Digits 'join-wrong.log'
    Fill-In 'Code, 8 digits' ($digits.Substring(0, 7) + (([int]$digits.Substring(7) + 1) % 10))
    $null = Find $window 'Wrong code' 'Text'; Picture 'add-1-warning'; Show-All
    Wait-For $join
    Press 'Start again'
    $join = Run @($other, 'join', 'Second PC') 'join.log'
    Fill-In 'Code, 8 digits' (Digits 'join.log')
    $null = Find $window 'Add Second PC?'; Picture 'add-2-ask'; Show-All; Press 'Add'
    # The last step of setting up, which can wait.
    $null = Find $window 'Add a relay' 'Text'; Fill-In 'Code from your relay' 'Hello'; Press 'Continue'
    $null = Find $window 'Code from your relay, Not a code from a relay' 'Edit'; Picture 'relay-1-code'; Show-All; Press 'Skip'
    $null = Find-Like '^Second PC'; Wait-For $join

    Press 'Settings'; Switch-To 'Debug logging' $true; $null = Find $window 'Off after 24 hours' 'Text'; Press 'Back'

    # From the other device to this one, which asks first. Then the reverse, picking in Windows' own windows.
    $there = Join-Path $folder 'From there.bin'; [IO.File]::WriteAllBytes($there, [byte[]]::new(30000000))
    $send = Run @($other, 'send', $there) 'send.log'
    $null = Find $window 'Save From there.bin' 'Button'; Picture 'files-1-asks'; Show-All
    Check-Menu '-From Second PC', "-From there.bin`tBIN, 28.6 MB", 'Save', 'Decline', '', 'Open Bound', 'Quit' 'menu-1-waiting'
    Press 'Save From there.bin'
    $null = Find-Like '^From there.bin, Received, Second PC'; Wait-For $send
    if ((Get-Item (Join-Path $env:BOUND_FOLDER 'Received\From there.bin')).Length -ne 30000000) { throw 'The file changed.' }
    $unwanted = Join-Path $folder 'Unwanted.txt'; Set-Content $unwanted 'Hello'
    $send = Run @($other, 'send', $unwanted) 'send-unwanted.log'
    $null = Find $window 'Decline Unwanted.txt' 'Button'; Use-Menu 'Decline'; Wait-For $send
    Memory 'after receiving'

    $receive = Run @($other, 'receive') 'receive.log'
    $null = Find-Like '^Second PC.*Nearby'; Start-Sleep 1
    $here = Join-Path $folder 'From here.txt'; Set-Content $here 'Hello from a window'
    Press 'Send'; Choose 'Files'; Type-Path $here
    $null = Find $window 'Send to' 'Text'; Use (Find-Like '^Second PC' 'RadioButton'); Picture 'files-2-send'; Show-All; Press 'Send'
    $null = Find-Like '^From here.txt, Delivered, Second PC'; Wait-For $receive
    if ((Get-Content (Join-Path $other 'Received\From here.txt')) -ne 'Hello from a window') { throw 'The file changed.' }
    $many = Join-Path $folder 'Many'; $null = New-Item -ItemType Directory $many; 1..3 | ForEach-Object { Set-Content (Join-Path $many "$_.txt") $_ }
    $receive = Run @($other, 'receive') 'receive-folder.log'
    $null = Find-Like '^Second PC.*Nearby'; Start-Sleep 1
    Press 'Send'; Choose 'Folder'; Type-Path $many
    # That only went there.
    Start-Sleep 1; [System.Windows.Forms.SendKeys]::SendWait('{ENTER}')
    $null = Find $window 'Send to' 'Text'; $null = Find $window 'Many' 'Text'; Use (Find-Like '^Second PC' 'RadioButton'); Press 'Send'
    $null = Find-Like '^Many, Delivered, Second PC'; Wait-For $receive
    if ((Get-Content (Join-Path $other 'Received\Many\3.txt')) -ne '3') { throw 'The folder changed.' }
    Memory 'after sending'

    # Started again with a file, the Bound that runs gets it.
    $file = Join-Path $folder 'From Explorer.txt'; Set-Content $file 'Hello from Explorer'
    $receive = Run @($other, 'receive') 'receive-again.log'
    $null = Find-Like '^Second PC.*Nearby'; Start-Sleep 1
    $again = Start-Process $App -ArgumentList "`"$file`"" -PassThru
    $null = Find $window 'From Explorer.txt'
    if (-not $again.WaitForExit(5000)) { throw 'Bound runs twice.' }
    Use (Find-Like '^Second PC' 'RadioButton'); Press 'Send'; Wait-For $receive
    if ((Get-Content (Join-Path $other 'Received\From Explorer.txt')) -ne 'Hello from Explorer') { throw 'The file from Explorer changed.' }

    # What the owner chooses stays.
    Press 'Settings'; Switch-To 'Save automatically' $true
    Use (Find-Like '^Files expire after'); Choose '1 day'; $null = Find $window 'Files expire after, 1 day'; Press 'Back'
    Press 'Devices'; Use (Find-Like '^Second PC'); Switch-To 'Can send' $false; Picture 'device-1-limited'; Switch-To 'Can send' $true; Press 'Back'; Press 'Back'

    # A person is added, gets a file and sends one. What they send asks, whatever was chosen.
    $kim = Join-Path $folder 'three'
    Wait-For (Run @($kim, 'setup', 'Third PC') 'kim-setup.log')
    Press 'People'; $null = Find $window 'No people'; Picture 'people-1-none'; Show-All; Press 'Add a person'
    $null = Find $window 'Your name'; Fill-In 'Name' 'Sam'; Picture 'people-2-own-name'; Press 'Continue'
    $null = Find-Like '^Pairing code' 'Image'; Picture 'people-3-code'; Press 'Use a code instead'; Press 'Enter a code'
    $meet = Run @($kim, 'meet', 'Kim') 'kim-meet.log'
    Fill-In 'Code, 8 digits' (Digits 'kim-meet.log')
    $null = Find $window 'Add Kim?'; Picture 'people-4-ask'; Show-All; Press 'Add'
    $null = Find $window 'Kim added'; Picture 'people-5-added'; Show-All; Press 'Done'; Wait-For $meet
    Use (Find-Like '^Kim'); Use (Find-Like '^Name, '); $null = Find $window 'Only your devices show it.'; Fill-In 'Name' 'Kim B'; Picture 'people-6-rename'; Show-All; Press 'Save'
    $null = Find $window 'Kim B' 'Text'; Use (Find-Like '^Name, '); Press 'Use Kim'; $null = Find $window 'Name, Kim' 'Button'; Press 'Back'; Press 'Back'
    $take = Run @($kim, 'take') 'kim-take.log'
    $file = Join-Path $folder 'For Kim.txt'; Set-Content $file 'Hello Kim'
    Start-Process $App -ArgumentList "`"$file`""; $null = Find $window 'For Kim.txt'
    Use (Find-Like '^Kim' 'RadioButton'); Picture 'people-7-send'; Show-All; Press 'Send'
    $null = Find-Like '^For Kim.txt, Delivered, Kim'; Wait-For $take
    if ((Get-Content (Join-Path $kim 'Received\For Kim.txt')) -ne 'Hello Kim') { throw 'The file for a person changed.' }
    $file = Join-Path $folder 'From Kim.txt'; Set-Content $file 'Hello Sam'
    $give = Run @($kim, 'give', 'person', $file) 'kim-give.log'
    $null = Find $window 'Save From Kim.txt' 'Button'; Picture 'people-8-asks'; Press 'Save From Kim.txt'
    $null = Find-Like '^From Kim.txt, Received, Kim'; Wait-For $give

    # The log has what happened, and nothing that says with whom or what.
    Press 'Settings'; Switch-To 'Debug logging' $false; Press 'Share log'; $null = Find-Like 'Bound \d' 'Text'; Picture 'log'; Press 'Back'
    Memory 'before the licenses'; Press 'Licenses'; $null = Find $window '.NET' 'Text'; Start-Sleep 1; Memory 'with the licenses'; Press 'Back'; Press 'Back'
    $lines = Get-Content (Join-Path $env:BOUND_FOLDER 'debug-log\Bound log.txt'); Write-Host "The log has $($lines.Count) lines:"; $lines | ForEach-Object { Write-Host "  $_" }
    if ($lines.Count -lt 20) { $wrong += 'The log has too little.' }
    foreach ($bad in 'Second PC', 'Work PC', 'Kim', 'Sam', '.txt', '.bin', 'Many', 'Received', '127.0', '::', '\', '/') {
        if ("$($lines | Select-Object -Skip 1)".Contains($bad)) { $wrong += "The log has '$bad' in it." }
    }

    # Closed, it's still there, and gets files. That also works after the PC woke.
    $handle = $window.Current.NativeWindowHandle
    $null = $process.CloseMainWindow(); Start-Sleep 2
    if ($process.HasExited -or [Look]::IsWindowVisible($handle)) { throw "Closing the window didn't just hide it." }
    Screen 'files-4-closed'; Memory 'with its window closed'
    Wait-Again; Memory 'a while after its window was closed' $mostClosed
    [Look]::Say(0x218, 0x12, 0)
    $late = Join-Path $folder 'While closed.txt'; Set-Content $late 'Hello'
    Wait-For (Run @($other, 'send', $late) 'send-closed.log')
    [Look]::Say(0x8001, 0, 0x400)
    $window = Find $automation::RootElement 'Bound' 'Window'
    $null = Find-Like '^While closed.txt, Received'; Memory 'with its window back'
    Check-Menu '-Recent', "While closed.txt`tReceived", "From Kim.txt`tReceived", "For Kim.txt`tDelivered", '', 'Open Bound', 'Quit' 'menu-2-recent'
    Use-Menu 'For Kim.txt'; $null = Find $window 'To Kim' 'Text'; Press 'Back'
    Write-Host 'It got a file while its window was closed, and a click on its icon opened it.'
    Hold-Menu

    # Opened again, it knows who it is. Once for each way Windows can look.
    $themes = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'
    $access = 'HKCU:\Software\Microsoft\Accessibility'
    foreach ($look in 'light', 'dark', 'large-text', 'contrast', 'narrow') {
        Quit
        New-Item -Force $access | Out-Null
        Set-ItemProperty $themes AppsUseLightTheme ([int]($look -ne 'dark')) -Type DWord
        Set-ItemProperty $access TextScaleFactor $(if ($look -eq 'large-text') { 225 } else { 100 }) -Type DWord
        [Look]::Contrast($look -eq 'contrast'); [Look]::Tell()
        $env:BOUND_DARK = $(if ($look -eq 'dark') { '1' } else { $null })
        $clock.Restart()
        Open-Bound
        $null = Find-Like '^Second PC'
        Write-Host "Opened again ($look) after $($clock.ElapsedMilliseconds) ms."
        Start-Sleep 2; Memory "opened again, $look"
        if ($look -eq 'narrow') { $window.GetCurrentPattern([System.Windows.Automation.TransformPattern]::Pattern).Resize(100, 680) }
        Look-Around $look
    }
    Press 'Settings'
    if (-not (Is-On 'Save automatically')) { throw 'It forgot what the owner chose.' }
    $null = Find $window 'Files expire after, 1 day'; Press 'Back'

    # Parts that the window doesn't use yet, and screens that are hard to bring about, started as people start it.
    # Windows shows no notifications of a program with administrator rights, and gives it no files that are dropped.
    Quit
    $user = [System.Security.Principal.WindowsIdentity]::GetCurrent().Name
    foreach ($one in $folder, $Pictures) { $null = icacls $one /grant "${user}:(OI)(CI)F" }
    if (-not $Installed) { $null = icacls (Split-Path $App) /grant "${user}:(OI)(CI)F" }
    $env:BOUND_TRY = Join-Path $folder 'parts.log'; $env:BOUND_PICTURE = $toShow
    Open-Bound $true
    Write-Host "Bound has administrator rights: $([Look]::IsElevated($process.Handle))."
    for ($tries = 0; $tries -lt 300 -and "$(Get-Content $env:BOUND_TRY -Raw -ErrorAction Ignore)" -notmatch 'done'; $tries++) {
        Start-Sleep -Milliseconds 200
        $screen = Get-Content "$($env:BOUND_TRY).screen" -ErrorAction Ignore
        if (-not $screen) { continue }
        Picture "other-$screen"; Write-Host "$screen`:"; Show-All
        if ($screen -eq 'problem') { Use (Find-Id 'CloseButton') }
        if ($screen -in 'words', 'relay-added') { Look-At-Theirs 'Print' "print-$screen"; Memory "after printing $screen" }
        Remove-Item "$($env:BOUND_TRY).screen"
    }
    if ($tries -eq 300) { throw "The parts weren't done." }
    Screen 'parts'
    $parts = Get-Content $env:BOUND_TRY -Raw
    if ($parts -notmatch "installed: $([bool]$Installed)") { throw "Windows doesn't know whether it's installed." }
    if ($Installed -and $parts -notmatch 'turned on Enabled, turned off Disabled') { throw "Windows doesn't start Bound." }
    if ($parts -notmatch 'picture: \d+ bytes' -or $parts -match ': failed') { throw 'One of the parts failed.' }

    # A notice asks about a file while the window is closed, and its button saves the file without opening the window.
    Press 'Settings'; Switch-To 'Save automatically' $false
    if (-not (Is-On 'Notifications')) { throw 'Notifications are off.' }
    if ($Installed) { Switch-To 'Start with Windows' $true; Picture 'settings-installed'; Switch-To 'Start with Windows' $false }
    Press 'Share log'; Look-At-Theirs 'Share' 'share'; Press 'Back'; Press 'Back'
    $null = $process.CloseMainWindow()
    # The Bound that starts itself is as good as the one before.
    Wait-Again
    $known = [regex]::Matches((Get-Content $env:BOUND_TRY -Raw), "installed: $([bool]$Installed)").Count
    if ($known -ne 2) { $wrong += "Started again, Windows doesn't know Bound any more." }
    $file = Join-Path $folder 'Noticed.txt'; Set-Content $file 'Hello'
    $send = Run @($other, 'send', $file) 'send-noticed.log'; Start-Sleep 5
    $isSaved = Press-Notice 'Noticed.txt'
    if (Is-Open) { throw "The notification's button opened the window." }
    [Look]::Say(0x8001, 0, 0x400); $window = Find $automation::RootElement 'Bound' 'Window'
    if (-not $isSaved) { Press 'Save Noticed.txt' }
    $null = Find-Like '^Noticed.txt, Received, Second PC'; Wait-For $send

    $file = Join-Path $folder 'Started plain.txt'; Set-Content $file 'Hello'
    $again = Get-Process -Id ([Look]::StartPlain("`"$App`" `"$file`""))
    $null = Find $window 'Started plain.txt'
    if (-not $again.WaitForExit(5000)) { throw 'Bound runs twice.' }
    if ((Get-Content $env:BOUND_TRY -Raw) -match 'no picture:') { $wrong += "Bound couldn't ask Windows for a picture of a file." }
    Press 'Cancel'; $null = Find $window 'Home' 'Text'
    $file = Join-Path $folder 'Dropped.txt'; Set-Content $file 'Hello'
    # If that fails, the rest is still worth seeing before this test ends.
    try { Drop-File $file; $null = Find $window 'Dropped.txt'; Picture 'files-3-dropped'; Press 'Cancel' }
    catch { $wrong += "The drop failed: $_" }
    $env:BOUND_TRY = $null

    # Removing a device asks first.
    $null = Find $window 'Home'; Press 'Devices'; Use (Find-Like '^Second PC'); Press 'Remove'
    $null = Find $window 'Remove Second PC?'; Picture 'device-2-remove'; Show-All
    Use (Find-Id 'CloseButton'); Start-Sleep 1; $null = Find $window 'Last contact' 'Text'
    Press 'Remove'; $null = Find $window 'Remove Second PC?'; Use (Find-Id 'PrimaryButton')
    $null = Find $window 'This PC' 'Text'; Press 'Back'; $null = Find $window 'Home' 'Text'
    Wait-Gone '^Second PC'
    Picture 'device-3-removed'

    # So does removing a person, and deleting everything.
    Press 'People'; Use (Find-Like '^Kim'); Press 'Remove'; $null = Find $window 'Remove Kim?'; Picture 'people-9-remove'; Use (Find-Id 'PrimaryButton')
    $null = Find $window 'No people'; Press 'Back'; $null = Find $window 'No devices'
    Press 'Settings'; Use (Find-Like '^Delete my identity'); $null = Find $window 'Delete your identity?'; Picture 'delete'; Show-All; Press 'Delete'
    $null = Find $window 'Set up' 'Button'
    Quit
    if ($script:unnamed) { $wrong += 'Something that can be used has no name.' }
    if ($wrong) { throw ($wrong -join ' ') }
} finally {
    $wrong | ForEach-Object { Write-Host "WRONG: $_" }
    Get-ChildItem $folder -Filter *.log | ForEach-Object { Write-Host "== $($_.Name)"; Get-Content $_ }
    if (-not $process.HasExited) { Stop-Process $process }
}
Write-Host 'The window did everything.'

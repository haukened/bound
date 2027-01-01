# Uses the window as a person with a screen reader would: it finds everything by its name. The other device is
# the engine without a window. Takes pictures on the way.
param([string]$App, [string]$Engine, [string]$Pictures, [switch]$Installed)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing, System.Windows.Forms
Add-Type @'
using System; using System.Runtime.InteropServices;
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
function Open-Bound {
    $script:process = Start-Process $App -PassThru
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
# From the menu of the icon in the notification area.
function Quit {
    [Look]::Say(0x8001, (300 -shl 16) + 300, 0x7b)
    $type = [System.Windows.Automation.PropertyCondition]::new($automation::ClassNameProperty, '#32768')
    $menu = $null
    for ($tries = 0; -not $menu -and $tries -lt 50; $tries++) { Start-Sleep -Milliseconds 100; $menu = $automation::RootElement.FindFirst($scope::Children, $type) }
    if (-not $menu) { Screen 'problem'; throw "The icon's menu didn't come up." }
    $null = Find $menu 'Open Bound' 'MenuItem' 5
    (Find $menu 'Quit' 'MenuItem' 5).GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    if (-not $process.WaitForExit(10000)) { Screen 'problem'; throw "It didn't quit." }
}
# Opens Windows' list of notifications and presses a button there. A build server may not have the list.
function Press-Notice {
    foreach ($what in 0, 2) { [Look]::keybd_event(0x5b, 0, $what, 0); [Look]::keybd_event(0x4e, 0, $what, 0) }
    Start-Sleep 3; Screen '9-notice'
    $button = [System.Windows.Automation.AndCondition]::new(
        [System.Windows.Automation.PropertyCondition]::new($automation::NameProperty, 'Save'),
        [System.Windows.Automation.PropertyCondition]::new($automation::ControlTypeProperty, [System.Windows.Automation.ControlType]::Button))
    foreach ($one in $automation::RootElement.FindAll($scope::Children, [System.Windows.Automation.Condition]::TrueCondition)) {
        if ($one.Current.Name -notmatch 'otification') { continue }
        $found = $one.FindFirst($scope::Descendants, $button)
        if (-not $found) { continue }
        $found.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke(); Start-Sleep 2
        if ((Get-Content $env:BOUND_TRY -Raw) -notmatch "chosen: first 'Save'") { throw "Bound didn't hear about the notification's button." }
        Write-Host "Bound heard about the notification's button."
        return
    }
    Write-Host 'There was no notification to press.'
}
# Holds the file with the mouse, and lets go of it in the middle of Bound's window.
function Drop-File($path) {
    $form = [System.Windows.Forms.Form]@{ FormBorderStyle = 'None'; StartPosition = 'Manual'; Location = '0,0'; Size = '80,80'; TopMost = $true }
    $form.add_MouseDown({ $null = $form.DoDragDrop([System.Windows.Forms.DataObject]::new('FileDrop', [string[]]@($path)), 'Copy') })
    $area = $window.Current.BoundingRectangle
    $script:tick = 0
    $timer = [System.Windows.Forms.Timer]@{ Interval = 200 }
    $timer.add_Tick({
        $script:tick++
        $x = [int]($area.X + $area.Width / 2); $y = [int]($area.Y + $area.Height / 2)
        switch ($script:tick) {
            2 { $null = [Look]::SetCursorPos(15, 40); [Look]::mouse_event(1, 1, 0, 0, 0) }
            3 { [Look]::mouse_event(2, 0, 0, 0, 0) }
            { $_ -in 4..9 } { $null = [Look]::SetCursorPos($x, $y - 40 + 4 * $script:tick); [Look]::mouse_event(1, 1, 0, 0, 0) }
            10 { Screen '9-drag' }
            11 { [Look]::mouse_event(4, 0, 0, 0, 0) }
            15 { $timer.Stop(); $form.Close() }
        }
    })
    $timer.Start(); $null = $form.ShowDialog(); $form.Dispose()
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

    # What the window doesn't use yet.
    Quit
    $env:BOUND_TRY = Join-Path $folder 'parts.log'; $env:BOUND_PICTURE = Join-Path $Pictures '5-home.png'
    Open-Bound
    for ($tries = 0; $tries -lt 100 -and "$(Get-Content $env:BOUND_TRY -Raw -ErrorAction Ignore)" -notmatch 'done'; $tries++) { Start-Sleep -Milliseconds 200 }
    Screen '8-parts'
    $parts = Get-Content $env:BOUND_TRY -Raw
    if ($parts -notmatch "installed: $([bool]$Installed)") { throw "Windows doesn't know whether it's installed." }
    Press-Notice
    $file = Join-Path $folder 'Dropped.txt'; Set-Content $file 'Hello'
    Drop-File $file
    $null = Find $window 'Dropped.txt'; Picture '9-dropped'
    Quit
} finally {
    Get-ChildItem $folder -Filter *.log | ForEach-Object { Write-Host "== $($_.Name)"; Get-Content $_ }
    if (-not $process.HasExited) { Stop-Process $process }
}
Write-Host 'The window did everything.'

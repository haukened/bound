# Uses the window as a person with a screen reader would: it finds everything by its name. The other device is
# the engine without a window. Takes pictures on the way.
param([string]$App, [string]$Engine, [string]$Pictures)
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
    function Keep($name) { Picture "$look-$name"; Write-Host "$look, $name`:"; Show-All }
    Keep '1-home'
    Press 'History'; $null = Find $window 'Today' 'Text'; Keep '2-history'; Press 'Back'
    Use (Find-Like '^From here.txt,'); $null = Find $window 'To Second PC' 'Text'; Keep '3-file'; Press 'Back'
    Press 'Devices'; $null = Find $window 'This PC' 'Text'; Keep '4-devices'
    Use (Find-Like '^Second PC'); $null = Find $window 'Last contact' 'Text'; Keep '5-device'
    # Escape goes back too.
    [System.Windows.Forms.SendKeys]::SendWait('{ESC}'); $null = Find $window 'This PC' 'Text'
    Press 'Add a device'; $null = Find-Like '^Pairing code' 'Image'; Start-Sleep 1; Keep '6-qr'
    Press 'Use a code instead'; $null = Find $window 'Enter this code'; Start-Sleep 1; Keep '7-digits'
    Press 'Enter a code'; $field = Find $window 'Code, 8 digits' 'Edit'; Start-Sleep -Milliseconds 500
    if (-not $field.Current.HasKeyboardFocus) { throw "The code's field doesn't have the keyboard." }
    Fill-In 'Code, 8 digits' '123'; Keep '8-typing'; Press 'Cancel'; $null = Find $window 'This PC' 'Text'; Press 'Back'
    Press 'Settings'; $null = Find-Like '^Files expire after'; Keep '9-settings'; Press 'Back'
    Start-Process $App -ArgumentList "`"$toShow`""; $null = Find $window 'Send to' 'Text'; Keep '10-send'; Press 'Cancel'
    Press 'People'; $null = Find $window 'People' 'Text'; Keep '11-people'; Use (Find-Like '^Kim'); $null = Find $window 'Sends through' 'Text'; Keep '12-person'; Press 'Back'; Press 'Back'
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
            2 { $null = [Look]::SetCursorPos(40, 40) }
            3 { [Look]::mouse_event(2, 0, 0, 0, 0) }
            { $_ -in 4..9 } { $null = [Look]::SetCursorPos($x, $y - 40 + 4 * $script:tick); [Look]::mouse_event(1, 1, 0, 0, 0) }
            10 { Screen 'files-3-drag' }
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
$script:unnamed = $false
$toShow = Join-Path $folder 'Picture.png'
$image = [System.Drawing.Bitmap]::new(900, 600); $paint = [System.Drawing.Graphics]::FromImage($image)
$paint.Clear([System.Drawing.Color]::SteelBlue); $paint.FillEllipse([System.Drawing.Brushes]::Gold, 300, 150, 300, 300); $image.Save($toShow)
$clock = [Diagnostics.Stopwatch]::StartNew()
$process = Start-Process $App -PassThru
try {
    $window = Find $automation::RootElement 'Bound' 'Window' 60
    Write-Host "The window was there after $($clock.ElapsedMilliseconds) ms."
    $null = Find $window 'Set up' 'Button'
    Write-Host "It could be used after $($clock.ElapsedMilliseconds) ms."
    Picture 'setup-1'; Show-All
    Memory 'at the start'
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
    $null = Find-Like '^Second PC'; Wait-For $join

    # From the other device to this one, which asks first. Then the reverse, picking in Windows' own windows.
    $there = Join-Path $folder 'From there.bin'; [IO.File]::WriteAllBytes($there, [byte[]]::new(30000000))
    $send = Run @($other, 'send', $there) 'send.log'
    $null = Find $window 'Save From there.bin' 'Button'; Picture 'files-1-asks'; Show-All; Press 'Save From there.bin'
    $null = Find-Like '^From there.bin, Received, Second PC'; Wait-For $send
    if ((Get-Item (Join-Path $env:BOUND_FOLDER 'Received\From there.bin')).Length -ne 30000000) { throw 'The file changed.' }
    $unwanted = Join-Path $folder 'Unwanted.txt'; Set-Content $unwanted 'Hello'
    $send = Run @($other, 'send', $unwanted) 'send-unwanted.log'
    Press 'Decline Unwanted.txt'; Wait-For $send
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

    # Started again with a file, the Bound that runs gets it. Then one that's dropped.
    $file = Join-Path $folder 'From Explorer.txt'; Set-Content $file 'Hello from Explorer'
    $receive = Run @($other, 'receive') 'receive-again.log'
    $null = Find-Like '^Second PC.*Nearby'; Start-Sleep 1
    $again = Start-Process $App -ArgumentList "`"$file`"" -PassThru
    $null = Find $window 'From Explorer.txt'
    if (-not $again.WaitForExit(5000)) { throw 'Bound runs twice.' }
    Use (Find-Like '^Second PC' 'RadioButton'); Press 'Send'; Wait-For $receive
    if ((Get-Content (Join-Path $other 'Received\From Explorer.txt')) -ne 'Hello from Explorer') { throw 'The file from Explorer changed.' }
    $file = Join-Path $folder 'Dropped.txt'; Set-Content $file 'Hello'
    Drop-File $file
    $null = Find $window 'Dropped.txt'; Picture 'files-3-dropped'; Press 'Cancel'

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

    # Closed, it's still there, and gets files. That also works after the PC woke.
    $handle = $window.Current.NativeWindowHandle
    $null = $process.CloseMainWindow(); Start-Sleep 2
    if ($process.HasExited -or [Look]::IsWindowVisible($handle)) { throw "Closing the window didn't just hide it." }
    Screen 'files-4-closed'; Memory 'with its window closed'
    [Look]::Say(0x218, 0x12, 0)
    $late = Join-Path $folder 'While closed.txt'; Set-Content $late 'Hello'
    Wait-For (Run @($other, 'send', $late) 'send-closed.log')
    [Look]::Say(0x8001, 0, 0x400)
    $window = Find $automation::RootElement 'Bound' 'Window'
    $null = Find-Like '^While closed.txt, Received'
    Write-Host 'It got a file while its window was closed, and a click on its icon opened it.'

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
        $process = Start-Process $App -PassThru
        $window = Find $automation::RootElement 'Bound' 'Window' 60
        $null = Find-Like '^Second PC'
        Write-Host "Opened again ($look) after $($clock.ElapsedMilliseconds) ms."
        Start-Sleep 2; Memory "opened again, $look"
        if ($look -eq 'narrow') { $window.GetCurrentPattern([System.Windows.Automation.TransformPattern]::Pattern).Resize(100, 680) }
        Look-Around $look
    }
    Press 'Settings'
    if (-not (Is-On 'Save automatically')) { throw 'It forgot what the owner chose.' }
    $null = Find $window 'Files expire after, 1 day'; Press 'Back'

    # Parts that the window doesn't use yet, and screens that are hard to bring about.
    Quit
    $env:BOUND_TRY = Join-Path $folder 'parts.log'; $env:BOUND_PICTURE = $toShow
    $process = Start-Process $App -PassThru
    $window = Find $automation::RootElement 'Bound' 'Window' 60
    for ($tries = 0; $tries -lt 300 -and "$(Get-Content $env:BOUND_TRY -Raw -ErrorAction Ignore)" -notmatch 'done'; $tries++) {
        Start-Sleep -Milliseconds 200
        $screen = Get-Content "$($env:BOUND_TRY).screen" -ErrorAction Ignore
        if (-not $screen) { continue }
        Picture "other-$screen"; Write-Host "$screen`:"; Show-All
        if ($screen -eq 'problem') { Use (Find-Id 'CloseButton') }
        Remove-Item "$($env:BOUND_TRY).screen"
    }
    if ($tries -eq 300) { throw "The parts weren't done." }
    Screen 'parts'
    $env:BOUND_TRY = $null

    # Removing a device asks first.
    $null = Find $window 'Home'; Press 'Devices'; Use (Find-Like '^Second PC'); Press 'Remove'
    $null = Find $window 'Remove Second PC?'; Picture 'device-2-remove'; Show-All
    Use (Find-Id 'CloseButton'); Start-Sleep 1; $null = Find $window 'Last contact' 'Text'
    Press 'Remove'; $null = Find $window 'Remove Second PC?'; Use (Find-Id 'PrimaryButton')
    $null = Find $window 'This PC' 'Text'; Press 'Back'; $null = Find $window 'No devices'; Picture 'device-3-removed'

    # So does removing a person, and deleting everything.
    Press 'People'; Use (Find-Like '^Kim'); Press 'Remove'; $null = Find $window 'Remove Kim?'; Picture 'people-9-remove'; Use (Find-Id 'PrimaryButton')
    $null = Find $window 'No people'; Press 'Back'
    Press 'Settings'; Use (Find-Like '^Delete my identity'); $null = Find $window 'Delete your identity?'; Picture 'delete'; Show-All; Press 'Delete'
    $null = Find $window 'Set up' 'Button'
    Quit
    if ($script:unnamed) { throw 'Something that can be used has no name.' }
} finally {
    Get-ChildItem $folder -Filter *.log | ForEach-Object { Write-Host "== $($_.Name)"; Get-Content $_ }
    if (-not $process.HasExited) { Stop-Process $process }
}
Write-Host 'The window did everything.'

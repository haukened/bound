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
}
'@
$automation = [System.Windows.Automation.AutomationElement]
$scope = [System.Windows.Automation.TreeScope]
New-Item -ItemType Directory -Force $Pictures | Out-Null
$folder = Join-Path $env:TEMP "bound-try-$PID"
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
function Run([string[]]$words, $log) {
    Start-Process $Engine -ArgumentList ($words | ForEach-Object { "`"$_`"" }) -PassThru -NoNewWindow -RedirectStandardOutput (Join-Path $folder $log)
}

Get-ChildItem (Split-Path $App) | Where-Object Name -match '^Bound|\.pri$|\.xbf$' | ForEach-Object { Write-Host "  $($_.Name) $($_.Length)" }
$clock = [Diagnostics.Stopwatch]::StartNew()
$process = Start-Process $App -PassThru
try {
    $window = Find $automation::RootElement 'Bound' 'Window' 60
    Write-Host "The window was there after $($clock.ElapsedMilliseconds) ms."
    $null = Find $window 'Set up' 'Button'
    Write-Host "It could be used after $($clock.ElapsedMilliseconds) ms."
    Picture '1-welcome'; Show-All
    Memory 'at the start'
    Press 'Set up'; Fill-In 'Name' 'Work PC'; Picture '2-name'; Press 'Continue'

    Press 'Add device'
    $join = Run @($other, 'join', 'Second PC') 'join.log'
    $digits = $null
    while (-not $digits) {
        Start-Sleep -Milliseconds 200
        $digits = [regex]::Match([string](Get-Content (Join-Path $folder 'join.log') -Raw), 'Digits: (\d{8})').Groups[1].Value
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

    # Opened again, it knows who it is. Once for each way Windows can look.
    $themes = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'
    $access = 'HKCU:\Software\Microsoft\Accessibility'
    foreach ($look in 'dark', 'large-text', 'contrast') {
        $null = $process.CloseMainWindow()
        if (-not $process.WaitForExit(10000)) { throw "It didn't close." }
        New-Item -Force $access | Out-Null
        Set-ItemProperty $themes AppsUseLightTheme ([int]($look -ne 'dark')) -Type DWord
        Set-ItemProperty $access TextScaleFactor $(if ($look -eq 'large-text') { 200 } else { 100 }) -Type DWord
        [Look]::Contrast($look -eq 'contrast'); [Look]::Tell()
        Write-Host "Light apps: $((Get-ItemProperty $themes).AppsUseLightTheme)"
        $env:BOUND_DARK = $(if ($look -eq 'dark') { '1' } else { $null })
        $clock.Restart()
        $process = Start-Process $App -PassThru
        $window = Find $automation::RootElement 'Bound' 'Window' 60
        $null = Find $window 'Second PC'
        Write-Host "Opened again ($look) after $($clock.ElapsedMilliseconds) ms."
        Start-Sleep 2; Memory "opened again, $look"
        Picture "6-$look"
        Press 'Add device'; $field = Find $window 'Code, 8 digits' 'Edit'; Start-Sleep -Milliseconds 300
        if (-not $field.Current.HasKeyboardFocus) { throw "The code's field doesn't have the keyboard." }
        Picture "7-$look-code"; Press 'Cancel'
    }
} finally {
    Get-ChildItem $folder -Filter *.log | ForEach-Object { Write-Host "== $($_.Name)"; Get-Content $_ }
    if (-not $process.HasExited) { $null = $process.CloseMainWindow(); if (-not $process.WaitForExit(10000)) { Stop-Process $process } }
}
Write-Host 'The window did everything.'

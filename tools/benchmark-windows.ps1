param(
    [Parameter(Mandatory)] [string]$Exe,
    [ValidateRange(1, 3600)] [int]$Seconds = 12,
    [ValidateRange(1, 100)] [int]$Trials = 3,
    [switch]$Tray,
    [switch]$PrivateWorkingSet,
    [string]$Archive,
    [string]$TrackIndex,
    [string]$FirstTrack,
    [string]$SecondTrack
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
if (-not ('PerfWindow' -as [type])) {
    Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class PerfWindow {
    delegate bool WindowVisitor(IntPtr handle, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumWindows(WindowVisitor visitor, IntPtr data);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr handle, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr handle, StringBuilder title, int length);
    [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr handle, int cmd);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr handle);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr handle);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr handle, uint message, UIntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string className, string windowName);

    public static IntPtr FindPlayerWindow(int pid) {
        var title = new StringBuilder(128);
        var result = IntPtr.Zero;
        EnumWindows((handle, data) => {
            uint owner;
            GetWindowThreadProcessId(handle, out owner);
            if (owner != pid || !IsWindowVisible(handle)) return true;
            GetWindowText(handle, title, title.Capacity);
            if (title.ToString() != "Touhou BGM Player") return true;
            result = handle;
            return false;
        }, IntPtr.Zero);
        return result;
    }
}
"@
}
if ($Tray -and [PerfWindow]::FindWindow('Shell_TrayWnd', $null) -eq [IntPtr]::Zero) {
    throw 'Tray playback requires an Explorer taskbar on the benchmark desktop. No tray sample was taken.'
}
$usingFixture = !$Archive
if (!$usingFixture -and (!$FirstTrack -or !$SecondTrack)) {
    throw 'Supply -FirstTrack and -SecondTrack with the first two displayed track names for -Archive.'
}
if ($usingFixture -and $TrackIndex) { throw '-TrackIndex requires -Archive.' }
$exePath = (Resolve-Path -LiteralPath $Exe).Path
$runPath = Join-Path ([IO.Path]::GetTempPath()) ("thbgm-benchmark-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $runPath -Force | Out-Null
Copy-Item -LiteralPath $exePath -Destination "$runPath\player.exe" -Force
if ($usingFixture) {
    $archive = Join-Path $runPath 'fixture.dat'
    $index = Join-Path $runPath 'fixture.fmt'
    $FirstTrack = 'fixture00.wav'
    $SecondTrack = 'fixture01.wav'
    $rate = 44100
    $trackBytes = $rate * 4 * 4
    $writer = [IO.BinaryWriter]::new([IO.File]::Create($index))
    try {
        for ($i = 0; $i -lt 24; $i++) {
            $name = [byte[]]::new(16)
            [Text.Encoding]::ASCII.GetBytes(('fixture{0:D2}.wav' -f $i)).CopyTo($name, 0)
            $writer.Write($name)
            $writer.Write([uint32](16 + $i * $trackBytes))
            $writer.Write([uint32]$trackBytes)
            $writer.Write([uint32]($rate * 4))
            $writer.Write([uint32]$trackBytes)
            $writer.Write([uint16]1)
            $writer.Write([uint16]2)
            $writer.Write([uint32]$rate)
            $writer.Write([uint32]($rate * 4))
            $writer.Write([uint16]4)
            $writer.Write([uint16]16)
            $writer.Write([uint32]0)
        }
    } finally { $writer.Dispose() }
    $file = [IO.File]::Create($archive)
    try {
        $file.Write([Text.Encoding]::ASCII.GetBytes('ZWAV'), 0, 4)
        $file.SetLength(16 + 24 * $trackBytes)
    } finally { $file.Dispose() }
} else {
    $archive = (Resolve-Path -LiteralPath $Archive).Path
    $index = if ($TrackIndex) { (Resolve-Path -LiteralPath $TrackIndex).Path } else { '' }
}
$indexLength = [Text.Encoding]::UTF8.GetByteCount($index)

function Test-Playing($labels, $title) {
    return [bool]($labels -match ('^Playing\s+' + [regex]::Escape($title) + '(?:\s|$)'))
}

function Wait-Window($handle, [scriptblock]$test, $errorMessage) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        if (& $test $handle) { return }
        Start-Sleep -Milliseconds 40
    } while ($clock.Elapsed.TotalSeconds -lt 3)
    throw $errorMessage
}

function Read-PlayerText($handle) {
    $window = [System.Windows.Automation.AutomationElement]::FromHandle($handle)
    $condition = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
        [System.Windows.Automation.ControlType]::Text)
    @($window.FindAll([System.Windows.Automation.TreeScope]::Descendants, $condition) |
        ForEach-Object { $_.Current.Name })
}

function Invoke-PlayerButton($handle, $name) {
    $window = [System.Windows.Automation.AutomationElement]::FromHandle($handle)
    $condition = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::NameProperty, $name)
    $button = $window.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
    if (!$button) { throw "Could not find button: $name" }
    $button.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
}

function Measure-State($process, $name, $trial, [scriptblock]$action, [scriptblock]$check) {
    $process.Refresh()
    $cpu = $process.TotalProcessorTime.TotalMilliseconds
    $private = @()
    $working = @()
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $steps = 0
    do {
        if ($action) { & $action $steps }
        Start-Sleep -Milliseconds 250
        if ($check) { & $check }
        $process.Refresh()
        $private += $process.PrivateMemorySize64 / 1MB
        $working += $process.WorkingSet64 / 1MB
        $steps++
    } while ($clock.Elapsed.TotalSeconds -lt $Seconds)
    $elapsed = $clock.Elapsed.TotalSeconds
    $cpuMs = $process.TotalProcessorTime.TotalMilliseconds - $cpu
    $privateResident = if ($PrivateWorkingSet) {
        $counters = (Get-Counter '\Process(player*)\ID Process', '\Process(player*)\Working Set - Private' -MaxSamples 1).CounterSamples
        $instance = ($counters | Where-Object {
            $_.Path.EndsWith('\id process') -and $_.RawValue -eq $process.Id
        }).InstanceName
        $sample = $counters | Where-Object {
            $_.Path.EndsWith('\working set - private') -and $_.InstanceName -eq $instance
        }
        if ($sample) { [math]::Round($sample.RawValue / 1MB, 2) }
    }
    [pscustomobject]@{
        Trial = $trial
        Scenario = $name
        CpuMsPerSecond = [math]::Round($cpuMs / $elapsed, 2)
        PrivateMiB = [math]::Round(($private | Measure-Object -Maximum).Maximum, 2)
        WorkingSetMiB = [math]::Round(($working | Measure-Object -Maximum).Maximum, 2)
        PrivateWorkingSetMiB = $privateResident
        WindowsThreads = $process.Threads.Count
        Switches = if ($action) { $steps } else { 0 }
    }
}

try {
    for ($trial = 1; $trial -le $Trials; $trial++) {
        $flag = if ($Tray) { "`ttray" } else { '' }
        [IO.File]::WriteAllText("$runPath\player-settings.txt", "0 Loop track`tinfinite`t0`t$flag`n0`n$indexLength`n$index$archive")
        $process = Start-Process -FilePath "$runPath\player.exe" -PassThru
        try {
            $handle = [PerfWindow]::FindPlayerWindow($process.Id)
            for ($attempt = 0; $attempt -lt 50 -and $handle -eq [IntPtr]::Zero; $attempt++) {
                Start-Sleep -Milliseconds 100
                $handle = [PerfWindow]::FindPlayerWindow($process.Id)
            }
            if ($handle -eq [IntPtr]::Zero) { throw 'Player window did not appear.' }
            Start-Sleep -Milliseconds 500
            for ($ready = 0; $ready -lt 20; $ready++) {
                $initial = @(Read-PlayerText $handle)
                if ($initial -contains 'Idle') { break }
                Start-Sleep -Milliseconds 120
            }
            if ($initial -notcontains 'Idle') {
                throw "Windows UI Automation did not expose the player's idle state: $initial"
            }
            Start-Sleep -Milliseconds 500
            Measure-State $process 'idle' $trial
            Invoke-PlayerButton $handle 'Play'
            Start-Sleep -Milliseconds 600
            $playing = @(Read-PlayerText $handle)
            if (!(Test-Playing $playing $FirstTrack)) { throw "Playback did not start: $playing" }
            Measure-State $process 'playing' $trial
            [void][PerfWindow]::ShowWindowAsync($handle, 6)
            if ($Tray) {
                Wait-Window $handle { param($window) ![PerfWindow]::IsWindowVisible($window) } 'The player did not hide after minimizing to the tray.'
            } else {
                Wait-Window $handle { param($window) [PerfWindow]::IsIconic($window) } 'The player did not minimize.'
            }
            Start-Sleep -Milliseconds 400
            if ($Tray) {
                $hiddenSample = Measure-State $process 'tray' $trial -check {
                    if ([PerfWindow]::IsWindowVisible($handle)) { throw 'The player became visible during the tray sample.' }
                }
                # Send the notification used by the tray icon when clicked.
                [void][PerfWindow]::PostMessage($handle, 0x8001, [UIntPtr]::Zero, [IntPtr]0x0202)
            } else {
                $hiddenSample = Measure-State $process 'minimized' $trial
                [void][PerfWindow]::ShowWindowAsync($handle, 9)
            }
            Wait-Window $handle { param($window) [PerfWindow]::IsWindowVisible($window) -and ![PerfWindow]::IsIconic($window) } 'The player did not restore.'
            Start-Sleep -Milliseconds 400
            if (!(Test-Playing @(Read-PlayerText $handle) $FirstTrack)) { throw 'The starting track was no longer playing after restore.' }
            $hiddenSample
            Measure-State $process 'switching' $trial {
                param($step)
                $button = if ($step % 2 -eq 0) { 'Next' } else { 'Previous' }
                Invoke-PlayerButton $handle $button
                Start-Sleep -Milliseconds 80
                $expected = if ($step % 2 -eq 0) { $SecondTrack } else { $FirstTrack }
                $labels = @(Read-PlayerText $handle)
                if (!(Test-Playing $labels $expected)) { throw "Track did not switch to ${expected}: $labels" }
            }
            Invoke-PlayerButton $handle 'Stop'
            Start-Sleep -Milliseconds 800
            if ((Read-PlayerText $handle) -notcontains 'Idle') { throw 'Player did not stop.' }
            Measure-State $process 'stopped' $trial
        } finally {
            if (!$process.HasExited) {
                if ($handle -ne [IntPtr]::Zero) {
                    [void][PerfWindow]::PostMessage($handle, 0x0010, [UIntPtr]::Zero, [IntPtr]::Zero)
                }
                if (!$process.WaitForExit(2000)) {
                    $process.Kill()
                    $process.WaitForExit()
                }
            }
            $process.Dispose()
        }
    }
} finally {
    Remove-Item -LiteralPath "$runPath\player.exe","$runPath\player-settings.txt","$runPath\fixture.dat","$runPath\fixture.fmt" -ErrorAction SilentlyContinue
    if (!(Get-ChildItem -Force -LiteralPath $runPath)) {
        Remove-Item -LiteralPath $runPath
    }
}

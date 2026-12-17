param(
    [Parameter(Mandatory)] [string]$Exe,
    [ValidateRange(1, 3600)] [int]$Seconds = 12,
    [ValidateRange(1, 100)] [int]$Trials = 3,
    [switch]$Tray,
    [switch]$PrivateWorkingSet,
    [string]$WorkingSetDetailCsv,
    [ValidateRange(0, 10000)] [int]$SwitchCount = 0,
    [switch]$StartupLatency,
    [switch]$HiddenWindow,
    [ValidateSet('Mouse', 'Automation')] [string]$StartupTrigger = 'Mouse',
    [string]$Archive,
    [string]$TrackIndex,
    [string]$FirstTrack,
    [string]$SecondTrack
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
if ($WorkingSetDetailCsv -and -not ('WorkingSetSnapshot' -as [type])) {
    Add-Type -Path (Join-Path $PSScriptRoot 'WorkingSetSnapshot.cs')
}
if (-not ('PerfWindow' -as [type])) {
    Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class PerfWindow {
    [StructLayout(LayoutKind.Sequential)] struct Point { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] struct TrayIdentifier {
        public uint Size;
        public IntPtr Window;
        public uint Id;
        public Guid Guid;
    }
    [StructLayout(LayoutKind.Sequential)] struct Rect { public int Left, Top, Right, Bottom; }
    delegate bool WindowVisitor(IntPtr handle, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumWindows(WindowVisitor visitor, IntPtr data);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr handle, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr handle, StringBuilder title, int length);
    [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr handle, int cmd);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr handle);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr handle);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr handle, uint message, UIntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string className, string windowName);
    [DllImport("user32.dll")] static extern bool ScreenToClient(IntPtr handle, ref Point point);
    [DllImport("shell32.dll")] static extern int Shell_NotifyIconGetRect(ref TrayIdentifier icon, out Rect rect);

    public static int ProcessId(IntPtr handle) {
        uint owner;
        GetWindowThreadProcessId(handle, out owner);
        return (int)owner;
    }

    public static bool HasPlayerTrayIcon(IntPtr handle) {
        var icon = new TrayIdentifier { Size = (uint)Marshal.SizeOf(typeof(TrayIdentifier)), Window = handle, Id = 1 };
        Rect rect;
        return Shell_NotifyIconGetRect(ref icon, out rect) == 0;
    }

    public static IntPtr ClientPoint(IntPtr handle, int x, int y) {
        var point = new Point { X = x, Y = y };
        if (!ScreenToClient(handle, ref point)) throw new InvalidOperationException("Could not locate the benchmark button.");
        return new IntPtr((point.Y << 16) | (ushort)point.X);
    }

    public static bool Click(IntPtr handle, IntPtr point) {
        return PostMessage(handle, 0x200, UIntPtr.Zero, point)
            && PostMessage(handle, 0x201, new UIntPtr(1u), point)
            && PostMessage(handle, 0x202, UIntPtr.Zero, point);
    }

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
if ($HiddenWindow -and (!$StartupLatency -or $Tray)) {
    throw '-HiddenWindow requires -StartupLatency and runs without -Tray.'
}
if ($StartupLatency) {
    if ($Archive) { throw '-StartupLatency uses the generated tone fixture.' }
    if (-not ('ProcessLoopback' -as [type])) {
        Add-Type -Path (Join-Path $PSScriptRoot 'ProcessLoopback.cs')
    }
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
        if ($StartupLatency) {
            $file.Position = 16
            # Repeat a quiet, phase-aligned tone across the archive's loop boundary.
            $second = [byte[]]::new($rate * 4)
            for ($frame = 0; $frame -lt $rate; $frame++) {
                $sample = [int16][math]::Round(4000 * [math]::Sin(2 * [math]::PI * 1000 * $frame / $rate))
                $bytes = [BitConverter]::GetBytes($sample)
                $bytes.CopyTo($second, $frame * 4)
                $bytes.CopyTo($second, $frame * 4 + 2)
            }
            for ($i = 0; $i -lt 4; $i++) { $file.Write($second, 0, $second.Length) }
        }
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

function Get-PlayerButton($handle, $name) {
    $window = [System.Windows.Automation.AutomationElement]::FromHandle($handle)
    $condition = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::NameProperty, $name)
    $button = $window.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
    if (!$button) { throw "Could not find button: $name" }
    $button
}

function Invoke-ExplorerControl($element) {
    $pattern = $null
    if ($element.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) {
        $pattern.Invoke()
        return
    }
    throw "Explorer does not expose an Invoke action for '$($element.Current.Name)'."
}

function Restore-TrayPlayer($handle) {
    if (![PerfWindow]::HasPlayerTrayIcon($handle)) { throw 'Explorer did not report a tray icon for the hidden player.' }
    $taskbar = [PerfWindow]::FindWindow('Shell_TrayWnd', $null)
    $shell = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::ProcessIdProperty, [PerfWindow]::ProcessId($taskbar))
    $root = [System.Windows.Automation.AutomationElement]::RootElement
    $scope = [System.Windows.Automation.TreeScope]::Descendants
    $findIcon = {
        $root.FindAll($scope, $shell) | Where-Object {
            !$_.Current.IsOffscreen -and $_.Current.Name -match '^Touhou BGM Player(?:$|[\s…])' -and
                ($_.Current.AutomationId -eq 'SystemTrayIcon' -or $_.Current.ClassName -match '^SystemTray\.')
        }
    }
    $icons = @(& $findIcon)
    if (!$icons.Count) {
        $taskbarElement = [System.Windows.Automation.AutomationElement]::FromHandle($taskbar)
        $overflow = @($taskbarElement.FindAll($scope, $shell) | Where-Object {
            !$_.Current.IsOffscreen -and $_.Current.Name -match '^(Show hidden icons|非表示のアイコンを表示する)'
        })
        if ($overflow.Count -ne 1) { throw 'Could not uniquely identify the Explorer tray overflow control.' }
        Invoke-ExplorerControl $overflow[0]
        for ($attempt = 0; $attempt -lt 15 -and !$icons.Count; $attempt++) {
            Start-Sleep -Milliseconds 80
            $icons = @(& $findIcon)
        }
    }
    if ($icons.Count -ne 1) { throw 'Could not uniquely identify the player icon in Explorer.' }
    Invoke-ExplorerControl $icons[0]
    Wait-Window $handle { param($window) [PerfWindow]::IsWindowVisible($window) -and ![PerfWindow]::IsIconic($window) } 'Explorer icon activation did not restore the player.'
    Wait-Window $handle { param($window) ![PerfWindow]::HasPlayerTrayIcon($window) } 'Explorer still reported the player tray icon after restore.'
}

function Invoke-PlayerButton($handle, $name) {
    (Get-PlayerButton $handle $name).GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
}

function Get-ButtonPoint($handle, $button) {
    $bounds = $button.Current.BoundingRectangle
    if ($bounds.IsEmpty) { throw 'Windows UI Automation did not expose button coordinates.' }
    [PerfWindow]::ClientPoint($handle, [int]($bounds.X + $bounds.Width / 2), [int]($bounds.Y + $bounds.Height / 2))
}

function Measure-Onset($capture, $handle, $button, $scenario, $trial) {
    $element = Get-PlayerButton $handle $button
    $invoke = if ($StartupTrigger -eq 'Automation') {
        $element.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)
    }
    $point = if (!$invoke) { Get-ButtonPoint $handle $element }
    $capture.VerifySilence(100)
    $start = [ProcessLoopback]::NowMilliseconds()
    if ($invoke) { $invoke.Invoke() }
    elseif (![PerfWindow]::Click($handle, $point)) { throw 'Could not post the button click.' }
    $returned = [ProcessLoopback]::NowMilliseconds()
    try {
        $first = $capture.WaitForAudio($start, 3000)
    } catch {
        throw "Trial $trial did not measure $scenario onset. $($_.Exception.Message)"
    }
    [pscustomobject]@{
        Trial = $trial
        Scenario = $scenario
        Trigger = $StartupTrigger
        OnsetMs = [math]::Round($first - $start, 2)
        CommandReturnedMs = [math]::Round($returned - $start, 2)
        VerifiedAudioProbes = $null
    }
}

function Measure-Startup($process, $handle, $trial) {
    $capture = [ProcessLoopback]::new($process.Id)
    try {
        Measure-Onset $capture $handle 'Play' 'first-play' $trial
        Start-Sleep -Milliseconds 200
        Invoke-PlayerButton $handle 'Pause'
        Start-Sleep -Milliseconds 400
        Measure-Onset $capture $handle 'Resume' 'pause-resume' $trial

        $scenario = 'minimized-audio'
        [void][PerfWindow]::ShowWindowAsync($handle, 6)
        if ($Tray -or $HiddenWindow) {
            if ($HiddenWindow) {
                Wait-Window $handle { param($window) [PerfWindow]::IsIconic($window) } 'The player did not minimize.'
                [void][PerfWindow]::ShowWindowAsync($handle, 0)
            }
            $scenario = if ($Tray) { 'tray-audio' } else { 'hidden-window-audio' }
            Wait-Window $handle { param($window) ![PerfWindow]::IsWindowVisible($window) } 'The player did not hide.'
        } else {
            Wait-Window $handle { param($window) [PerfWindow]::IsIconic($window) } 'The player did not minimize.'
        }
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $probes = 0
        while ($clock.Elapsed.TotalSeconds -lt $Seconds) {
            if ($Tray -or $HiddenWindow) {
                if ([PerfWindow]::IsWindowVisible($handle)) { throw 'The player became visible during the audio probe.' }
            } elseif (![PerfWindow]::IsIconic($handle)) {
                throw 'The player restored during the minimized audio probe.'
            }
            [void]$capture.WaitForAudio([ProcessLoopback]::NowMilliseconds(), 250)
            $probes++
            Start-Sleep -Milliseconds 90
        }
        if ($Tray) {
            Restore-TrayPlayer $handle
        } else {
            [void][PerfWindow]::ShowWindowAsync($handle, 9)
        }
        Wait-Window $handle { param($window) [PerfWindow]::IsWindowVisible($window) -and ![PerfWindow]::IsIconic($window) } 'The player did not restore.'
        Start-Sleep -Milliseconds 400
        if (!(Test-Playing @(Read-PlayerText $handle) $FirstTrack)) { throw 'The starting track was no longer playing after restore.' }
        [pscustomobject]@{
            Trial = $trial
            Scenario = $scenario
            Trigger = $StartupTrigger
            OnsetMs = $null
            CommandReturnedMs = $null
            VerifiedAudioProbes = $probes
        }
    } finally {
        $capture.Dispose()
    }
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
    } while ($(if ($action -and $SwitchCount) { $steps -lt $SwitchCount } else { $clock.Elapsed.TotalSeconds -lt $Seconds }))
    $elapsed = $clock.Elapsed.TotalSeconds
    $cpuMs = $process.TotalProcessorTime.TotalMilliseconds - $cpu
    if ($WorkingSetDetailCsv) {
        $process.Refresh()
        $snapshotWorkingSet = $process.WorkingSet64
        $snapshotPrivateCommit = $process.PrivateMemorySize64
        $data = [WorkingSetSnapshot]::Detail($process.Handle, $process.MainModule.BaseAddress.ToInt64(), "$runPath\player.exe")
        $data.GetEnumerator() | ForEach-Object {
            [pscustomobject]@{
                Trial = $trial
                Scenario = $name
                Area = $_.Key
                Bytes = $_.Value
                SnapshotWorkingSet = $snapshotWorkingSet
                SnapshotPrivateCommit = $snapshotPrivateCommit
            }
        } | Export-Csv -LiteralPath $WorkingSetDetailCsv -NoTypeInformation -Append
    }
    $privateResident = if ($PrivateWorkingSet) {
        $counters = (Get-Counter '\Process(player*)\ID Process', '\Process(player*)\Working Set - Private' -MaxSamples 1).CounterSamples
        $instance = ($counters | Where-Object {
            $_.Path.EndsWith('\id process') -and $_.RawValue -eq $process.Id
        } | Select-Object -First 1).InstanceName
        $sample = $counters | Where-Object {
            $_.Path.EndsWith('\working set - private') -and $_.InstanceName -eq $instance
        } | Select-Object -First 1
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
        $volume = if ($StartupLatency) { 8 } else { 0 }
        [IO.File]::WriteAllText("$runPath\player-settings.txt", "$volume Loop track`tinfinite`t0`t$flag`n0`n$indexLength`n$index$archive")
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
            if ($StartupLatency) {
                Measure-Startup $process $handle $trial
                continue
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
                if (![PerfWindow]::HasPlayerTrayIcon($handle)) { throw 'The player hid without a registered Explorer tray icon.' }
                $hiddenSample = Measure-State $process 'tray' $trial -check {
                    if ([PerfWindow]::IsWindowVisible($handle)) { throw 'The player became visible during the tray sample.' }
                }
                Restore-TrayPlayer $handle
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

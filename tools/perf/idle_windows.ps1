# Idle CPU and wakeups of a Quiet build on Windows, scene by scene (#497). The Windows half of
# tools/perf/idle_compare.py; run it in the interactive session (a scheduled task with an
# Interactive principal: a window started from ssh lands in session 0 and is never shown).
#
#   powershell -File idle_windows.ps1 -Exe <quiet_md.exe> -Doc <file.md> -Out <dir> [-Tag t]
#       [-Scenes front,back,min] [-Seconds 60] [-Settle 20]
#
#   front  the window in front and active, left alone (a caret blinks)
#   back   the window shown, another in front (the shell's desktop takes the foreground)
#   min    the window minimised
#
# Each scene starts the app afresh on a temporary library (QUIET_MD_HOME) holding a copy of -Doc,
# update checks and telemetry off, and appends one CSV row to <Out>\idle.csv:
#   tag,scene,seconds,cpu (% of one core),switches (context switches per second, all threads)
# Context switches stand in for macOS's wakeups: each one is a thread that woke up.
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$Doc, [Parameter(Mandatory)][string]$Out,
      [string]$Tag = '', [string[]]$Scenes = @('front', 'back', 'min'), [int]$Seconds = 60, [int]$Settle = 20)
$ErrorActionPreference = 'Stop'
Add-Type @"
using System; using System.Runtime.InteropServices;
public class IdleW { [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
[DllImport("user32.dll")] public static extern IntPtr GetShellWindow();
[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow(); }
"@
New-Item -ItemType Directory -Force $Out | Out-Null
$csv = Join-Path $Out 'idle.csv'
if (-not (Test-Path $csv)) { 'tag,scene,seconds,cpu,switches' | Out-File -Encoding ascii $csv }

function Switches([int]$id) {
    # Raw cumulative counts per thread; threads that exit in between are lost (an app at idle
    # keeps its threads).
    $n = 0
    foreach ($t in Get-CimInstance Win32_PerfRawData_PerfProc_Thread -Filter "IDProcess = $id") { $n += [int64]$t.ContextSwitchesPersec }
    $n
}

foreach ($scene in $Scenes) {
    $lib = Join-Path $Out "library-$scene"
    if (Test-Path $lib) { cmd /c rmdir /s /q $lib }
    New-Item -ItemType Directory -Force "$lib\.quiet" | Out-Null
    Copy-Item $Doc $lib
    '{"seen_version":"9.9.9","auto_update":false}' | Out-File -Encoding ascii "$lib\.quiet\preferences.json"
    $env:QUIET_MD_HOME = $lib; $env:QUIET_NO_TELEMETRY = '1'; $env:DO_NOT_TRACK = '1'
    $p = Start-Process $Exe -ArgumentList @("`"$lib\$(Split-Path $Doc -Leaf)`"") -PassThru -RedirectStandardError "$Out\$Tag-$scene-stderr.txt" -RedirectStandardOutput "$Out\$Tag-$scene-stdout.txt"
    $h = [IntPtr]::Zero
    for ($i = 0; $i -lt 60 -and $h -eq [IntPtr]::Zero; $i++) { Start-Sleep -Milliseconds 500; $p.Refresh(); $h = $p.MainWindowHandle }
    if ($h -eq [IntPtr]::Zero) { throw "no window ($scene)" }
    Start-Sleep ([int]($Settle / 2))
    if ($scene -eq 'front') { [IdleW]::SetForegroundWindow($h) | Out-Null }
    if ($scene -eq 'back') { [IdleW]::SetForegroundWindow([IdleW]::GetShellWindow()) | Out-Null }
    if ($scene -eq 'min') { [IdleW]::ShowWindow($h, 6) | Out-Null }  # SW_MINIMIZE
    Start-Sleep ([int]($Settle / 2))
    $p.Refresh(); $c0 = $p.TotalProcessorTime.TotalSeconds; $s0 = Switches $p.Id; $t0 = Get-Date
    Start-Sleep $Seconds
    $p.Refresh(); $c1 = $p.TotalProcessorTime.TotalSeconds; $s1 = Switches $p.Id; $t1 = Get-Date
    $wall = ($t1 - $t0).TotalSeconds
    $fg = if ([IdleW]::GetForegroundWindow() -eq $h) { 'fg' } else { 'not-fg' }
    '{0},{1},{2},{3:F3},{4:F1}' -f $Tag, $scene, $Seconds, (100 * ($c1 - $c0) / $wall), (($s1 - $s0) / $wall) | Out-File -Append -Encoding ascii $csv
    "$Tag $scene window was $fg at the end" | Out-File -Append -Encoding utf8 "$Out\notes.txt"
    Stop-Process -Id $p.Id -Force
    Start-Sleep 2
    cmd /c rmdir /s /q $lib
}

<#
.SYNOPSIS
Runs test scenes the same way every time: same save, same route, same screenshots, frame times
per segment.
.DESCRIPTION
A scene is a folder in the pack:

  <Pack>\<scene>\data\       a frozen copy of the data folder, saved at the start spot (-Freeze)
  <Pack>\<scene>\route.txt   the input script: recorded (-Record) or written by hand
  <Pack>\<scene>\scene.ini   optional: NAME=value lines, environment for this scene only

Each run copies data\ to a fresh folder (so autosaves never move the start), sets no crowds and
no traffic, starts vodka.exe with the route as LARP_INPUT_SCRIPT, waits for the route's `done`
step (or the time limit), closes the game and keeps the results in
<Pack>\results\<time>\<scene>-<run>\: frametimes.txt, the route's shots, log.txt, crashes.log
when there is one, and summary.txt. <Pack>\results\<time>\summary.csv has every run's segments
(the route's `mark` steps) and compare.txt this batch beside the one before.

Run play.ps1 (or the launcher) once first: this script uses the game it remembers, the
runtimes it downloaded and the same caches.
.PARAMETER Pack
The folder of scenes. Results go in its results\ folder.
.PARAMETER Scene
Scene names, or all (default): every folder in the pack with a data\ folder.
.PARAMETER Runs
Runs of each scene. Default 1.
.PARAMETER Record
Plays the scene's save once with the start screen passed for you, and records your controller
into the scene's route.txt (the old one is kept as route.txt.bak). Play the route, then quit the
game. Keyboard and mouse are not recorded: use a controller.
.PARAMETER Freeze
Copies your current data folder (the launcher's) into the scene's data\. Save in the game at the
start spot first, then close the game.
.PARAMETER TimeLimit
Seconds a run may take, start included, before it is closed. Default 1800 (the first start
compiles for a long time).
.PARAMETER Game
The game's folder or executable. Default: the one play.ps1 remembers (play.txt).
.EXAMPLE
.\test-route.ps1 -Pack D:\vr-tests -Scene day-street -Freeze
.EXAMPLE
.\test-route.ps1 -Pack D:\vr-tests -Scene day-street -Record
.EXAMPLE
.\test-route.ps1 -Pack D:\vr-tests -Runs 3
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string]$Pack,
    [string[]]$Scene = @('all'),
    [ValidateRange(1, 100)] [int]$Runs = 1,
    [switch]$Record,
    [switch]$Freeze,
    [ValidateRange(60, 86400)] [int]$TimeLimit = 1800,
    [string]$Game,
    [ValidateSet('series-x', 'series-s')] [string]$Console = 'series-x',
    [string]$Resolution,
    [ValidateRange(20, 240)] [int]$FrameRate = 60
)
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$exe = Join-Path $here 'vodka.exe'

# --- Paths shared with play.ps1 -------------------------------------------------------------

function Resolve-Game([string]$given) {
    $note = Join-Path $here 'play.txt'
    if (-not $given -and (Test-Path -LiteralPath $note)) { $given = (Get-Content -LiteralPath $note -TotalCount 1).Trim() }
    if (-not $given) { throw 'No game: give -Game, or run play.ps1 once (it remembers the game in play.txt).' }
    if (Test-Path -LiteralPath $given -PathType Container) {
        $manifest = Join-Path $given 'MicrosoftGame.config'
        if (-not (Test-Path -LiteralPath $manifest -PathType Leaf)) { throw "No MicrosoftGame.config in '$given'." }
        $named = [regex]::Match((Get-Content -LiteralPath $manifest -Raw), '<Executable\s[^>]*?Name\s*=\s*["'']([^"''/\\:]+\.exe)["'']', 'IgnoreCase')
        if (-not $named.Success) { throw "MicrosoftGame.config in '$given' names no executable." }
        $given = Join-Path $given $named.Groups[1].Value
    }
    if (-not (Test-Path -LiteralPath $given -PathType Leaf)) { throw "No game at '$given'." }
    $given
}

# The launcher's data and cache folders, as play.ps1 finds them.
function Get-LauncherFolders([string]$gameExe) {
    $base = if (Test-Path -LiteralPath 'F:\UserData' -PathType Container) { 'F:\UserData\vodka-rdna-launcher' } else { Join-Path $env:APPDATA 'app.vglalala.vodka-rdna' }
    $paths = $null
    foreach ($cfg in @((Join-Path $here 'launcher-config.json'), (Join-Path $base 'launcher-config.json'))) {
        if (Test-Path -LiteralPath $cfg -PathType Leaf) {
            $base = Split-Path -LiteralPath $cfg
            try { $paths = (Get-Content -LiteralPath $cfg -Raw -Encoding UTF8 | ConvertFrom-Json).paths } catch { }
            break
        }
    }
    $gameData = Join-Path (Split-Path -LiteralPath $gameExe) 'data'
    $data = if ($paths -and $paths.dataDir) { $paths.dataDir } elseif (Test-Path -LiteralPath $gameData -PathType Container) { $gameData } else { Join-Path $base 'data' }
    $cache = if ($paths -and $paths.cacheDir) { $paths.cacheDir } else { Join-Path $base 'cache' }
    [pscustomobject]@{ Data = $data; Cache = $cache }
}

# A copy of a data folder without what is not save or setting: the pass recorder's recordings
# (record-toggle-*, up to a GiB each) and old crash logs.
function Copy-DataFolder([string]$from, [string]$to) {
    if (Test-Path -LiteralPath $to) { Remove-Item -LiteralPath $to -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $to | Out-Null
    foreach ($item in Get-ChildItem -LiteralPath $from -Force) {
        if ($item.Name -like 'record-toggle-*' -or $item.Name -eq 'crashes.log') { continue }
        if ($item.PSIsContainer) {
            Copy-DataFolder $item.FullName (Join-Path $to $item.Name)
        } else {
            Copy-Item -LiteralPath $item.FullName -Destination (Join-Path $to $item.Name) -Force
        }
    }
}

# --- Frame times ----------------------------------------------------------------------------

# Segments of a LARP_FRAMETIMES file: the times after each `# <label>` line; the ones before
# the first label are `start` (compiling, loading).
function Read-Segments([string]$path) {
    $segments = [System.Collections.Generic.List[object]]::new()
    $current = [pscustomobject]@{ Label = 'start'; Times = [System.Collections.Generic.List[double]]::new() }
    if (Test-Path -LiteralPath $path -PathType Leaf) {
        foreach ($line in [System.IO.File]::ReadLines($path)) {
            if ($line.StartsWith('#')) {
                if ($current.Times.Count -gt 0) { $segments.Add($current) }
                $current = [pscustomobject]@{ Label = $line.Substring(1).Trim(); Times = [System.Collections.Generic.List[double]]::new() }
            } elseif ($line.Trim()) {
                $us = 0.0
                if ([double]::TryParse($line.Trim(), [System.Globalization.NumberStyles]::Float, [cultureinfo]::InvariantCulture, [ref]$us)) { $current.Times.Add($us) }
            }
        }
    }
    if ($current.Times.Count -gt 0) { $segments.Add($current) }
    $segments
}

# Average fps, 1% and 0.1% low (the fps of the 99th and 99.9th percentile frame time) and the
# longest frame of a segment.
function Measure-Segment($segment) {
    $sorted = $segment.Times.ToArray()
    [array]::Sort($sorted)
    $n = $sorted.Length
    $mean = ($sorted | Measure-Object -Average).Average
    $at = { param($q) $sorted[[math]::Min($n - 1, [int][math]::Floor($q * $n))] }
    $f = { param($us) if ($us -gt 0) { [math]::Round(1e6 / $us, 1) } else { 0 } }
    [pscustomobject]@{
        Segment   = $segment.Label
        Frames    = $n
        AvgFps    = & $f $mean
        Low1Fps   = & $f (& $at 0.99)
        Low01Fps  = & $f (& $at 0.999)
        LongestMs = [math]::Round($sorted[$n - 1] / 1000, 1)
    }
}

# --- Scenes ---------------------------------------------------------------------------------

function Get-Scenes {
    if (-not (Test-Path -LiteralPath $Pack -PathType Container)) { throw "No pack folder '$Pack'." }
    if ($Scene.Count -eq 1 -and $Scene[0] -eq 'all') {
        $found = Get-ChildItem -LiteralPath $Pack -Directory | Where-Object { $_.Name -ne 'results' -and (Test-Path -LiteralPath (Join-Path $_.FullName 'data') -PathType Container) }
        if (-not $found) { throw "No scenes in '$Pack' (folders with a data\ folder). Make one with -Scene <name> -Freeze." }
        return $found | ForEach-Object { $_.Name }
    }
    $Scene
}

# NAME=value lines of a scene's scene.ini (# starts a comment).
function Read-SceneEnv([string]$dir) {
    $vars = [ordered]@{}
    $ini = Join-Path $dir 'scene.ini'
    if (Test-Path -LiteralPath $ini -PathType Leaf) {
        foreach ($line in Get-Content -LiteralPath $ini) {
            $line = ($line -split '#', 2)[0].Trim()
            if (-not $line) { continue }
            $kv = $line -split '=', 2
            if ($kv.Count -ne 2 -or -not $kv[0].Trim()) { throw "scene.ini in '$dir': '$line' is not NAME=value." }
            $vars[$kv[0].Trim()] = $kv[1].Trim()
        }
    }
    $vars
}

# The base variables, then the scene's, then the run's own.
function Join-Vars($base, $scene, $run) {
    $all = [ordered]@{}
    foreach ($table in @($base, $scene, $run)) { foreach ($e in $table.GetEnumerator()) { $all[$e.Key] = $e.Value } }
    $all
}

# Sets the environment for one run; returns what was there, for Restore-Env.
function Set-Env($vars) {
    $saved = @{}
    foreach ($k in $vars.Keys) {
        $saved[$k] = [Environment]::GetEnvironmentVariable($k, 'Process')
        [Environment]::SetEnvironmentVariable($k, [string]$vars[$k], 'Process')
    }
    $saved
}

function Restore-Env($saved) {
    foreach ($k in $saved.Keys) { [Environment]::SetEnvironmentVariable($k, $saved[$k], 'Process') }
}

# Starts the game and waits: for <out>\done (then a few seconds, so the last frame times are
# written), for the game to end, or for the time limit. Returns how it ended.
function Invoke-Game([string]$gameExe, [string]$out, [int]$limit, [bool]$waitForDone) {
    $arguments = @('run', "`"$gameExe`"", '--execute', '--console', $Console)
    $p = Start-Process -FilePath $exe -ArgumentList $arguments -WorkingDirectory $here -PassThru `
        -RedirectStandardError (Join-Path $out 'log.txt') -RedirectStandardOutput (Join-Path $out 'stdout.txt')
    $started = Get-Date
    $done = Join-Path $out 'done'
    while ($true) {
        if ($p.HasExited) { return "exited ($($p.ExitCode))" }
        if ($waitForDone -and (Test-Path -LiteralPath $done)) {
            Start-Sleep -Seconds 3
            if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
            $p.WaitForExit(15000) | Out-Null
            return 'done'
        }
        if (((Get-Date) - $started).TotalSeconds -gt $limit) {
            Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
            $p.WaitForExit(15000) | Out-Null
            return 'timeout'
        }
        Start-Sleep -Milliseconds 500
    }
}

# --- Main -----------------------------------------------------------------------------------

if ($Record -and $Freeze) { throw 'Give -Record or -Freeze, not both.' }
if (($Record -or $Freeze) -and ($Scene.Count -ne 1 -or $Scene[0] -eq 'all')) { throw '-Record and -Freeze take one -Scene name.' }
$gameExe = Resolve-Game $Game
$folders = Get-LauncherFolders $gameExe

if ($Freeze) {
    $dir = Join-Path $Pack $Scene[0]
    if (Get-Process -Name 'vodka', 'vodka-znver5' -ErrorAction SilentlyContinue) { throw 'Close the game first: its saves are still being written.' }
    if (-not (Test-Path -LiteralPath $folders.Data -PathType Container)) { throw "No data folder at '$($folders.Data)'." }
    Copy-DataFolder $folders.Data (Join-Path $dir 'data')
    Write-Host "Froze '$($folders.Data)' as scene '$($Scene[0])' ($dir\data)."
    if (-not (Test-Path -LiteralPath (Join-Path $dir 'route.txt'))) { Write-Host "Next: .\test-route.ps1 -Pack '$Pack' -Scene $($Scene[0]) -Record" }
    exit 0
}

if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw "vodka.exe is not beside this script ($here)." }
if (-not (Test-Path -LiteralPath (Join-Path $here 'D3D12\D3D12Core.dll'))) { throw 'The runtimes are missing: run play.ps1 (or the launcher) once first.' }

$base = [ordered]@{
    LARP_FSR_PATH        = (Join-Path $here 'fsr')
    LARP_FRAME_RATE      = "$FrameRate"
    LARP_CACHE_DIR       = $folders.Cache
    LARP_CROWD_DENSITY   = '0'
    LARP_TRAFFIC_DENSITY = '0'
    LARP_INPUT_RECORD    = ''
}
if ($Resolution) { $base['LARP_RESOLUTION'] = $Resolution }
$work = Join-Path ([System.IO.Path]::GetTempPath()) 'vodka-test-route'

if ($Record) {
    $dir = Join-Path $Pack $Scene[0]
    if (-not (Test-Path -LiteralPath (Join-Path $dir 'data') -PathType Container)) { throw "Scene '$($Scene[0])' has no data\ yet: save at the start spot, close the game, then -Freeze." }
    $route = Join-Path $dir 'route.txt'
    if (Test-Path -LiteralPath $route) { Copy-Item -LiteralPath $route -Destination "$route.bak" -Force }
    $out = Join-Path $work 'record'
    if (Test-Path -LiteralPath $out) { Remove-Item -LiteralPath $out -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $out | Out-Null
    $start = Join-Path $out 'start.txt'
    Set-Content -LiteralPath $start -Value '0s until-world a 1500' -Encoding ascii
    $data = Join-Path $out 'data'
    Copy-DataFolder (Join-Path $dir 'data') $data
    $vars = Join-Vars $base (Read-SceneEnv $dir) ([ordered]@{
            LARP_DATA_DIR = $data; LARP_INPUT_SCRIPT = $start; LARP_INPUT_SCRIPT_OUT = $out
            LARP_INPUT_RECORD = $route; LARP_FRAMETIMES = ''
        })
    Write-Host "Recording '$($Scene[0])'. The start screen is passed for you; play the route with a controller, then quit the game."
    $saved = Set-Env $vars
    try { $how = Invoke-Game $gameExe $out 86400 $false } finally { Restore-Env $saved }
    # The recording ends with `done` a moment after its last step.
    $last = 0.0
    foreach ($line in Get-Content -LiteralPath $route) {
        $m = [regex]::Match($line, '^w([0-9.]+)\s')
        if ($m.Success) { $last = [math]::Max($last, [double]::Parse($m.Groups[1].Value, [cultureinfo]::InvariantCulture)) }
    }
    Add-Content -LiteralPath $route -Value ('w{0} done' -f ([math]::Round($last + 2, 3)).ToString([cultureinfo]::InvariantCulture)) -Encoding ascii
    Write-Host "Recorded to $route ($how). Add 'w<seconds> mark <label>' and 'w<seconds> shot <name>' lines where you want segments and screenshots."
    Remove-Item -LiteralPath $out -Recurse -Force -ErrorAction SilentlyContinue
    exit 0
}

$scenes = @(Get-Scenes)
$results = Join-Path $Pack 'results'
$previous = Get-ChildItem -LiteralPath $results -Directory -ErrorAction SilentlyContinue |
    Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'summary.csv') } | Sort-Object Name | Select-Object -Last 1
$batch = Join-Path $results (Get-Date -Format 'yyyyMMdd-HHmmss')
New-Item -ItemType Directory -Force -Path $batch | Out-Null
$rows = [System.Collections.Generic.List[object]]::new()

foreach ($name in $scenes) {
    $dir = Join-Path $Pack $name
    $route = Join-Path $dir 'route.txt'
    if (-not (Test-Path -LiteralPath (Join-Path $dir 'data') -PathType Container)) { Write-Warning "Scene '$name' has no data\; skipped."; continue }
    if (-not (Test-Path -LiteralPath $route -PathType Leaf)) { Write-Warning "Scene '$name' has no route.txt; skipped."; continue }
    $sceneVars = Read-SceneEnv $dir
    for ($run = 1; $run -le $Runs; $run++) {
        $out = Join-Path $batch "$name-$run"
        New-Item -ItemType Directory -Force -Path $out | Out-Null
        Copy-Item -LiteralPath $route -Destination (Join-Path $out 'route.txt')
        $data = Join-Path $work "$name-data"
        Copy-DataFolder (Join-Path $dir 'data') $data
        $vars = Join-Vars $base $sceneVars ([ordered]@{
                LARP_DATA_DIR = $data; LARP_INPUT_SCRIPT = $route; LARP_INPUT_SCRIPT_OUT = $out
                LARP_FRAMETIMES = (Join-Path $out 'frametimes.txt')
            })
        Write-Host "[$name $run/$Runs] running..."
        $saved = Set-Env $vars
        try { $how = Invoke-Game $gameExe $out $TimeLimit $true } finally { Restore-Env $saved }
        Get-ChildItem -LiteralPath $data -Recurse -Filter 'crashes.log' -ErrorAction SilentlyContinue |
            Select-Object -First 1 | ForEach-Object { Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $out 'crashes.log') }
        Remove-Item -LiteralPath $data -Recurse -Force -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath (Join-Path $out 'done') -ErrorAction SilentlyContinue
        $measured = @(Read-Segments (Join-Path $out 'frametimes.txt') | ForEach-Object { Measure-Segment $_ })
        $lines = @("scene $name, run ${run}: $how", ($measured | Format-Table -AutoSize | Out-String -Width 200).TrimEnd())
        Set-Content -LiteralPath (Join-Path $out 'summary.txt') -Value $lines -Encoding utf8
        foreach ($m in $measured) {
            $rows.Add([pscustomobject]@{
                    Scene = $name; Run = $run; Result = $how; Segment = $m.Segment; Frames = $m.Frames
                    AvgFps = $m.AvgFps; Low1Fps = $m.Low1Fps; Low01Fps = $m.Low01Fps; LongestMs = $m.LongestMs
                })
        }
        $crash = if (Test-Path -LiteralPath (Join-Path $out 'crashes.log')) { ', crashes.log kept' } else { '' }
        Write-Host "[$name $run/$Runs] $how$crash"
    }
}

$csv = Join-Path $batch 'summary.csv'
# Windows PowerShell 5.1 writes a type line without -NoTypeInformation; 7 warns that it is obsolete.
$noType = if ($PSVersionTable.PSVersion.Major -lt 6) { @{ NoTypeInformation = $true } } else { @{} }
$rows | Export-Csv -LiteralPath $csv -Encoding utf8 @noType

# This batch beside the one before: each scene's segments in route order, averaged over runs.
function Get-Means($table) {
    $groups = [ordered]@{}
    foreach ($r in $table) {
        $key = "$($r.Scene)|$($r.Segment)"
        if (-not $groups.Contains($key)) { $groups[$key] = [System.Collections.Generic.List[object]]::new() }
        $groups[$key].Add($r)
    }
    foreach ($key in $groups.Keys) {
        $g = $groups[$key]
        [pscustomobject]@{
            Key       = $key; Scene = $g[0].Scene; Segment = $g[0].Segment
            AvgFps    = [math]::Round(($g | ForEach-Object { [double]$_.AvgFps } | Measure-Object -Average).Average, 1)
            Low1Fps   = [math]::Round(($g | ForEach-Object { [double]$_.Low1Fps } | Measure-Object -Average).Average, 1)
            LongestMs = ($g | ForEach-Object { [double]$_.LongestMs } | Measure-Object -Maximum).Maximum
        }
    }
}
$now = @(Get-Means $rows)
$before = @{}
if ($previous) { foreach ($b in Get-Means (Import-Csv -LiteralPath (Join-Path $previous.FullName 'summary.csv'))) { $before[$b.Key] = $b } }
$compare = $now | ForEach-Object {
    $b = $before[$_.Key]
    [pscustomobject]@{
        Scene         = $_.Scene
        Segment       = $_.Segment
        AvgFps        = $_.AvgFps
        AvgBefore     = if ($b) { $b.AvgFps } else { '' }
        Low1Fps       = $_.Low1Fps
        Low1Before    = if ($b) { $b.Low1Fps } else { '' }
        LongestMs     = $_.LongestMs
        LongestBefore = if ($b) { $b.LongestMs } else { '' }
    }
}
$title = if ($previous) { "This batch ($(Split-Path -Leaf $batch)) and the one before ($($previous.Name)):" } else { "This batch ($(Split-Path -Leaf $batch)); no earlier batch to compare with:" }
$text = @($title, ($compare | Format-Table -AutoSize | Out-String -Width 200).TrimEnd())
Set-Content -LiteralPath (Join-Path $batch 'compare.txt') -Value $text -Encoding utf8
$text | Write-Host
Write-Host "Results: $batch"

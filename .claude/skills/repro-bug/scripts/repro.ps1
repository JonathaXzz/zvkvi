<#
.SYNOPSIS
    Runs vodka.exe once to reproduce one GitHub issue and keeps everything that
    run wrote in a folder of its own: issue-<n>-<time>[-<label>]\ and a .zip of it.

.DESCRIPTION
    The run gets:
      - the reporter's settings (-Console, -Resolution, -FrameRate, -Env, -EnvFile);
      - Diagnostic Mode, as the launcher sets it (debug log, DRED, D3D12 debug layer,
        10 s stall watchdog, full backtraces, minidumps), unless -NoDiagnostic;
      - a data folder of its own (saves and settings.ini), so the maintainer's own
        saves are never touched; -Save copies the reporter's save into it;
      - the maintainer's shared shader cache, unless -FreshCache.
    LARP_* variables already set in this shell are removed for the run (and listed
    in run.txt), so only what is given here reaches the game.

    In the run folder:
      run.txt        issue, label, build, command, every variable, start, end, exit code
      specs.txt      card, driver, CPU, RAM, Windows
      larp.log       what vodka.exe wrote to stderr (the log)
      stdout.log     what it wrote to stdout
      crashes.log    crash reports, panics, GPU breadcrumbs
      frametimes.txt one line per present (LARP_FRAMETIMES)
      crash-*.dmp    minidumps (Diagnostic Mode)
      signature.txt  the lines that identify the failure, for comparing with the report
      data\          the run's own saves and settings.ini

    Writes nothing below a folder that holds .larp-root (the source tree).

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File repro.ps1 -Issue 331 -Vodka D:\vodka-rdna `
        -Resolution 2560x1440 -Env 'LARP_GUARD_MESH_INDIRECT=1' -Save .\default.zip -Label baseline
#>
param(
    [Parameter(Mandatory)] [int]$Issue,
    [string]$Vodka,
    [string]$Game,
    [ValidateSet('series-x', 'series-s')] [string]$Console = 'series-x',
    [string]$Resolution,
    [ValidateRange(20, 240)] [int]$FrameRate = 60,
    [string[]]$Env = @(),
    [string]$EnvFile,
    [string]$Save,
    [int]$Seconds = 0,
    [string]$Out = (Join-Path $env:LOCALAPPDATA 'vodka-rdna-repro'),
    [string]$Label,
    [switch]$NoDiagnostic,
    [switch]$FreshCache,
    [switch]$SkipIntro
)
$ErrorActionPreference = 'Stop'

function Find-LarpRoot([string]$path) {
    $dir = [IO.Path]::GetFullPath($path)
    while ($dir) {
        if (Test-Path -LiteralPath (Join-Path $dir '.larp-root') -PathType Leaf) { return $dir }
        $parent = Split-Path -Parent $dir
        if (-not $parent -or $parent -eq $dir) { break }
        $dir = $parent
    }
    return $null
}

function Hex([int]$code) { '0x{0:X8}' -f [BitConverter]::ToUInt32([BitConverter]::GetBytes($code), 0) }

# --- vodka.exe and the game ---------------------------------------------------
if (-not $Vodka) { throw 'Give -Vodka: the vodka.exe to test, or its folder (a release folder or target\release).' }
$Vodka = (Resolve-Path -LiteralPath $Vodka).Path
if ((Get-Item -LiteralPath $Vodka).PSIsContainer) { $Vodka = Join-Path $Vodka 'vodka.exe' }
if (-not (Test-Path -LiteralPath $Vodka -PathType Leaf)) { throw "No vodka.exe at $Vodka" }
$here = Split-Path -LiteralPath $Vodka

$note = Join-Path $here 'play.txt'
if (-not $Game -and (Test-Path -LiteralPath $note)) { $Game = (Get-Content -LiteralPath $note -TotalCount 1).Trim() }
if (-not $Game) { throw 'Give -Game: the game folder (the one with MicrosoftGame.config).' }
if (Test-Path -LiteralPath $Game -PathType Container) {
    $manifest = Join-Path $Game 'MicrosoftGame.config'
    if (-not (Test-Path -LiteralPath $manifest -PathType Leaf)) { throw "No MicrosoftGame.config in '$Game'." }
    $named = [regex]::Match((Get-Content -LiteralPath $manifest -Raw), '<Executable\s[^>]*?Name\s*=\s*["'']([^"''/\\:]+\.exe)["'']', 'IgnoreCase')
    if (-not $named.Success) { throw "MicrosoftGame.config in '$Game' names no executable." }
    $Game = Join-Path $Game $named.Groups[1].Value
}
if (-not (Test-Path -LiteralPath $Game -PathType Leaf)) { throw "No game at '$Game'." }

# --- the run folder -----------------------------------------------------------
$Out = [IO.Path]::GetFullPath($Out)
$root = Find-LarpRoot $Out
if ($root) { throw "-Out $Out is inside the source tree ($root holds .larp-root): game-derived logs may not go there. Pick a folder outside it." }
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$name = "issue-$Issue-$stamp" + $(if ($Label) { '-' + ($Label -replace '[^\w.-]', '_') } else { '' })
$run = Join-Path $Out $name
$data = Join-Path $run 'data'
New-Item -ItemType Directory -Force -Path $run, $data | Out-Null

# The shared shader cache (found as play.ps1 finds it), so a run does not compile for 25 minutes.
$base = Join-Path $env:APPDATA 'app.vglalala.vodka-rdna'
$paths = $null
foreach ($cfg in @((Join-Path $here 'launcher-config.json'), (Join-Path $base 'launcher-config.json'))) {
    if (Test-Path -LiteralPath $cfg -PathType Leaf) {
        $base = Split-Path -LiteralPath $cfg
        try { $paths = (Get-Content -LiteralPath $cfg -Raw -Encoding UTF8 | ConvertFrom-Json).paths } catch { }
        break
    }
}
$cache = if ($FreshCache) { Join-Path $run 'cache' } elseif ($paths -and $paths.cacheDir) { $paths.cacheDir } else { Join-Path $base 'cache' }
New-Item -ItemType Directory -Force -Path $cache | Out-Null

# The reporter's save: a zip or a folder, copied into the run's own data folder.
if ($Save) {
    $title = Join-Path $data '7952987A'
    New-Item -ItemType Directory -Force -Path $title | Out-Null
    if ((Get-Item -LiteralPath $Save).PSIsContainer) {
        Copy-Item -Path (Join-Path $Save '*') -Destination $title -Recurse -Force
    } else {
        Expand-Archive -LiteralPath $Save -DestinationPath $title -Force
    }
}

# --- the environment ----------------------------------------------------------
$vars = [ordered]@{}
$vars['LARP_LOG'] = if ($NoDiagnostic) { 'info' } else { 'info,larp=debug' }
$vars['NO_COLOR'] = '1'
$vars['RUST_BACKTRACE'] = if ($NoDiagnostic) { '1' } else { 'full' }
if (-not $NoDiagnostic) {
    $vars['LARP_DIAGNOSTIC'] = '1'
    $vars['LARP_D3D12_DRED'] = '1'
    $vars['LARP_D3D12_DEBUG'] = '1'
    $vars['LARP_STALL_S'] = '10'
}
$vars['LARP_CRASH_LOG'] = Join-Path $run 'crashes.log'
$vars['LARP_CRASH_DUMP_DIR'] = $run
$vars['LARP_FRAMETIMES'] = Join-Path $run 'frametimes.txt'
$vars['LARP_DATA_DIR'] = $data
$vars['LARP_CACHE_DIR'] = $cache
$vars['LARP_FRAME_RATE'] = "$FrameRate"
if ($Resolution) { $vars['LARP_RESOLUTION'] = $Resolution }
$fsr = Join-Path $here 'fsr'
if (Test-Path -LiteralPath $fsr) { $vars['LARP_FSR_PATH'] = $fsr }
if ($SkipIntro) { $vars['LARP_SKIP_INTRO'] = '1' }
$extra = @($Env)
if ($EnvFile) { $extra += @(Get-Content -LiteralPath $EnvFile | Where-Object { $_ -match '\S' -and $_ -notmatch '^\s*#' }) }
foreach ($pair in $extra) {
    $k, $v = $pair -split '=', 2
    if (-not $k -or $null -eq $v) { throw "Not KEY=VALUE: $pair" }
    $vars[$k.Trim()] = $v.Trim()
}

$gameArgs = @('run', $Game, '--execute', '--console', $Console, '--')
if ($SkipIntro) { $gameArgs += '-skipToIIS' }
$quoted = $gameArgs | ForEach-Object { if ($_ -match '\s') { '"' + $_ + '"' } else { $_ } }

# --- specs --------------------------------------------------------------------
$specs = @()
foreach ($v in Get-CimInstance Win32_VideoController) {
    $date = if ($v.DriverDate) { $v.DriverDate.ToString('yyyy-MM-dd') } else { '?' }
    $specs += "gpu: $($v.Name) (driver $($v.DriverVersion), $date)"
}
$specs += 'cpu: ' + (Get-CimInstance Win32_Processor | Select-Object -First 1).Name.Trim()
$specs += 'ram: ' + [math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB, 1) + ' GB'
$os = Get-CimInstance Win32_OperatingSystem
$specs += "windows: $($os.Caption) $($os.Version)"
$specs += "vodka.exe: $Vodka"
$specs | Set-Content -LiteralPath (Join-Path $run 'specs.txt') -Encoding utf8

# --- run ----------------------------------------------------------------------
# Only this run's variables: inherited LARP_* would make the run differ from the report.
$inherited = @(Get-ChildItem env: | Where-Object { $_.Name -like 'LARP_*' })
$saved = @{}
foreach ($e in $inherited) { $saved[$e.Name] = $e.Value; Remove-Item -LiteralPath "env:$($e.Name)" }
foreach ($k in $vars.Keys) { if (-not $saved.ContainsKey($k)) { $saved[$k] = [Environment]::GetEnvironmentVariable($k, 'Process') } }

$log = Join-Path $run 'larp.log'
$outLog = Join-Path $run 'stdout.log'
$start = Get-Date
$timedOut = $false
try {
    foreach ($k in $vars.Keys) { [Environment]::SetEnvironmentVariable($k, $vars[$k], 'Process') }
    Write-Host "Run folder: $run"
    Write-Host "Starting vodka.exe for issue #$Issue$(if ($Seconds) { ", stopped after $Seconds s" })."
    $p = Start-Process -FilePath $Vodka -ArgumentList $quoted -WorkingDirectory $here -PassThru `
        -RedirectStandardError $log -RedirectStandardOutput $outLog
    $null = $p.Handle  # keeps the exit code readable on Windows PowerShell 5.1
    if ($Seconds -gt 0) {
        if (-not $p.WaitForExit($Seconds * 1000)) {
            $timedOut = $true
            Stop-Process -Id $p.Id -Force
            $p.WaitForExit()
        }
    } else {
        $p.WaitForExit()
    }
    $code = $p.ExitCode
} finally {
    foreach ($k in $saved.Keys) { [Environment]::SetEnvironmentVariable($k, $saved[$k], 'Process') }
}
$end = Get-Date

# --- what happened ------------------------------------------------------------
$build = (Select-String -LiteralPath $log -Pattern 'vodka build' -ErrorAction SilentlyContinue | Select-Object -First 1).Line
$exitText = if ($timedOut) { "stopped by -Seconds $Seconds (still running then)" } else { "$code ($(Hex $code))" }
$lines = @(
    "issue: #$Issue",
    "label: $Label",
    "build: $build",
    "command: `"$Vodka`" $($quoted -join ' ')",
    "start: $($start.ToString('s'))",
    "end: $($end.ToString('s')) ($([int]($end - $start).TotalSeconds) s)",
    "exit: $exitText",
    "inherited LARP_* (removed for the run): $(($inherited | ForEach-Object { "$($_.Name)=$($_.Value)" }) -join '; ')",
    'environment:'
) + @($vars.Keys | ForEach-Object { "  $_=$($vars[$_])" })
$lines | Set-Content -LiteralPath (Join-Path $run 'run.txt') -Encoding utf8

# The lines that identify a failure: exception codes, offsets, device removal,
# breadcrumbs, stalls, panics, and every warn/error line.
$sig = '0x[0-9A-Fa-f]{8}|\+0x[0-9a-f]+|device (removed|hung|reset)|DRED|breadcrumb|command \d+ \(op \d+\)|stall|panicked|exception|assert|\bERROR\b|\bWARN\b'
$found = foreach ($f in @('crashes.log', 'larp.log', 'stdout.log')) {
    $path = Join-Path $run $f
    if (Test-Path -LiteralPath $path) {
        Select-String -LiteralPath $path -Pattern $sig | Select-Object -First 200 | ForEach-Object { "${f}:$($_.LineNumber): $($_.Line)" }
    }
}
@("exit: $exitText") + @($found) | Set-Content -LiteralPath (Join-Path $run 'signature.txt') -Encoding utf8

# --- the zip, with the Windows user name replaced -----------------------------
$stage = Join-Path $env:TEMP "$name-zip"
New-Item -ItemType Directory -Force -Path $stage | Out-Null
$user = [regex]::Escape($env:USERNAME)
foreach ($f in Get-ChildItem -LiteralPath $run -File) {
    if ($f.Extension -in '.log', '.txt') {
        $text = Get-Content -LiteralPath $f.FullName -Raw
        if ($null -eq $text) { $text = '' }
        $text -replace "(?i)(Users[\\/])$user(?=[\\/])", '$1<user>' |
            Set-Content -LiteralPath (Join-Path $stage $f.Name) -Encoding utf8
    } elseif ($f.Length -le 64MB) {
        Copy-Item -LiteralPath $f.FullName -Destination $stage
    }
}
$ini = Get-ChildItem -LiteralPath $data -Recurse -Filter 'settings.ini' -ErrorAction SilentlyContinue | Select-Object -First 1
if ($ini) { Copy-Item -LiteralPath $ini.FullName -Destination $stage }
$zip = "$run.zip"
Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip -Force
Remove-Item -LiteralPath $stage -Recurse -Force

Write-Host ''
Get-Content -LiteralPath (Join-Path $run 'run.txt') -TotalCount 7 | Write-Host
Write-Host "Logs: $run"
Write-Host "Zip:  $zip"

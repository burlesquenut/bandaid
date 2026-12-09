# Starts the game with bandaid (target\release\bandaid.exe, built as README.md says), in its window,
# and waits for it to end. Started by series-x.cmd (the game sees an Xbox Series X) and series-s.cmd
# (which passes -SeriesS); both hand on -Intro, which keeps the game's intro video.
#
# The game's program is read from game-dir.txt (configure.cmd writes it), the rest from options.ini,
# both in this folder, at each launch. The log is logs\play.log here (written anew at each launch).
# The shader cache and the game's saves and settings go where options.ini says: by default larp's
# own folders (%LOCALAPPDATA%\larp\cache and \data), so a cache larp made is used as it is.
param([switch]$Intro, [switch]$SeriesS)
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $PSScriptRoot
# A release keeps bandaid.exe beside this script (bin\); a source tree builds it into target\release.
$exe = Join-Path $PSScriptRoot 'bandaid.exe'
if (-not (Test-Path $exe)) { $exe = Join-Path $here 'target\release\bandaid.exe' }
if (-not (Test-Path $exe)) { throw "no $exe`: build it first (cargo build --release -p larp)" }
$core = Join-Path (Split-Path -Parent $exe) 'D3D12\D3D12Core.dll'
if (-not (Test-Path $core)) { throw "no ${core}: run configure.cmd (it puts the D3D12 runtime there, scripts\agility.ps1)" }

$gameFile = Join-Path $here 'game-dir.txt'
if (-not (Test-Path $gameFile)) { throw 'no game-dir.txt: run configure.cmd first' }
$title = (Get-Content $gameFile -TotalCount 1).Trim([char]0xFEFF).Trim()
# A folder (as configure.cmd once wrote): its one program.
if (Test-Path $title -PathType Container) {
    $programs = @(Get-ChildItem $title -Filter *.exe -File)
    if ($programs.Count -ne 1) { throw "not one .exe in ${title}: run configure.cmd again" }
    $title = $programs[0].FullName
}
if (-not (Test-Path $title -PathType Leaf)) { throw "no game at ${title}: run configure.cmd again" }

# options.ini: `key = value` lines, `;` starts a comment. A key left out keeps the value below.
$ini = Join-Path $here 'options.ini'
$opt = @{ frame_rate = '60'; stream_budget = 'default'; warm_up = 'used'; mfg_unlocker = 'off'; resolution = 'default'; display_mode = 'window'; monitor = 'main'; priority = 'normal'; ds_triggers = 'auto'; ds_lightbar = 'default'; cache_dir = 'default'; data_dir = 'default'; dlss_dir = 'none'; fsr_dir = 'none' }
if (Test-Path $ini) {
    foreach ($line in Get-Content $ini) {
        $t = ($line -replace '[;#].*$', '').Trim()
        if (-not $t) { continue }
        $k, $v = $t -split '=', 2 | ForEach-Object { $_.Trim() }
        $k = $k.ToLowerInvariant()
        if ($null -eq $v -or -not $opt.ContainsKey($k)) { throw "${ini}: not an option: $line" }
        $opt[$k] = $v.Trim('"')
    }
}
if ($opt['frame_rate'] -notin '30', '40', '60') {
    throw "${ini}: frame_rate is 30, 40 or 60, not $($opt['frame_rate'])"
}
if ($opt['stream_budget'] -notmatch '^(default|[1-9][0-9]{0,6})$') {
    throw "${ini}: stream_budget is default or a number of MB (as 2000), not $($opt['stream_budget'])"
}
if ($opt['monitor'] -notmatch '^(main|[1-9][0-9]?)$') {
    throw "${ini}: monitor is main or a display's number (as 2), not $($opt['monitor'])"
}
if ($opt['priority'] -notin 'normal', 'above', 'high') {
    throw "${ini}: priority is normal, above or high, not $($opt['priority'])"
}
if ($opt['ds_triggers'] -notin 'auto', 'on', 'off') {
    throw "${ini}: ds_triggers is auto, on or off, not $($opt['ds_triggers'])"
}
if ($opt['ds_lightbar'] -notin 'default', 'red', 'amber', 'white', 'magenta', 'off') {
    throw "${ini}: ds_lightbar is default, red, amber, white, magenta or off, not $($opt['ds_lightbar'])"
}
if ($opt['display_mode'] -notin 'window', 'borderless') {
    throw "${ini}: display_mode is window or borderless, not $($opt['display_mode'])"
}
if ($opt['mfg_unlocker'] -notin 'off', 'on') {
    throw "${ini}: mfg_unlocker is off or on, not $($opt['mfg_unlocker'])"
}
if ($opt['warm_up'] -notin 'used', 'all') {
    throw "${ini}: warm_up is used or all, not $($opt['warm_up'])"
}
if ($opt['resolution'] -notmatch '^(default|[1-9][0-9]{2,4}x[1-9][0-9]{2,4})$') {
    throw "${ini}: resolution is default or a size (as 1920x1080), not $($opt['resolution'])"
}

# Only bandaid's settings: no LARP_ switch is taken over from the shell this is started in.
Get-ChildItem env:LARP_* | ForEach-Object { Remove-Item "env:$($_.Name)" }
$switches = [ordered]@{
    LARP_PERF_OVERLAY = '1'; LARP_DEFER = '1'; LARP_DEFER_WORKERS = '8'; LARP_INSN_RECORD = '1'
    LARP_D3D12_BACKGROUND = '0'; LARP_PATCH_CLZERO = '1'; LARP_FEED_COPY = 'unlocked'; LARP_HEAP_LOOKS = 'lean'
    LARP_HEAP_AHEAD = '1'; LARP_FEED_SEND = 'prepared'; LARP_TRIM = '1'; LARP_QOS = 'high'
    LARP_REPLAY = 'lean'; LARP_EXEC_BATCH = '1'; LARP_OPUS = 'lib'; LARP_INFLATE = 'libdeflate'
    LARP_PIECES = 'fast'; LARP_PIECES_TAKE = 'apart'; LARP_TEX_AHEAD = '1'; LARP_OVERLAY_THREAD = '1'
    LARP_CHAIN_PRIO = 'title'; LARP_LOCK_BOOST = '1'; LARP_CORES = 'smt'; LARP_XLATE_PLACE = 'slow-first'
    LARP_NO_BOOST = '1'; LARP_ARENA_KEEP = '256'; LARP_HOST_DEDUPE = '1'; LARP_EXEC_HELP = '1'
    LARP_COPY_FAST = '1'; LARP_VIEW_LEAKS = '1'; LARP_VIEW_FINISH_GUARD = '1'; LARP_AUDIO_MIX_UNLOCK = '1'
    LARP_APU_AHEAD = '1'; LARP_DSP_AHEAD = '1'; LARP_MADE_YIELD = '1'; LARP_CARD_MARKS = 'lists'
    LARP_MESH_WARM = '1'; LARP_PIPE_SKIP = 'wide'; LARP_COMPILE_ASYNC = '1'; LARP_INPLACE = '1'; LARP_CONTROLS = 'mnk'
    LARP_MOUSE_THREAD = '1'; LARP_MENU = 'imgui'; LARP_AUDIO_HELPER = 'fast'; LARP_WARM = 'used'; LARP_BACKBUFFER_BUDGET = 'fit'; LARP_MEMORY_SAVER = '1'; LARP_DRIVER_CACHE_TRIM = '1'
    LARP_COPY_SLABS = '1'; LARP_ONE_MAKER = '1'; LARP_BUFFER_AHEAD = '1'; LARP_PLANE_COMPOSITE = '1'; LARP_HEAP_COPY_COMPACT = '1'
}
foreach ($k in $switches.Keys) { Set-Item "env:$k" $switches[$k] }
# A folder given relative (as libs\dlss in a release) is under this folder, wherever bandaid is started from.
foreach ($k in 'cache_dir', 'data_dir', 'dlss_dir', 'fsr_dir') {
    if ($opt[$k] -notin 'default', 'none' -and -not [IO.Path]::IsPathRooted($opt[$k])) { $opt[$k] = Join-Path $here $opt[$k] }
}
$env:LARP_FRAME_RATE = $opt['frame_rate']
# warm_up = all: every listed pipeline made at the start (LARP_WARM=all), not only those earlier runs drew with.
if ($opt['warm_up'] -eq 'all') { $env:LARP_WARM = 'all' }
# mfg_unlocker = on: the MFG Unlocker's winmm.dll is loaded before the graphics device (LARP_MFG_UNLOCKER=1).
if ($opt['mfg_unlocker'] -eq 'on') { $env:LARP_MFG_UNLOCKER = '1' }
# display_mode = borderless: the window starts borderless over its monitor (LARP_DISPLAY_MODE); Alt+Enter switches.
if ($opt['display_mode'] -eq 'borderless') { $env:LARP_DISPLAY_MODE = 'borderless' }
# monitor = a number: the window opens on that display (LARP_MONITOR).
if ($opt['monitor'] -ne 'main') { $env:LARP_MONITOR = $opt['monitor'] }
# ds_triggers on/off and ds_lightbar fix what the DualSense gets (LARP_DS_TRIGGERS, LARP_DS_LIGHTBAR); auto/default leave it.
if ($opt['ds_triggers'] -eq 'on') { $env:LARP_DS_TRIGGERS = '1' } elseif ($opt['ds_triggers'] -eq 'off') { $env:LARP_DS_TRIGGERS = '0' }
if ($opt['ds_lightbar'] -ne 'default') { $env:LARP_DS_LIGHTBAR = $opt['ds_lightbar'] }
if ($opt['resolution'] -ne 'default') { $env:LARP_RESOLUTION = $opt['resolution'] }
if ($opt['cache_dir'] -ne 'default') { $env:LARP_CACHE_DIR = $opt['cache_dir'] }
if ($opt['data_dir'] -ne 'default') { $env:LARP_DATA_DIR = $opt['data_dir'] }
if ($opt['dlss_dir'] -ne 'none') { $env:LARP_DLSS_PATH = $opt['dlss_dir'] }
if ($opt['fsr_dir'] -ne 'none') { $env:LARP_FSR_PATH = $opt['fsr_dir'] }

$logs = Join-Path $here 'logs'
New-Item -ItemType Directory -Force $logs | Out-Null
$log = Join-Path $logs 'play.log'
Set-Location $here
$args_ = @('run', "`"$title`"", '--execute')
if ($SeriesS) { $args_ += @('--console', 'series-s') }
if ($opt['stream_budget'] -ne 'default') { $args_ += @('--stream-budget', $opt['stream_budget']) }
$args_ += '--'
if (-not $Intro) { $args_ += '-skipToIIS' }
Write-Host "game: $title, as an Xbox Series $(if ($SeriesS) { 'S' } else { 'X' })"
Write-Host "options.ini: $($opt['frame_rate']) frames a second, resolution $($opt['resolution']), stream budget $($opt['stream_budget'])"
Write-Host "cache: $(if ($env:LARP_CACHE_DIR) { $env:LARP_CACHE_DIR } else { 'larp''s own (%LOCALAPPDATA%\larp\cache)' })"
Write-Host "log:  $log"
# NVIDIA's shader heap, once per PC (scripts\nvprofile.ps1; LARP_NVPROFILE=0 skips it).
& (Join-Path $PSScriptRoot 'nvprofile.ps1') -Exe $exe -Once
$p = Start-Process -FilePath $exe -ArgumentList $args_ -NoNewWindow -PassThru `
    -RedirectStandardOutput $log -RedirectStandardError "$log.err"
$null = $p.Handle
# priority: the game's process priority class (options.ini; normal leaves Windows' own).
if ($opt['priority'] -ne 'normal') {
    try { $p.PriorityClass = $(if ($opt['priority'] -eq 'high') { 'High' } else { 'AboveNormal' }) }
    catch { Write-Host "priority: not set ($($_.Exception.Message))" }
}
$p.WaitForExit()
Get-Content "$log.err" | Add-Content $log
Remove-Item -LiteralPath "$log.err"
Write-Host "exit $($p.ExitCode)"
exit $p.ExitCode

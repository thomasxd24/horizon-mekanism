<#
  End-to-end check of horizon-mekanism in the real game, on a Windows machine with the Horizon
  launcher installed, signed in and a Nightly prepared (VM Windows). See docs/E2E.md.

  1. Builds the given mekanism_horizon.hmod into its own instance (default "Mekanism E2E"), never the
     instance Thomas plays.
  2. Load test: a dedicated server on a fresh world with the mod; it must reach "Done", place
     a few Mekanism blocks and stop cleanly, with no crash, panic, refused part/recipe/tag or
     ERROR line.
  3. With -GameTests: a second fresh server with --game-tests runs `test runall`.

  Writes into -Out: build.log, load.log, gametests.log, result.json, and DONE when finished.
  Exit code 0 only when every step passed.
#>
param(
    [Parameter(Mandatory = $true)][string]$Hmod,
    [Parameter(Mandatory = $true)][string]$Out,
    [string]$HorizonCommit = "4d72ee1",
    [string]$Instance = "mekanism-e2e",
    [switch]$GameTests,
    [switch]$SkipBuild,
    [int]$StartTimeout = 1200,
    [int]$TestTimeout = 900
)
$ErrorActionPreference = "Stop"
$launcher = "$env:LOCALAPPDATA\Programs\Horizon Launcher\horizon-launcher.exe"
$versions = "$env:APPDATA\horizon-launcher\versions"
New-Item -ItemType Directory -Force $Out | Out-Null
Remove-Item -Force -ErrorAction SilentlyContinue "$Out\DONE", "$Out\result.json"
# One run at a time: they share C:\hz-e2e\game, run-load and run-gametests, and the VM's port 25565.
# Windows gives the lock back when the process ends, however it ends.
$lock = New-Object Threading.Mutex($false, "Global\hz-e2e")
try { [void]$lock.WaitOne() } catch [Threading.AbandonedMutexException] { }
$result = [ordered]@{ ok = $false; steps = [ordered]@{}; failures = @(); tests = @() }

function Save-Result {
    $result | ConvertTo-Json -Depth 6 | Set-Content -Encoding UTF8 "$Out\result.json"
}
function Fail([string]$step, [string]$why) {
    $script:result.failures += "${step}: $why"
}
function Launcher([string]$arguments, [string]$log) {
    $p = Start-Process $launcher -ArgumentList $arguments -RedirectStandardOutput "$log.out" -RedirectStandardError "$log.err" -WindowStyle Hidden -Wait -PassThru
    Get-Content "$log.out", "$log.err" -ErrorAction SilentlyContinue | Add-Content $log
    Remove-Item "$log.out", "$log.err" -ErrorAction SilentlyContinue
    return $p.ExitCode
}
# Reads a file another process is still writing.
function Read-Shared([string]$path) {
    if (-not (Test-Path $path)) { return "" }
    $fs = [IO.File]::Open($path, 'Open', 'Read', 'ReadWrite')
    try { return (New-Object IO.StreamReader($fs)).ReadToEnd() } finally { $fs.Close() }
}

# Lines that are fine on every run of this Horizon (checked on c666da0 and 4d72ee1 without the mod's
# problems). Anything else matching $bad fails the run.
$benign = @(
    'ambient_entity_effect: no such vanilla particle',
    'Chat, message commands, signs, books and anvil names are not filtered',
    'Unknown or incomplete command',
    '<--\[HERE\]'
)
$bad = '(?i)(panic|panicked|refused|crash report|\bERROR\b|/ERROR\]|No component with type|couldn''t read|failed to (load|parse|read|decode)|unknown (item|block|tag|component)|missing (model|texture)|stack backtrace)'

function Find-Problems([string]$text, [string]$step) {
    foreach ($line in ($text -split "`r?`n")) {
        if ($line -notmatch $bad) { continue }
        $ok = $false
        foreach ($b in $benign) { if ($line -match $b) { $ok = $true; break } }
        # Test failures are reported by the game test step, not as log errors.
        if ($line -match ' failed! |required test\(s\) failed') { $ok = $true }
        if (-not $ok) { Fail $step $line.Trim() }
    }
}

# ---- 1. Build -----------------------------------------------------------------------------
$buildLog = "$Out\build.log"
Remove-Item $buildLog -ErrorAction SilentlyContinue
if (-not $SkipBuild) {
    $base = Get-ChildItem $versions -Directory -Filter "nightly-*-$HorizonCommit" | Sort-Object Name | Select-Object -Last 1
    if (-not $base) { Fail "build" "no installed Nightly for Horizon $HorizonCommit (run the launcher's update and prepare)"; Save-Result; "x" | Set-Content "$Out\DONE"; exit 2 }
    $instDir = "$env:APPDATA\horizon\instances\$Instance"
    if (-not (Test-Path $instDir)) { Launcher "instance create `"Mekanism E2E`"" $buildLog | Out-Null }
    Launcher "instance version $Instance $($base.Name)" $buildLog | Out-Null
    New-Item -ItemType Directory -Force "$instDir\horizon-native-mods" | Out-Null
    Remove-Item "$instDir\horizon-native-mods\*" -Force -ErrorAction SilentlyContinue
    # The file is named after the mod's id (horizon-mod.toml `id`, mekanism_horizon), which
    # horizon-mods.txt turns on.
    $modId = [IO.Path]::GetFileNameWithoutExtension($Hmod)
    Copy-Item $Hmod "$instDir\horizon-native-mods\$modId.hmod" -Force
    "mod.${modId}:true" | Set-Content "$instDir\horizon-mods.txt"
    $t = Get-Date
    $code = Launcher "native-build --trust-native-code --instance $Instance" $buildLog
    $result.steps.build = @{ exit = $code; seconds = [int]((Get-Date) - $t).TotalSeconds }
    if ($code -ne 0) { Fail "build" "native-build exited $code (see build.log)" }
}
$list = "$Out\instances.txt"
Remove-Item $list -ErrorAction SilentlyContinue
Launcher "instance list" $list | Out-Null
$m = Select-String -Path $list -Pattern "\($Instance\).*(native-[0-9a-f]+-[0-9a-f]+)" | Select-Object -First 1
if (-not $m) { Fail "build" "instance $Instance has no native build"; Save-Result; "x" | Set-Content "$Out\DONE"; exit 1 }
$game = Join-Path $versions $m.Matches[0].Groups[1].Value
# Since Nightly 2026-12-23 a game started from inside the launcher's data folder refuses to run
# unless the launcher registered the run ("... isn't registered in ...\run-leases", exit 78). A
# copy outside that folder has no run-leases ancestor, so it starts as a standalone install.
$copy = "C:\hz-e2e\game"
robocopy $game $copy /MIR /NFL /NDL /NJH /NJS /NP | Out-Null
if ($LASTEXITCODE -ge 8) { Fail "build" "robocopy of $game to $copy failed ($LASTEXITCODE)"; Save-Result; "x" | Set-Content "$Out\DONE"; exit 1 }
if (-not $SkipBuild) {
    # The launcher keeps every native build (0.4 GB each), and thirty of them once filled the disk.
    # The copy is all this run needs: this run's own build goes, unless another instance uses it.
    $built = Split-Path $game -Leaf
    Launcher "instance version $Instance $($base.Name)" $buildLog | Out-Null
    $uses = Get-Content "$env:APPDATA\horizon-launcher\instances.json" -Raw -ErrorAction SilentlyContinue
    $mine = Select-String -Path $buildLog -SimpleMatch "$built built and selected" -Quiet
    if ($mine -and $uses -and -not $uses.Contains($built)) { Remove-Item -Recurse -Force $game -ErrorAction SilentlyContinue }
}
$game = $copy
# The Nightly keeps the game's resources under .local\horizon-client\<game version> (26.3, 26.4.1...).
$resources = Get-ChildItem $versions -Directory -Filter "nightly-*-$HorizonCommit" | Sort-Object Name | Select-Object -Last 1 | ForEach-Object {
    Get-ChildItem "$($_.FullName)\.local\horizon-client" -Directory | Where-Object { $_.Name -match '^\d+(\.\d+)+$' } | Sort-Object Name | Select-Object -Last 1 -ExpandProperty FullName
}
$result.game = $game

# ---- server runner --------------------------------------------------------------------------
# Starts a dedicated server on a fresh world in $dir, waits for "Done", feeds it $commands
# (strings, or scriptblocks returning $true when it may go on), stops it and returns the log.
function Run-Server([string]$name, [string[]]$extra, [object[]]$commands, [int]$timeout) {
    $dir = "C:\hz-e2e\run-$name"
    Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
    New-Item -ItemType Directory $dir | Out-Null
    "eula=true" | Set-Content "$dir\eula.txt"
    @("online-mode=false", "spawn-protection=0", "level-seed=e2e", "max-tick-time=-1", "sync-chunk-writes=false", "pause-when-empty-seconds=-1") | Set-Content "$dir\server.properties"
    $sargs = @('--dedicated', '--nogui', '--world', $name, '--resources', "`"$resources`"") + $extra
    $psi = New-Object Diagnostics.ProcessStartInfo
    $psi.FileName = "cmd.exe"
    $psi.Arguments = "/c `"`"$game\horizon-client.exe`" $($sargs -join ' ') > out.txt 2> err.txt`""
    $psi.WorkingDirectory = $dir
    $psi.UseShellExecute = $false
    $psi.RedirectStandardInput = $true
    $psi.CreateNoWindow = $true
    $p = [Diagnostics.Process]::Start($psi)
    $script:serverDir = $dir
    $t = Get-Date
    $info = [ordered]@{ done = $false; exit = $null; seconds = 0 }
    while (-not $p.HasExited -and ((Get-Date) - $t).TotalSeconds -lt $StartTimeout) {
        # Ahead of a build another chat runs on this VM, which made the start time out.
        Get-Process horizon-client -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$game\*" } | ForEach-Object { try { $_.PriorityClass = 'High' } catch { } }
        if ((Read-Shared "$dir\out.txt") -match 'Done \(') { $info.done = $true; break }
        Start-Sleep 2
    }
    $info.startSeconds = [int]((Get-Date) - $t).TotalSeconds
    if ($info.done) {
        foreach ($c in $commands) {
            if ($c -is [scriptblock]) {
                $w = Get-Date
                while (-not $p.HasExited -and ((Get-Date) - $w).TotalSeconds -lt $timeout) {
                    if (& $c (Read-Shared "$dir\out.txt")) { break }
                    Start-Sleep 3
                }
            } else {
                $p.StandardInput.WriteLine($c)
                $p.StandardInput.Flush()
                Start-Sleep 1
            }
        }
    }
    if (-not $p.HasExited) {
        $p.StandardInput.WriteLine("stop")
        $p.StandardInput.Flush()
        if (-not $p.WaitForExit(120000)) {
            Get-CimInstance Win32_Process -Filter "Name='horizon-client.exe'" | Where-Object { $_.CommandLine -like "*--world $name *" } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
            $p.Kill()
            $info.killed = $true
        }
    }
    $p.WaitForExit()
    Start-Sleep 1
    $info.exit = $p.ExitCode
    $info.seconds = [int]((Get-Date) - $t).TotalSeconds
    $log = (Read-Shared "$dir\out.txt") + "`n----- stderr -----`n" + (Read-Shared "$dir\err.txt")
    $crashes = Get-ChildItem "$dir\crash-reports" -File -ErrorAction SilentlyContinue
    foreach ($c in $crashes) { $log += "`n----- $($c.Name) -----`n" + (Get-Content $c.FullName -Raw) }
    $info.crashReports = @($crashes | ForEach-Object Name)
    return @{ info = $info; log = $log }
}

# ---- 2. Load test -------------------------------------------------------------------------
if ($result.failures.Count -eq 0) {
    $probe = @(
        "forceload add 0 0",
        "setblock 0 120 0 mekanism:enrichment_chamber",
        "setblock 1 120 0 mekanism:creative_energy_cube",
        "setblock 2 120 0 mekanism:basic_universal_cable",
        "setblock 3 120 0 mekanismgenerators:solar_generator",
        { param($o) $true }
    )
    $r = Run-Server "load" @() $probe 60
    $r.log | Set-Content -Encoding UTF8 "$Out\load.log"
    $result.steps.load = $r.info
    if (-not $r.info.done) { Fail "load" "the server never reached Done (exit $($r.info.exit))" }
    if ($r.info.crashReports.Count -gt 0) { Fail "load" "crash report: $($r.info.crashReports -join ', ')" }
    if ($r.info.killed) { Fail "load" "the server did not stop within 120 s" }
    elseif ($r.info.done -and $r.info.exit -ne 0) { Fail "load" "the server exited $($r.info.exit)" }
    $placed = ([regex]::Matches($r.log, 'Changed the block')).Count
    $result.steps.load.blocksPlaced = $placed
    if ($r.info.done -and $placed -lt 4) { Fail "load" "only $placed of 4 Mekanism blocks could be placed (mod not loaded?)" }
    Find-Problems $r.log "load"
}

# ---- 3. Game tests ------------------------------------------------------------------------
if ($GameTests -and $result.failures.Count -eq 0) {
    $finished = { param($o) $o -match 'Game test complete|test\(s\) were run|All required tests passed|required test\(s\) failed|No tests? (found|to run)|commands\.test\.summary' }
    $r = Run-Server "gametests" @('--game-tests') @("forceload add 0 0", "time set day", "test run mekanism:*", $finished) $TestTimeout
    $r.log | Set-Content -Encoding UTF8 "$Out\gametests.log"
    $result.steps.gametests = $r.info
    if (-not $r.info.done) { Fail "gametests" "the server never reached Done (exit $($r.info.exit))" }
    if ($r.info.crashReports.Count -gt 0) { Fail "gametests" "crash report: $($r.info.crashReports -join ', ')" }
    # The mod's own result lines ([mekanism-e2e] <id> PASS|FAIL <why>) and the runner's.
    $tests = [ordered]@{}
    foreach ($mm in [regex]::Matches($r.log, '\[mekanism-e2e\] (\S+) (PASS|FAIL|XFAIL|SKIP) ?([^\r\n]*)')) {
        $tests[$mm.Groups[1].Value] = @{ id = $mm.Groups[1].Value; status = $mm.Groups[2].Value; message = $mm.Groups[3].Value }
    }
    foreach ($mm in [regex]::Matches($r.log, '(\S+:\S+) passed!')) {
        $id = $mm.Groups[1].Value
        if (-not $tests.Contains($id)) { $tests[$id] = @{ id = $id; status = "PASS"; message = "" } }
    }
    foreach ($mm in [regex]::Matches($r.log, '(\(optional\) )?(\S+:\S+) failed! ([^\r\n]*)')) {
        $id = $mm.Groups[2].Value
        if ($tests.Contains($id) -and $tests[$id].status -ne "PASS") { continue }
        $status = if ($mm.Groups[1].Success) { "XFAIL" } else { "FAIL" }
        $tests[$id] = @{ id = $id; status = $status; message = $mm.Groups[3].Value }
    }
    $result.tests = @($tests.Values)
    if (-not (& $finished $r.log)) { Fail "gametests" "the runner never printed its summary (timeout ${TestTimeout}s)" }
    if ($r.log -match '(\d+) required test\(s\) failed') { Fail "gametests" "$($Matches[1]) required test(s) failed" }
    foreach ($t in $result.tests) { if ($t.status -eq "FAIL") { Fail "gametests" "$($t.id): $($t.message)" } }
    Find-Problems $r.log "gametests"
}

$result.ok = ($result.failures.Count -eq 0)
Save-Result
"done" | Set-Content "$Out\DONE"
if ($result.ok) { exit 0 } else { exit 1 }

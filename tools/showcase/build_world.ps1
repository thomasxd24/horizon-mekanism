<#
  Builds the Mekanism: Horizon Edition showcase world on a Windows machine with the Horizon
  launcher installed and a Nightly prepared (VM Windows). See docs/SHOWCASE.md.

  1. Builds the given mekanism_horizon.hmod into its own instance (default "Mekanism Showcase").
  2. Starts a dedicated server on a fresh superflat world (flat.json) with the hall templates
     already in the world's generated\showcase\structures folder, sends commands.txt (game
     rules, roads, `place template` for each hall; `WAIT n` sleeps n seconds), lets the world
     run -RunMinutes so every exhibit is visibly working, saves and stops it.
  3. Zips the world into -Out\mekanism-showcase-world.zip and, with -InstallInstance, copies it
     into that instance's saves folder as "Mekanism Showcase".

  -Structures is the folder tools/showcase/showcase.py wrote (generated\, commands.txt,
  flat.json). Writes into -Out: build.log, server.log, result.json and DONE when finished.
#>
param(
    [Parameter(Mandatory = $true)][string]$Hmod,
    [Parameter(Mandatory = $true)][string]$Structures,
    [Parameter(Mandatory = $true)][string]$Out,
    [string]$HorizonCommit = "c666da0",
    [string]$Instance = "mekanism-showcase",
    [string]$InstallInstance = "",
    [string]$WorldTitle = "Mekanism Showcase",
    [int]$RunMinutes = 4,
    [switch]$SkipBuild,
    [int]$StartTimeout = 600
)
$ErrorActionPreference = "Stop"
$launcher = "$env:LOCALAPPDATA\Programs\Horizon Launcher\horizon-launcher.exe"
$versions = "$env:APPDATA\horizon-launcher\versions"
New-Item -ItemType Directory -Force $Out | Out-Null
Remove-Item -Force -ErrorAction SilentlyContinue "$Out\DONE", "$Out\result.json"
$result = [ordered]@{ ok = $false; steps = [ordered]@{}; failures = @(); placed = @() }

function Save-Result { $result | ConvertTo-Json -Depth 6 | Set-Content -Encoding UTF8 "$Out\result.json" }
function Fail([string]$step, [string]$why) { $script:result.failures += "${step}: $why" }
function Finish([int]$code) { $script:result.ok = ($script:result.failures.Count -eq 0); Save-Result; "done" | Set-Content "$Out\DONE"; exit $code }
function Launcher([string]$arguments, [string]$log) {
    $p = Start-Process $launcher -ArgumentList $arguments -RedirectStandardOutput "$log.out" -RedirectStandardError "$log.err" -WindowStyle Hidden -Wait -PassThru
    Get-Content "$log.out", "$log.err" -ErrorAction SilentlyContinue | Add-Content $log
    Remove-Item "$log.out", "$log.err" -ErrorAction SilentlyContinue
    return $p.ExitCode
}
function Read-Shared([string]$path) {
    if (-not (Test-Path $path)) { return "" }
    $fs = [IO.File]::Open($path, 'Open', 'Read', 'ReadWrite')
    try { return (New-Object IO.StreamReader($fs)).ReadToEnd() } finally { $fs.Close() }
}

# ---- 1. Build -----------------------------------------------------------------------------
$buildLog = "$Out\build.log"
Remove-Item $buildLog -ErrorAction SilentlyContinue
$instDir = "$env:APPDATA\horizon\instances\$Instance"
if (-not $SkipBuild) {
    $base = Get-ChildItem $versions -Directory -Filter "nightly-*-$HorizonCommit" | Sort-Object Name | Select-Object -Last 1
    if (-not $base) { Fail "build" "no installed Nightly for Horizon $HorizonCommit"; Finish 2 }
    if (-not (Test-Path $instDir)) { Launcher "instance create `"Mekanism Showcase`"" $buildLog | Out-Null }
    Launcher "instance version $Instance $($base.Name)" $buildLog | Out-Null
    New-Item -ItemType Directory -Force "$instDir\horizon-native-mods" | Out-Null
    Remove-Item "$instDir\horizon-native-mods\*" -Force -ErrorAction SilentlyContinue
    $modId = [IO.Path]::GetFileNameWithoutExtension($Hmod)
    Copy-Item $Hmod "$instDir\horizon-native-mods\$modId.hmod" -Force
    "mod.${modId}:true" | Set-Content "$instDir\horizon-mods.txt"
    $t = Get-Date
    $code = Launcher "native-build --trust-native-code --instance $Instance" $buildLog
    $result.steps.build = @{ exit = $code; seconds = [int]((Get-Date) - $t).TotalSeconds }
    if ($code -ne 0) { Fail "build" "native-build exited $code (see build.log)"; Finish 1 }
}
$list = "$Out\instances.txt"
Remove-Item $list -ErrorAction SilentlyContinue
Launcher "instance list" $list | Out-Null
$m = Select-String -Path $list -Pattern "\($Instance\).*(native-[0-9a-f]+-[0-9a-f]+)" | Select-Object -First 1
if (-not $m) { Fail "build" "instance $Instance has no native build"; Finish 1 }
$game = Join-Path $versions $m.Matches[0].Groups[1].Value
# A game started from inside the launcher's data folder refuses to run unless the launcher
# registered it (exit 78, see tools/e2e/vm_e2e.ps1): run a copy outside that folder.
$copy = "C:\hz-e2e\showcase-game"
Get-CimInstance Win32_Process -Filter "Name='horizon-client.exe'" | Where-Object { $_.ExecutablePath -like "$copy\*" } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
robocopy $game $copy /MIR /NFL /NDL /NJH /NJS /NP | Out-Null
if ($LASTEXITCODE -ge 8) { Fail "build" "robocopy of $game to $copy failed ($LASTEXITCODE)"; Finish 1 }
$game = $copy
# The Nightly keeps the game's resources under .local\horizon-client\<game version> (26.3, 26.4.1...).
$resources = Get-ChildItem $versions -Directory -Filter "nightly-*-$HorizonCommit" | Sort-Object Name | Select-Object -Last 1 | ForEach-Object {
    Get-ChildItem "$($_.FullName)\.local\horizon-client" -Directory | Where-Object { $_.Name -match '^\d+(\.\d+)+$' } | Sort-Object Name | Select-Object -Last 1 -ExpandProperty FullName
}
$result.game = $game

# ---- 2. The world -------------------------------------------------------------------------
$dir = "C:\hz-e2e\showcase-server"
$world = "showcase"
Get-CimInstance Win32_Process -Filter "Name='horizon-client.exe'" | Where-Object { $_.CommandLine -like "*--world $world *" } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
New-Item -ItemType Directory "$dir\$world" | Out-Null
Copy-Item -Recurse "$Structures\generated" "$dir\$world\generated"
"eula=true" | Set-Content "$dir\eula.txt"
$flat = (Get-Content -Raw "$Structures\flat.json").Trim()
@(
    "online-mode=false", "spawn-protection=0", "level-seed=mekanism-showcase", "level-type=minecraft\:flat",
    "generator-settings=$($flat.Replace('\', '\\').Replace(':', '\:'))",
    "gamemode=creative", "difficulty=peaceful", "spawn-monsters=false", "allow-flight=true",
    "max-tick-time=-1", "sync-chunk-writes=false", "pause-when-empty-seconds=-1", "view-distance=12", "simulation-distance=12"
) | Set-Content "$dir\server.properties"
$sargs = @('--dedicated', '--nogui', '--world', $world, '--resources', "`"$resources`"")
$psi = New-Object Diagnostics.ProcessStartInfo
$psi.FileName = "cmd.exe"
$psi.Arguments = "/c `"`"$game\horizon-client.exe`" $($sargs -join ' ') > out.txt 2> err.txt`""
$psi.WorkingDirectory = $dir
$psi.UseShellExecute = $false
$psi.RedirectStandardInput = $true
$psi.CreateNoWindow = $true
$p = [Diagnostics.Process]::Start($psi)
function Send([string]$c) { $p.StandardInput.WriteLine($c); $p.StandardInput.Flush() }
$t = Get-Date
$done = $false
while (-not $p.HasExited -and ((Get-Date) - $t).TotalSeconds -lt $StartTimeout) {
    if ((Read-Shared "$dir\out.txt") -match 'Done \(') { $done = $true; break }
    Start-Sleep 2
}
$result.steps.start = @{ done = $done; seconds = [int]((Get-Date) - $t).TotalSeconds }
if (-not $done) { Fail "server" "never reached Done" }
else {
    foreach ($c in (Get-Content "$Structures\commands.txt")) {
        if (-not $c.Trim()) { continue }
        if ($c -match '^WAIT (\d+)') { Start-Sleep ([int]$Matches[1]); continue }
        Send $c
        Start-Sleep -Milliseconds 400
    }
    Start-Sleep 5
    $log = Read-Shared "$dir\out.txt"
    $result.placed = @([regex]::Matches($log, '(?m)^.*(Placed|Failed|Invalid|Unknown|template)[^\r\n]*') | ForEach-Object { $_.Value.Trim() })
    $result.steps.run = @{ minutes = $RunMinutes }
    Start-Sleep ($RunMinutes * 60)
    Send "save-all flush"
    Start-Sleep 10
    Send "forceload remove all"
    Start-Sleep 2
}
if (-not $p.HasExited) {
    Send "stop"
    if (-not $p.WaitForExit(180000)) {
        Get-CimInstance Win32_Process -Filter "Name='horizon-client.exe'" | Where-Object { $_.CommandLine -like "*--world $world *" } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
        $p.Kill()
        Fail "server" "did not stop within 180 s"
    }
}
$p.WaitForExit()
Start-Sleep 2
$result.steps.server = @{ exit = $p.ExitCode; seconds = [int]((Get-Date) - $t).TotalSeconds }
$serverLog = (Read-Shared "$dir\out.txt") + "`n----- stderr -----`n" + (Read-Shared "$dir\err.txt")
$crashes = Get-ChildItem "$dir\crash-reports" -File -ErrorAction SilentlyContinue
foreach ($c in $crashes) { $serverLog += "`n----- $($c.Name) -----`n" + (Get-Content $c.FullName -Raw); Fail "server" "crash report $($c.Name)" }
$serverLog | Set-Content -Encoding UTF8 "$Out\server.log"
if (-not (Test-Path "$dir\$world\level.dat")) { Fail "world" "no level.dat"; Finish 1 }

# ---- 3. Zip and install -------------------------------------------------------------------
Remove-Item "$dir\$world\session.lock" -ErrorAction SilentlyContinue
$stage = "C:\hz-e2e\showcase-stage"
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory $stage | Out-Null
Copy-Item -Recurse "$dir\$world" "$stage\$WorldTitle"
$zip = "$Out\mekanism-showcase-world.zip"
Remove-Item $zip -ErrorAction SilentlyContinue
Compress-Archive -Path "$stage\$WorldTitle" -DestinationPath $zip
$result.zip = @{ path = $zip; bytes = (Get-Item $zip).Length }
if ($InstallInstance) {
    $saves = "$env:APPDATA\horizon\instances\$InstallInstance\saves"
    New-Item -ItemType Directory -Force $saves | Out-Null
    Remove-Item -Recurse -Force "$saves\$WorldTitle" -ErrorAction SilentlyContinue
    Copy-Item -Recurse "$stage\$WorldTitle" "$saves\$WorldTitle"
    $result.installed = "$saves\$WorldTitle"
}
Finish 0

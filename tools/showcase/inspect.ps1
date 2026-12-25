<#
  Opens the built showcase world in an offscreen client on VM Windows (horizon-ctl) and reports,
  per hall, which Mekanism blocks are active, then takes the screenshots listed in -Shots
  (docs/SHOWCASE.md). The world is copied from -World into a scratch game home first, so the
  release copy stays untouched.

  -Shots: a file of lines `name x y z yaw pitch` (camera pose; the player is teleported there
  too so its chunks are loaded and ticking).
#>
param(
    [Parameter(Mandatory = $true)][string]$World,
    [Parameter(Mandatory = $true)][string]$Out,
    [string]$Shots = "",
    [string]$Halls = "",
    [string]$Game = "",
    [string]$Resources = "",
    [int]$Settle = 200,
    [int]$ShotWait = 200,
    [switch]$KeepOpen
)
$ErrorActionPreference = "Continue"
$versions = "$env:APPDATA\horizon-launcher\versions"
if (-not $Game) { $Game = (Get-ChildItem $versions -Directory -Filter "native-*" | Sort-Object LastWriteTime | Select-Object -Last 1).FullName }
if (-not $Resources) {
    $Resources = Get-ChildItem $versions -Directory -Filter "nightly-*" | Sort-Object Name | Select-Object -Last 1 | ForEach-Object {
        Get-ChildItem "$($_.FullName)\.local\horizon-client" -Directory | Where-Object { $_.Name -match '^\d+(\.\d+)+$' } | Sort-Object Name | Select-Object -Last 1 -ExpandProperty FullName
    }
}
$ctl = "$Game\horizon-ctl.exe"
$home_ = "C:\hz-e2e\showcase-client"
$sock = "$home_\ctl.json"
New-Item -ItemType Directory -Force $Out | Out-Null
# A game inside the launcher's data folder refuses to start on its own (exit 78, see
# tools/e2e/vm_e2e.ps1): use a copy outside it. A client still open keeps its copy.
if ($Game -like "$env:APPDATA\horizon-launcher\*") {
    $copy = "C:\hz-e2e\showcase-client-game"
    $running = Get-Process horizon-client -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$copy\*" }
    if (-not $running) {
        robocopy $Game $copy /MIR /NFL /NDL /NJH /NJS /NP | Out-Null
        if ($LASTEXITCODE -ge 8) { throw "robocopy of $Game to $copy failed ($LASTEXITCODE)" }
    }
    $Game = $copy
    $ctl = "$Game\horizon-ctl.exe"
}
function C { & $ctl --socket $sock --timeout 900 @args 2>&1 | Out-String -Width 100000 }

if (-not (Test-Path $sock) -or -not ((C hello) -match '"ok"|protocol')) {
    Get-Process horizon-client -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$Game*" } | Stop-Process -Force
    Remove-Item -Recurse -Force "$home_\saves" -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force "$home_\saves" | Out-Null
    Copy-Item -Recurse $World "$home_\saves\Mekanism Showcase"
    Push-Location $home_
    $env:HORIZON_NO_AUDIO = "1"
    & $ctl --socket $sock --timeout 900 launch --world "Mekanism Showcase" --offscreen --wait --game "$Game\horizon-client.exe" --resources "$Resources" | Out-Null
    Pop-Location
    C options-set tutorialStep none | Out-Null
    C render-distance 12 | Out-Null
    C options-set bobView false | Out-Null
    # No hand, hotbar or chat lines in the pictures (F1 does nothing to an offscreen client).
    C command "gamemode spectator" | Out-Null
    C command "gamerule send_command_feedback false" | Out-Null
}

$report = [ordered]@{}
if ($Halls) {
    foreach ($line in Get-Content $Halls) {
        if (-not $line.Trim()) { continue }
        $name, $x0, $z0 = $line.Split(' ')
        $x0 = [int]$x0; $z0 = [int]$z0
        C tp ($x0 + 28) 64 ($z0 + 28) | Out-Null
        C wait $Settle | Out-Null
        $counts = @{}
        foreach ($y in @(52, 58, 64, 70, 76)) {
            $j = C blocks $x0 $y $z0 ($x0 + 55) ($y + 5) ($z0 + 55)
            try { $blocks = ($j | ConvertFrom-Json).blocks } catch { continue }
            foreach ($b in $blocks) {
                $s = $b[3]
                if ($s -notmatch '^mekanism') { continue }
                $id = $s -replace '\[.*$', ''
                $act = if ($s -match 'active=true') { 'on' } elseif ($s -match 'active=false') { 'off' } else { '-' }
                $k = "$id $act"
                $counts[$k] = 1 + [int]$counts[$k]
            }
        }
        $report[$name] = $counts
    }
    $report | ConvertTo-Json -Depth 4 | Set-Content -Encoding UTF8 "$Out\active.json"
}
if ($Shots) {
    foreach ($line in Get-Content $Shots) {
        if (-not $line.Trim() -or $line.StartsWith('#')) { continue }
        $n, $x, $y, $z, $yaw, $pitch = $line.Split(' ')
        C tp $x $y $z | Out-Null
        C command time set 6000 | Out-Null
        C camera pose $x $y $z $yaw $pitch | Out-Null
        C wait $ShotWait | Out-Null
        C screenshot "$($Out.Replace('\','/'))/$n.png" | Out-Null
    }
    C camera off | Out-Null
}
if (-not $KeepOpen) { C quit | Out-Null }
"done" | Set-Content "$Out\DONE"

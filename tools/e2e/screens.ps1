<#
  Opens a world in an offscreen client on VM Windows and runs a list of horizon-ctl commands in it,
  for a look at screens, models and entities that the game tests (no player) can't show.

  -Steps: a file of horizon-ctl command lines, run in order; a failing one is logged and skipped.
  `shot NAME` waits a second and writes OUT\NAME.png. `#` starts a comment.
  The replies are in OUT\steps.log. The world is copied first, so -World stays as it is.
#>
param(
    [Parameter(Mandatory = $true)][string]$World,
    [Parameter(Mandatory = $true)][string]$Steps,
    [Parameter(Mandatory = $true)][string]$Out,
    [string]$Game = "C:\hz-e2e\game",
    [string]$HorizonCommit = "4d72ee1",
    [switch]$KeepOpen
)
$ErrorActionPreference = "Continue"
$resources = Get-ChildItem "$env:APPDATA\horizon-launcher\versions" -Directory -Filter "nightly-*-$HorizonCommit" | Select-Object -Last 1 | ForEach-Object {
    Get-ChildItem "$($_.FullName)\.local\horizon-client" -Directory | Sort-Object Name | Select-Object -Last 1 -ExpandProperty FullName
}
$ctl = "$Game\horizon-ctl.exe"
$home_ = "C:\hz-e2e\screens-client"
$sock = "$home_\ctl.json"
Remove-Item -Recurse -Force $Out -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Out | Out-Null
$log = "$Out\steps.log"
function C { & $ctl --socket $sock --timeout 600 @args 2>&1 | Out-String -Width 4000 }

if (-not (Test-Path $sock) -or -not ((C hello) -match '"ok"|protocol')) {
    Get-Process horizon-client -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$Game*" } | Stop-Process -Force
    Remove-Item -Recurse -Force $home_ -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force "$home_\saves" | Out-Null
    $name = Split-Path $World -Leaf
    Copy-Item -Recurse $World "$home_\saves\$name"
    Push-Location $home_
    $env:HORIZON_NO_AUDIO = "1"
    & $ctl --socket $sock --timeout 900 launch --world $name --offscreen --game "$Game\horizon-client.exe" --resources "$resources" 2>&1 | Out-String | Add-Content $log
    Pop-Location
}
# A world saved with another version of the mod asks first; the copy can be opened as it is.
for ($i = 0; $i -lt 90; $i++) {
    $s = C screen
    if ($s -match 'missing-mods') { C click-button "Open Without a Backup" | Add-Content $log }
    elseif ($s -notmatch '"screen":"title"' -and $s -match '"screen"') { break }
    Start-Sleep 5
}
C wait-ready | Add-Content $log
if ($true) {
    C options-set tutorialStep none | Out-Null
    C command gamerule minecraft:show_advancement_messages false | Out-Null
    C render-distance 6 | Out-Null
}
foreach ($line in Get-Content $Steps) {
    $line = $line.Trim()
    if (-not $line -or $line.StartsWith('#')) { continue }
    if ($line.StartsWith('shot ')) {
        C wait 20 | Out-Null
        $reply = C screenshot "$($Out.Replace('\','/'))/$($line.Substring(5)).png"
    } else {
        $parts = $line.Split(' ')
        $reply = C @parts
    }
    "> $line`n$($reply.Trim())" | Add-Content $log
}
C logs | Set-Content "$Out\client.log"
if (-not $KeepOpen) { C quit | Out-Null }
"done" | Set-Content "$Out\DONE"

# Run in the disposable VM after vm_e2e.ps1 has staged the exact native game.
param([Parameter(Mandatory=$true)][string]$Package,
      [string]$NativeGame = 'C:\hz-e2e\game',
      [string]$Runtime = "$env:APPDATA\horizon-launcher\versions\nightly-2026-12-27-32847fd")
$ErrorActionPreference = 'Stop'
$resources = (Resolve-Path "$Runtime\.local\horizon-client\26.4.1").Path
$run = New-Item -ItemType Directory -Path (Join-Path $PSScriptRoot "run-$([guid]::NewGuid().ToString('N'))")
Write-Output "Fixture game dir: $run"
New-Item -ItemType Directory "$run\horizon-mods" | Out-Null
Copy-Item $Package "$run\horizon-mods\mekanism_chemical_probe.hmod"
@('mod.mekanism_horizon:true', 'mod.mekanism_chemical_probe:true') | Set-Content "$run\horizon-mods.txt" -Encoding ascii
'eula=true' | Set-Content "$run\eula.txt" -Encoding ascii
@('online-mode=false', 'level-type=minecraft:flat', 'server-ip=127.0.0.1', 'server-port=25568', 'pause-when-empty-seconds=-1', 'spawn-protection=0') | Set-Content "$run\server.properties" -Encoding ascii
$psi = New-Object Diagnostics.ProcessStartInfo
$psi.FileName = 'cmd.exe'
$psi.Arguments = "/c `"`"$NativeGame\horizon-client.exe`" --dedicated --nogui --world chemistry --resources `"$resources`" > out.txt 2> err.txt`""
$psi.WorkingDirectory = $run.FullName
$psi.UseShellExecute = $false
$psi.RedirectStandardInput = $true
$psi.CreateNoWindow = $true
$psi.EnvironmentVariables['HORIZON_HOME'] = $run.FullName
$p = [Diagnostics.Process]::Start($psi)
function Read-Shared([string]$path) {
    if (-not (Test-Path $path)) { return '' }
    $fs = [IO.File]::Open($path, 'Open', 'Read', 'ReadWrite')
    try { return (New-Object IO.StreamReader($fs)).ReadToEnd() } finally { $fs.Close() }
}
function Send([string]$command) { $p.StandardInput.WriteLine($command); $p.StandardInput.Flush() }
try {
    $deadline = (Get-Date).AddMinutes(5)
    while (-not $p.HasExited -and (Get-Date) -lt $deadline -and (Read-Shared "$run\out.txt") -notmatch 'Done \(') { Start-Sleep 2 }
    if ($p.HasExited -or (Read-Shared "$run\out.txt") -notmatch 'Done \(') { throw 'Server did not start' }
    Send 'forceload add 0 0'
    Start-Sleep 3
    Send 'setblock 1 120 0 mekanism:basic_chemical_tank[facing=north]'
    Send 'data merge block 1 120 0 {side_config:{chemical:[B;1b,7b,4b,0b,0b,0b]}}'
    Send 'setblock 2 120 0 minecraft:chest'
    Send 'item replace block 2 120 0 container.0 with mekanism:basic_chemical_tank 1'
    Send 'item replace block 2 120 0 container.1 with mekanism:jetpack 1'
    Send 'item replace block 2 120 0 container.2 with mekanism:basic_chemical_tank 2'
    Send 'item replace block 2 120 0 container.26 with mekanism:creative_chemical_tank[mekanism:saved_data={chemicals:[{id:"mekanism:hydrogen",amount:1000L}]}] 1'
    Send 'fill 5 119 0 7 121 2 mekanism:dynamic_tank hollow'
    Send 'setblock 5 120 1 mekanism:dynamic_valve'
    Start-Sleep 3
    Send 'setblock 0 120 0 minecraft:gold_block'
    $deadline = (Get-Date).AddSeconds(20)
    do {
        $result = Get-ChildItem "$run" -Filter chemical-probe.txt -Recurse -File | Select-Object -First 1
        if (-not $result) { Start-Sleep 1 }
    } until ($result -or $p.HasExited -or (Get-Date) -ge $deadline)
    if (-not $result) { throw 'Wasm fixture did not report' }
    $status = Get-Content $result.FullName -Raw
    if ($status -ne 'PASS') { throw $status }
    Write-Output 'PASS: side permissions, block and item rollback/commit, stacked and fill-only containers, creative tank on cursor, dynamic valve and metadata'
} finally {
    if (-not $p.HasExited) { Send 'stop'; if (-not $p.WaitForExit(60000)) { $p.Kill() } }
    Read-Shared "$run\out.txt" | Select-Object -Last 1
    Get-Content "$run\err.txt" -Tail 18 -ErrorAction SilentlyContinue
}

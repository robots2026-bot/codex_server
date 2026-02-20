param(
    [int]$Port = 3011,
    [string]$BindHost = "0.0.0.0",
    [switch]$Background,
    [switch]$KillExisting
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
$exePath = Join-Path $repoRoot "target\debug\codex_server.exe"

if (-not $env:ORCH_CODEX_BIN) {
    $codexCmd = Get-Command codex.cmd -ErrorAction SilentlyContinue
    if ($codexCmd) {
        $env:ORCH_CODEX_BIN = $codexCmd.Source
    } else {
        $codexExe = Get-Command codex -ErrorAction SilentlyContinue
        if ($codexExe) {
            $env:ORCH_CODEX_BIN = $codexExe.Source
        }
    }
}

if ($KillExisting) {
    Get-Process codex_server -ErrorAction SilentlyContinue | Stop-Process -Force
}

Push-Location $repoRoot
try {
    cargo build --quiet

    if ($Background) {
        $env:ORCH_PORT = "$Port"
        $env:ORCH_HOST = "$BindHost"
        $proc = Start-Process -FilePath $exePath -WorkingDirectory $repoRoot -WindowStyle Hidden -PassThru
        Start-Sleep -Seconds 1
        $health = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/health" -Method Get
        Write-Output "Started codex_server in background. PID=$($proc.Id) HOST=$BindHost PORT=$Port HEALTH=$health"
    } else {
        $env:ORCH_PORT = "$Port"
        $env:ORCH_HOST = "$BindHost"
        & $exePath
    }
}
finally {
    Pop-Location
}

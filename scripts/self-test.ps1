param(
    [int]$Port = 3025
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot

Push-Location $repoRoot
try {
    $startOutput = & "$PSScriptRoot\start.ps1" -Port $Port -Background -KillExisting
    Write-Output $startOutput

    $health = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/health" -Method Get
    $homeResp = Invoke-WebRequest -Uri "http://127.0.0.1:$Port/" -Method Get

    Write-Output "SELF_TEST_HEALTH=$health"
    Write-Output "SELF_TEST_HOME_STATUS=$($homeResp.StatusCode)"
    Write-Output "SELF_TEST_HOME_CONTAINS_TITLE=$($homeResp.Content -like '*Codex Orchestrator*')"
}
finally {
    Get-Process codex_server -ErrorAction SilentlyContinue | Stop-Process -Force
    Pop-Location
}

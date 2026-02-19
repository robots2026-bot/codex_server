param(
    [int]$SupervisorPort = 3911,
    [int]$TargetPort = 3011,
    [switch]$Background,
    [switch]$KillExisting
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
$exePath = Join-Path $repoRoot "target\debug\supervisor.exe"

if ($KillExisting) {
    Get-Process supervisor -ErrorAction SilentlyContinue | Stop-Process -Force
}

Push-Location $repoRoot
try {
    cargo build -p codex_server --quiet
    cargo build -p supervisor --quiet

    $env:SUP_BIND_PORT = "$SupervisorPort"
    $env:SUP_TARGET_PORT = "$TargetPort"

    if ($Background) {
        $outLog = Join-Path $repoRoot "data\supervisor-rs\supervisor.stdout.log"
        $errLog = Join-Path $repoRoot "data\supervisor-rs\supervisor.stderr.log"
        $outDir = Split-Path -Parent $outLog
        if (-not (Test-Path $outDir)) {
            New-Item -Path $outDir -ItemType Directory | Out-Null
        }
        $proc = Start-Process -FilePath $exePath `
            -WorkingDirectory $repoRoot `
            -WindowStyle Hidden `
            -RedirectStandardOutput $outLog `
            -RedirectStandardError $errLog `
            -PassThru
        Start-Sleep -Seconds 1
        $status = Invoke-WebRequest -UseBasicParsing -Uri "http://127.0.0.1:$SupervisorPort/api/status" -TimeoutSec 3
        Write-Output "Started supervisor in background. PID=$($proc.Id) SUP_PORT=$SupervisorPort TARGET_PORT=$TargetPort STATUS=$($status.StatusCode)"
    } else {
        & $exePath
    }
}
finally {
    Pop-Location
}

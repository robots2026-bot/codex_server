param(
    [string]$BindHost = "0.0.0.0",
    [int]$SupervisorPort = 3925,
    [string]$TargetHost = "127.0.0.1",
    [int]$TargetPort = 3025,
    [switch]$Background,
    [switch]$KillExisting
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
$exePath = Join-Path $repoRoot "target\debug\supervisor.exe"

function Invoke-CargoBuild {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Package
    )
    Push-Location $repoRoot
    try {
        & cargo build -p $Package
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build -p $Package failed with exit code $LASTEXITCODE"
        }
    } finally {
        Pop-Location
    }
}

if ($KillExisting) {
    Get-Process supervisor -ErrorAction SilentlyContinue | Stop-Process -Force
}

Push-Location $repoRoot
try {
    Write-Output "Building codex_server..."
    Invoke-CargoBuild -Package "codex_server"
    Write-Output "Building supervisor..."
    Invoke-CargoBuild -Package "supervisor"

    $env:SUP_BIND_HOST = "$BindHost"
    $env:SUP_BIND_PORT = "$SupervisorPort"
    $env:SUP_TARGET_HOST = "$TargetHost"
    $env:SUP_TARGET_PORT = "$TargetPort"
    Write-Output "Launching supervisor SUP=$BindHost`:$SupervisorPort TARGET=$TargetHost`:$TargetPort BACKGROUND=$($Background.IsPresent)"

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
        $statusCode = $null
        $deadline = (Get-Date).AddSeconds(20)
        while ((Get-Date) -lt $deadline) {
            if ($proc.HasExited) {
                break
            }
            try {
                $status = Invoke-WebRequest -UseBasicParsing -Uri "http://127.0.0.1:$SupervisorPort/api/status" -TimeoutSec 2
                $statusCode = $status.StatusCode
                break
            } catch {
                Start-Sleep -Milliseconds 500
            }
        }
        if (-not $statusCode) {
            if ($proc.HasExited) {
                Write-Warning "Supervisor process exited early. ExitCode=$($proc.ExitCode)"
                $statusCode = "EXITED:$($proc.ExitCode)"
            } else {
                Write-Warning "Supervisor started but health endpoint did not become ready within timeout."
                $statusCode = "UNREACHABLE"
            }
        }
        Write-Output "Started supervisor in background. PID=$($proc.Id) SUP_HOST=$BindHost SUP_PORT=$SupervisorPort TARGET_HOST=$TargetHost TARGET_PORT=$TargetPort STATUS=$statusCode"
    } else {
        & $exePath
    }
}
finally {
    Pop-Location
}

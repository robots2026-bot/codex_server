param(
    [ValidateSet("monitor", "start", "stop", "status")]
    [string]$Action = "monitor",
    [int]$Port = 3025,
    [int]$CheckIntervalSec = 5,
    [int]$RestartDelaySec = 2,
    [int]$UnhealthyThreshold = 3,
    [switch]$Build
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$exePath = Join-Path $repoRoot "target\debug\codex_server.exe"
$stateDir = Join-Path $repoRoot "data\supervisor"
$pidFile = Join-Path $stateDir "codex_server-$Port.pid"
$logFile = Join-Path $stateDir "codex_server-$Port.log"

function Write-Log {
    param([string]$Message)
    $line = "[{0}] {1}" -f (Get-Date -Format "yyyy-MM-dd HH:mm:ss"), $Message
    Write-Output $line
    Add-Content -Path $logFile -Value $line
}

function Ensure-StateDir {
    if (-not (Test-Path $stateDir)) {
        New-Item -Path $stateDir -ItemType Directory | Out-Null
    }
}

function Get-StoredPid {
    if (-not (Test-Path $pidFile)) { return $null }
    $raw = Get-Content -Path $pidFile -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $raw) { return $null }
    $procId = 0
    if ([int]::TryParse($raw, [ref]$procId)) {
        return $procId
    }
    return $null
}

function Get-ServerProcess {
    $procId = Get-StoredPid
    if (-not $procId) { return $null }
    return Get-Process -Id $procId -ErrorAction SilentlyContinue
}

function Remove-PidFile {
    if (Test-Path $pidFile) {
        Remove-Item -Path $pidFile -Force
    }
}

function Ensure-CodexBinaryEnv {
    if ($env:ORCH_CODEX_BIN) { return }
    $codexCmd = Get-Command codex.cmd -ErrorAction SilentlyContinue
    if ($codexCmd) {
        $env:ORCH_CODEX_BIN = $codexCmd.Source
        return
    }
    $codexExe = Get-Command codex -ErrorAction SilentlyContinue
    if ($codexExe) {
        $env:ORCH_CODEX_BIN = $codexExe.Source
    }
}

function Start-Server {
    Ensure-StateDir
    Ensure-CodexBinaryEnv

    $existing = Get-ServerProcess
    if ($existing) {
        return $existing
    }

    if ($Build) {
        Push-Location $repoRoot
        try {
            cargo build --quiet
        } finally {
            Pop-Location
        }
    }

    if (-not (Test-Path $exePath)) {
        throw "missing executable: $exePath (run with -Build once)"
    }

    $env:ORCH_PORT = "$Port"
    $proc = Start-Process -FilePath $exePath -WorkingDirectory $repoRoot -WindowStyle Hidden -PassThru
    Set-Content -Path $pidFile -Value "$($proc.Id)"
    Write-Log "started pid=$($proc.Id) port=$Port"
    return $proc
}

function Stop-Server {
    $proc = Get-ServerProcess
    if ($proc) {
        Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
        Write-Log "stopped pid=$($proc.Id)"
    } else {
        Write-Log "no running process found for port=$Port"
    }
    Remove-PidFile
}

function Test-Health {
    try {
        $resp = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/health" -Method Get -TimeoutSec 2
        return ($resp -eq "ok")
    } catch {
        return $false
    }
}

function Show-Status {
    $proc = Get-ServerProcess
    $health = Test-Health
    if ($proc) {
        Write-Output "STATUS=running PID=$($proc.Id) PORT=$Port HEALTH=$health"
    } else {
        Write-Output "STATUS=stopped PID=none PORT=$Port HEALTH=$health"
    }
}

switch ($Action) {
    "start" {
        $null = Start-Server
        Show-Status
    }
    "stop" {
        Stop-Server
        Show-Status
    }
    "status" {
        Show-Status
    }
    "monitor" {
        $null = Start-Server
        $badCount = 0
        Write-Log "monitor loop started (interval=${CheckIntervalSec}s threshold=$UnhealthyThreshold)"
        while ($true) {
            Start-Sleep -Seconds $CheckIntervalSec

            $proc = Get-ServerProcess
            if (-not $proc) {
                Write-Log "process missing; restarting in ${RestartDelaySec}s"
                Start-Sleep -Seconds $RestartDelaySec
                $null = Start-Server
                $badCount = 0
                continue
            }

            if (Test-Health) {
                $badCount = 0
                continue
            }

            $badCount++
            Write-Log "health check failed count=$badCount/$UnhealthyThreshold pid=$($proc.Id)"
            if ($badCount -ge $UnhealthyThreshold) {
                Write-Log "unhealthy threshold reached; restarting pid=$($proc.Id)"
                Stop-Server
                Start-Sleep -Seconds $RestartDelaySec
                $null = Start-Server
                $badCount = 0
            }
        }
    }
}

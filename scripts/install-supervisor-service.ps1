param(
    [ValidateSet("install", "update", "uninstall", "start", "stop", "restart", "status")]
    [string]$Action = "install",
    [string]$ServiceName = "CodexSupervisor",
    [string]$DisplayName = "Codex Supervisor",
    [string]$BindHost = "0.0.0.0",
    [int]$SupervisorPort = 3925,
    [string]$TargetHost = "127.0.0.1",
    [int]$TargetPort = 3025,
    [string]$TargetBin = "target/debug/codex_server.exe",
    [string]$TargetPackage = "codex_server",
    [string]$TargetLogFile = "data/supervisor-rs/target.log",
    [switch]$Build,
    [switch]$NoStart
)

$ErrorActionPreference = "Stop"

function Test-IsAdmin {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Ensure-Admin {
    if (-not (Test-IsAdmin)) {
        throw "This action requires Administrator privileges. Re-run PowerShell as Administrator."
    }
}

function Invoke-Sc {
    param([Parameter(Mandatory = $true)][string[]]$Args)
    & sc.exe @Args
    if ($LASTEXITCODE -ne 0) {
        throw "sc.exe failed: sc.exe $($Args -join ' ') (exit code $LASTEXITCODE)"
    }
}

function Service-Exists {
    param([Parameter(Mandatory = $true)][string]$Name)
    $null = & sc.exe query $Name 2>$null
    return ($LASTEXITCODE -eq 0)
}

function Wait-ServiceStopped {
    param([Parameter(Mandatory = $true)][string]$Name, [int]$TimeoutSec = 20)
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ((Get-Date) -lt $deadline) {
        $svc = Get-Service -Name $Name -ErrorAction SilentlyContinue
        if (-not $svc -or $svc.Status -eq "Stopped") {
            return
        }
        Start-Sleep -Milliseconds 400
    }
    throw "Service '$Name' did not stop within ${TimeoutSec}s."
}

$repoRoot = Split-Path -Parent $PSScriptRoot
$repoRootResolved = (Resolve-Path $repoRoot).Path
$exePath = Join-Path $repoRootResolved "target\debug\supervisor.exe"
$serviceRegPath = "HKLM:\SYSTEM\CurrentControlSet\Services\$ServiceName"

switch ($Action) {
    "status" {
        $svc = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
        if (-not $svc) {
            Write-Output "SERVICE=$ServiceName STATUS=not_installed"
            break
        }
        Write-Output "SERVICE=$ServiceName STATUS=$($svc.Status)"
        break
    }

    "install" {
        Ensure-Admin
        if ($Build) {
            Push-Location $repoRootResolved
            try {
                cargo build -p supervisor
            } finally {
                Pop-Location
            }
        }
        if (-not (Test-Path $exePath)) {
            throw "supervisor executable not found: $exePath (run with -Build once)"
        }

        $quotedExe = '"' + $exePath + '"'
        if (Service-Exists -Name $ServiceName) {
            Invoke-Sc -Args @("config", $ServiceName, "binPath= $quotedExe", "start= auto", "DisplayName= $DisplayName")
        } else {
            Invoke-Sc -Args @("create", $ServiceName, "binPath= $quotedExe", "start= auto", "DisplayName= $DisplayName")
        }

        & sc.exe description $ServiceName "Codex supervisor monitor service"
        if ($LASTEXITCODE -ne 0) {
            throw "failed to set service description for '$ServiceName'"
        }
        Invoke-Sc -Args @("failure", $ServiceName, "reset= 86400", "actions= restart/5000/restart/5000/restart/5000")

        $envData = @(
            "SUP_BIND_HOST=$BindHost",
            "SUP_BIND_PORT=$SupervisorPort",
            "SUP_TARGET_HOST=$TargetHost",
            "SUP_TARGET_PORT=$TargetPort",
            "SUP_TARGET_BIN=$TargetBin",
            "SUP_TARGET_PACKAGE=$TargetPackage",
            "SUP_TARGET_CWD=$repoRootResolved",
            "SUP_TARGET_LOG_FILE=$TargetLogFile"
        )
        New-Item -Path $serviceRegPath -Force | Out-Null
        Set-ItemProperty -Path $serviceRegPath -Name Environment -Type MultiString -Value $envData

        if (-not $NoStart) {
            & sc.exe stop $ServiceName 2>$null | Out-Null
            Wait-ServiceStopped -Name $ServiceName -TimeoutSec 20
            Invoke-Sc -Args @("start", $ServiceName)
        }

        Write-Output "SERVICE=$ServiceName ACTION=install_or_update RESULT=ok EXE=$exePath SUP=$BindHost`:$SupervisorPort TARGET=$TargetHost`:$TargetPort"
        break
    }

    "update" {
        Ensure-Admin
        & powershell -ExecutionPolicy Bypass -File $PSCommandPath -Action install -ServiceName $ServiceName -DisplayName $DisplayName -BindHost $BindHost -SupervisorPort $SupervisorPort -TargetHost $TargetHost -TargetPort $TargetPort -TargetBin $TargetBin -TargetPackage $TargetPackage -TargetLogFile $TargetLogFile -Build:$Build -NoStart:$NoStart
        if ($LASTEXITCODE -ne 0) {
            throw "update failed"
        }
        break
    }

    "start" {
        Ensure-Admin
        Invoke-Sc -Args @("start", $ServiceName)
        break
    }

    "stop" {
        Ensure-Admin
        Invoke-Sc -Args @("stop", $ServiceName)
        break
    }

    "restart" {
        Ensure-Admin
        & sc.exe stop $ServiceName 2>$null | Out-Null
        Wait-ServiceStopped -Name $ServiceName -TimeoutSec 20
        Invoke-Sc -Args @("start", $ServiceName)
        break
    }

    "uninstall" {
        Ensure-Admin
        if (Service-Exists -Name $ServiceName) {
            & sc.exe stop $ServiceName 2>$null | Out-Null
            Wait-ServiceStopped -Name $ServiceName -TimeoutSec 20
            Invoke-Sc -Args @("delete", $ServiceName)
            Write-Output "SERVICE=$ServiceName ACTION=uninstall RESULT=ok"
        } else {
            Write-Output "SERVICE=$ServiceName ACTION=uninstall RESULT=not_installed"
        }
        break
    }
}

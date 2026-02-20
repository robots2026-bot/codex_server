param(
    [switch]$Background,
    [switch]$KillExisting,
    [string]$BindHost = "0.0.0.0",
    [int]$SupervisorPort = 3925,
    [string]$TargetHost = "127.0.0.1",
    [int]$TargetPort = 3025
)

$ErrorActionPreference = "Stop"
$scriptPath = Join-Path $PSScriptRoot "scripts\start-supervisor.ps1"

if (-not (Test-Path $scriptPath)) {
    throw "Missing script: $scriptPath"
}

$argsList = @(
    "-BindHost", $BindHost,
    "-SupervisorPort", "$SupervisorPort",
    "-TargetHost", $TargetHost,
    "-TargetPort", "$TargetPort"
)

# Keep a sensible default for the outer wrapper.
if ($Background) {
    $argsList += "-Background"
}
if ($KillExisting -or -not $PSBoundParameters.ContainsKey("KillExisting")) {
    $argsList += "-KillExisting"
}

& powershell -ExecutionPolicy Bypass -File $scriptPath @argsList
exit $LASTEXITCODE

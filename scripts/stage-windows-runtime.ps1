# Verify the linked binary's Windows runtime imports and stage only its dependencies.
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Root,
    [string]$Profile = "release",
    [string]$TargetDir = ""
)

$ErrorActionPreference = "Stop"

$repoRoot = if ($PSScriptRoot) {
    (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
} else {
    (Get-Location).Path
}

if ([string]::IsNullOrWhiteSpace($TargetDir)) {
    $TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
}
if (-not [System.IO.Path]::IsPathRooted($TargetDir)) {
    $TargetDir = Join-Path $repoRoot $TargetDir
}

$manifestPath = Join-Path $repoRoot "crates\windows-runtime-stage\Cargo.toml"
$arguments = @(
    "run",
    "--quiet", "--locked",
    "--manifest-path", $manifestPath,
    "--bin", "stage-windows-runtime",
    "--",
    "--target-dir", $TargetDir,
    "--profile", $Profile,
    "--root", ([System.IO.Path]::GetFullPath($Root))
)

Push-Location $repoRoot
try {
    & cargo @arguments
    if ($LASTEXITCODE -ne 0) {
        throw "stage-windows-runtime failed with exit code $LASTEXITCODE"
    }
} finally {
    Pop-Location
}

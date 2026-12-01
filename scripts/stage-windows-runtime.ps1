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
. (Join-Path $PSScriptRoot 'project-cargo-env.ps1')
$cargoEnvironment = Set-ProjectCargoEnvironment -RepositoryRoot $repoRoot

try {
    $TargetDir = if ([string]::IsNullOrWhiteSpace($TargetDir)) { $env:CARGO_TARGET_DIR } else { $TargetDir }
    $TargetDir = Resolve-ProjectCargoTargetDir -Path $TargetDir -RepositoryRoot $repoRoot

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
        & cargo.exe @arguments
        if ($LASTEXITCODE -ne 0) {
            throw "stage-windows-runtime failed with exit code $LASTEXITCODE"
        }
    } finally {
        Pop-Location
    }
} finally {
    Restore-ProjectCargoEnvironment -PreviousEnvironment $cargoEnvironment
}

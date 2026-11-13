# Build the embedded native desktop and verify its Windows runtime dependencies.
[CmdletBinding()]
param([switch]$Check)

$ErrorActionPreference = 'Stop'
$repoRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$nativeRoot = Join-Path $repoRoot 'apps/desktop-gpui'
$originalTarget = $env:CARGO_TARGET_DIR
if ($originalTarget) {
    $env:CARGO_TARGET_DIR = [IO.Path]::GetFullPath($originalTarget)
}
$nativeTarget = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repoRoot 'target' }

Push-Location $repoRoot
try {
    $nativeMode = if ($Check) { 'check' } else { 'build' }
    & "$nativeRoot/scripts/build.cmd" $nativeMode
    if ($LASTEXITCODE -ne 0) { throw "Native desktop build failed: $LASTEXITCODE" }
    & "$PSScriptRoot/stage-windows-runtime.ps1" -Root (Join-Path $nativeTarget 'release/lyne-desktop-gpui.exe') -TargetDir $nativeTarget
} finally {
    Pop-Location
    $env:CARGO_TARGET_DIR = $originalTarget
}

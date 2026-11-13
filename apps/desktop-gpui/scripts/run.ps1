param([string]$DataDir = '', [string]$Binary = '')
$ErrorActionPreference = 'Stop'
$nativeRoot = Split-Path $PSScriptRoot -Parent
$repositoryRoot = [IO.Path]::GetFullPath((Join-Path $nativeRoot '../..'))
if (-not $Binary) {
    $nativeTarget = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repositoryRoot 'target' }
    $Binary = Join-Path $nativeTarget 'release/lyne-desktop-gpui.exe'
}
if (-not (Test-Path -LiteralPath $Binary)) { throw "Build the native application first: $Binary" }
$nativeEnvironment = @{}
if ($DataDir) { $nativeEnvironment.LYNE_DATA_DIR = [IO.Path]::GetFullPath($DataDir) }
$nativeProcess = Start-Process -FilePath $Binary -WorkingDirectory $nativeRoot -Environment $nativeEnvironment -PassThru
$nativeProcess.WaitForExit()
exit $nativeProcess.ExitCode

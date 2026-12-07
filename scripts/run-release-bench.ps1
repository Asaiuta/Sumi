# Build and run an application benchmark with verified Windows runtime imports.
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string]$Bench,

    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$BenchArgs = @(),

    [string]$Profile = "release",
    [string]$TargetDir = "",
    [switch]$SkipBuild
)

# Pass bench flags directly; a bare `--` can fail PowerShell parameter binding before this cleanup.
if ($BenchArgs.Count -gt 0 -and $BenchArgs[0] -eq '--') {
    $BenchArgs = @($BenchArgs | Select-Object -Skip 1)
}

$ErrorActionPreference = "Stop"

function Resolve-RepoRoot {
    if ($PSScriptRoot) {
        return (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
    }
    return (Get-Location).Path
}

$repoRoot = Resolve-RepoRoot
Set-Location $repoRoot
. (Join-Path $PSScriptRoot "project-cargo-env.ps1")
$cargoEnvironment = Set-ProjectCargoEnvironment -RepositoryRoot $repoRoot
$benchExitCode = 1

try {
    if (-not $TargetDir) {
        $targetBase = $env:CARGO_TARGET_DIR
        # Keep benchmark outputs separate from distributed application artifacts.
        $TargetDir = Join-Path $targetBase 'benchmarks'
    }
    $TargetDir = Resolve-ProjectCargoTargetDir -Path $TargetDir -RepositoryRoot $repoRoot

$stageScript = Join-Path $PSScriptRoot "stage-windows-runtime.ps1"

$profileDir = Join-Path $TargetDir $Profile
$depsDir = Join-Path $profileDir "deps"

if (-not $SkipBuild) {
    $cargoWrapper = Join-Path $PSScriptRoot "cargo.ps1"
    & $cargoWrapper build -p sumi-bench --locked --target-dir $TargetDir --profile $Profile --bench $Bench
    if ($LASTEXITCODE -ne 0) {
        throw "Benchmark build failed for '$Bench' (exit $LASTEXITCODE)"
    }

}

$pattern = Join-Path $depsDir ($Bench + "-*.exe")
$exe = Get-ChildItem -Path $pattern -ErrorAction SilentlyContinue |
    Sort-Object LastWriteTime -Descending |
    Select-Object -First 1

if (-not $exe) {
    throw "Bench executable not found: $pattern"
}

& $stageScript -Profile $Profile -TargetDir $TargetDir -Root $exe.FullName | Out-Null

Write-Host (">>> running " + $exe.FullName + " " + ($BenchArgs -join " ")) -ForegroundColor Cyan
& $exe.FullName @BenchArgs
$benchExitCode = $LASTEXITCODE
} finally {
    Restore-ProjectCargoEnvironment -PreviousEnvironment $cargoEnvironment
}

exit $benchExitCode

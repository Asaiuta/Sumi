# Prune stale Rust build caches under the repository while preserving active builds.
[CmdletBinding()]
param(
    [int]$KeepIncrementalPerCrate = 2,
    [int]$SweepDays = 14,
    [switch]$CleanTemp,
    [switch]$CleanStandaloneTargets,
    [switch]$FullReset,
    [switch]$Force
)

$ErrorActionPreference = 'Stop'
$repositoryRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
. (Join-Path $PSScriptRoot 'project-cargo-env.ps1')

$cacheRoot = Get-ProjectCargoCacheRoot -RepositoryRoot $repositoryRoot
$targetRoot = Join-Path $cacheRoot 'target'
$cargoTempRoot = Join-Path $cacheRoot '.tmp/cargo-temp'
$legacyCargoHome = Join-Path $cacheRoot '.tmp/cargo-home'

if (-not $Force) {
    $activeBuild = Get-Process cargo, rustc, rust-lld -ErrorAction SilentlyContinue
    if ($activeBuild) {
        $names = ($activeBuild | ForEach-Object { "$($_.Name)($($_.Id))" }) -join ', '
        throw "Active Rust build processes detected: $names. Wait for them to finish or pass -Force."
    }
}

function Get-DirectoryBytes {
    param([string]$Path)
    if (-not (Test-Path -LiteralPath $Path)) { return 0L }
    $measure = Get-ChildItem -LiteralPath $Path -Recurse -Force -File -ErrorAction SilentlyContinue |
        Measure-Object -Property Length -Sum
    if ($null -eq $measure.Sum) { return 0L }
    return [int64]$measure.Sum
}

function Remove-DirectorySafe {
    param([string]$Path, [string]$Label)
    if (-not (Test-Path -LiteralPath $Path)) { return 0L }
    $bytes = Get-DirectoryBytes -Path $Path
    Remove-Item -LiteralPath $Path -Recurse -Force
    Write-Host ("Removed {0}: {1:N2} GB" -f $Label, ($bytes / 1GB))
    return $bytes
}

$freedBytes = 0L

if ($FullReset) {
    $freedBytes += Remove-DirectorySafe -Path $targetRoot -Label 'target/'
    $freedBytes += Remove-DirectorySafe -Path $cargoTempRoot -Label '.tmp/cargo-temp'
    $freedBytes += Remove-DirectorySafe -Path $legacyCargoHome -Label 'legacy .tmp/cargo-home'
    Write-Host ("Total reclaimed: {0:N2} GB" -f ($freedBytes / 1GB))
    exit 0
}

if (Test-Path -LiteralPath $targetRoot) {
    foreach ($profileDir in (Get-ChildItem -LiteralPath $targetRoot -Directory -ErrorAction SilentlyContinue)) {
        $incRoot = Join-Path $profileDir.FullName 'incremental'
        if (-not (Test-Path -LiteralPath $incRoot)) { continue }

        $groups = Get-ChildItem -LiteralPath $incRoot -Directory -ErrorAction SilentlyContinue |
            Group-Object {
                if ($_.Name -match '^(.+)-[0-9a-z]+$') { $Matches[1] } else { $_.Name }
            }

        $removedIncCount = 0
        foreach ($group in $groups) {
            $stale = $group.Group |
                Sort-Object LastWriteTime -Descending |
                Select-Object -Skip $KeepIncrementalPerCrate
            foreach ($dir in $stale) {
                $freedBytes += Get-DirectoryBytes -Path $dir.FullName
                Remove-Item -LiteralPath $dir.FullName -Recurse -Force
                $removedIncCount++
            }
        }
        if ($removedIncCount -gt 0) {
            Write-Host "Pruned $removedIncCount stale incremental directories under $($profileDir.Name)/incremental"
        }
    }

    if ($CleanStandaloneTargets) {
        foreach ($ephemeral in @('native-probe', 'benchmarks')) {
            $ephemeralPath = Join-Path $targetRoot $ephemeral
            $freedBytes += Remove-DirectorySafe -Path $ephemeralPath -Label "target/$ephemeral"
        }
    }

    $cargoSweep = Get-Command cargo-sweep -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($null -ne $cargoSweep -and $SweepDays -gt 0) {
        $previous = Set-ProjectCargoEnvironment -RepositoryRoot $repositoryRoot
        try {
            Push-Location $repositoryRoot
            & cargo.exe sweep --time $SweepDays
        } finally {
            Pop-Location
            Restore-ProjectCargoEnvironment -PreviousEnvironment $previous
        }
    }
}

if ($CleanTemp) {
    $freedBytes += Remove-DirectorySafe -Path $cargoTempRoot -Label '.tmp/cargo-temp'
    New-Item -ItemType Directory -Path $cargoTempRoot -Force | Out-Null
    $freedBytes += Remove-DirectorySafe -Path $legacyCargoHome -Label 'legacy .tmp/cargo-home'
}

Write-Host ("Total reclaimed by prune script: {0:N2} GB" -f ($freedBytes / 1GB))

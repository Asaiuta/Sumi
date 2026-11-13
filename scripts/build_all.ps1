# Build optional HTTP server variants; the GPUI desktop uses build-desktop.ps1.
[CmdletBinding()]
param(
    [string]$TargetDir = '',
    [string]$OutputDir = ''
)

$ErrorActionPreference = 'Stop'
$repoRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$targetTriple = 'x86_64-pc-windows-msvc'
$originalFlags = $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
$originalTarget = $env:CARGO_TARGET_DIR

# Global flags take precedence over target flags and would silently defeat the CPU selection.
if ($env:RUSTFLAGS -or $env:CARGO_ENCODED_RUSTFLAGS) {
    throw 'Unset RUSTFLAGS/CARGO_ENCODED_RUSTFLAGS; use CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS for extra flags.'
}
if (-not $TargetDir) {
    $TargetDir = if ($originalTarget) { $originalTarget } else { Join-Path $repoRoot 'target/server-variants' }
}
$TargetDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($TargetDir)
if (-not $OutputDir) {
    $OutputDir = Join-Path (Split-Path $repoRoot -Parent) 'audio_engine'
}
$OutputDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDir)
$stageScript = Join-Path $PSScriptRoot 'stage-windows-runtime.ps1'

$variants = @(
    @{ Cpu = 'x86-64-v3'; Name = 'audio_server.exe' },
    @{ Cpu = 'x86-64-v4'; Name = 'audio_server_avx512.exe' }
)
Push-Location $repoRoot
try {
    foreach ($variant in $variants) {
        # Different CPUs never share Cargo outputs, including the host staging tool.
        $variantTarget = Join-Path $TargetDir $variant.Cpu
        $env:CARGO_TARGET_DIR = $variantTarget
        try {
            $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS =
                "$originalFlags -C target-feature=+crt-static -C target-cpu=$($variant.Cpu)".Trim()
            Write-Host ">>> Building optional server ($($variant.Cpu))..." -ForegroundColor Cyan
            & cargo build -p lyne-audio-server --locked --release --bin audio_server `
                --target $targetTriple --target-dir $variantTarget
            if ($LASTEXITCODE -ne 0) {
                throw "Server build failed for $($variant.Cpu) (exit $LASTEXITCODE)"
            }
        } finally {
            # The runtime staging tool executes on this host, not on the selected target CPU.
            $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $originalFlags
        }

        $platformTarget = Join-Path $variantTarget $targetTriple
        $profileDir = Join-Path $platformTarget 'release'
        $binary = Join-Path $profileDir 'audio_server.exe'
        if (-not (Test-Path -LiteralPath $binary -PathType Leaf)) {
            throw "Server binary not found: $binary"
        }
        & $stageScript -Root $binary -TargetDir $platformTarget -Profile release

        # Preserve Cargo's artifact; export verified dependencies before publishing its copy.
        New-Item -ItemType Directory -Path $OutputDir -Force | Out-Null
        $runtimeDir = Join-Path $profileDir 'sidecar-runtime'
        if (Test-Path -LiteralPath $runtimeDir -PathType Container) {
            Get-ChildItem -LiteralPath $runtimeDir -Filter '*.dll' -File |
                Copy-Item -Destination $OutputDir -Force
        }
        $destination = Join-Path $OutputDir $variant.Name
        Copy-Item -LiteralPath $binary -Destination $destination -Force
        Write-Host ">>> Exported $destination" -ForegroundColor Green
    }
} finally {
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $originalFlags
    $env:CARGO_TARGET_DIR = $originalTarget
    Pop-Location
}

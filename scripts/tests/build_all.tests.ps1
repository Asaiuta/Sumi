# Isolated wrapper tests: fake Cargo and runtime staging, no compiler or audio device.
$ErrorActionPreference = 'Stop'
$buildScript = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../build_all.ps1'))
$repoRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$fixture = Join-Path $repoRoot ('.tmp/build-all-tests-' + [guid]::NewGuid().ToString('N'))
$scripts = Join-Path $fixture 'repo/scripts'
New-Item -ItemType Directory -Path $scripts -Force | Out-Null
Copy-Item -LiteralPath $buildScript -Destination (Join-Path $scripts 'build_all.ps1')
@'
param([string]$Root, [string]$TargetDir, [string]$Profile)
$state = $global:BuildAllTest
if ($env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS -cne $state.ExpectedFlags) {
    throw 'Target CPU flags leaked into the host staging tool'
}
if (-not (Test-Path -LiteralPath $Root -PathType Leaf)) { throw 'Missing staging root' }
if ($Profile -ne 'release' -or $TargetDir -ne (Split-Path (Split-Path $Root -Parent) -Parent)) {
    throw 'Incorrect staging target/profile'
}
$state.Staged += $Root
if ($state.FailStage) { throw 'Fixture stage failure' }
$runtime = Join-Path (Split-Path $Root -Parent) 'sidecar-runtime'
New-Item -ItemType Directory -Path $runtime -Force | Out-Null
Set-Content -LiteralPath (Join-Path $runtime 'fixture.dll') -Value 'runtime'
'@ | Set-Content -LiteralPath (Join-Path $scripts 'stage-windows-runtime.ps1')
$copiedBuild = Join-Path $scripts 'build_all.ps1'

function Assert-True([bool]$Value, [string]$Message) {
    if (-not $Value) { throw $Message }
}
function cargo {
    $arguments = @($args)
    $state = $global:BuildAllTest
    $state.Calls += ,$arguments
    $state.Flags += $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
    $state.Locations += (Get-Location).Path
    $target = $arguments[[array]::IndexOf($arguments, '--target-dir') + 1]
    Assert-True ($target -eq $env:CARGO_TARGET_DIR) 'Cargo target override mismatch'
    Assert-True ($arguments -contains '--locked') 'Missing lockfile enforcement'
    if ($state.FailBuild) { $global:LASTEXITCODE = 7; return }
    if (-not $state.MissingBinary) {
        $release = Join-Path $target 'x86_64-pc-windows-msvc/release'
        New-Item -ItemType Directory -Path $release -Force | Out-Null
        Set-Content -LiteralPath (Join-Path $release 'audio_server.exe') -Value (Split-Path $target -Leaf)
    }
    $global:LASTEXITCODE = 0
}
function New-State($Flags) {
    $global:BuildAllTest = @{
        ExpectedFlags = $Flags; Calls = @(); Flags = @(); Locations = @(); Staged = @()
        FailBuild = $false; FailStage = $false; MissingBinary = $false
    }
}
function Expect-Failure([scriptblock]$Action, [string]$Text) {
    $failed = $false
    try { & $Action } catch {
        $failed = $true
        Assert-True ($_.Exception.Message.Contains($Text)) "Wrong failure: $($_.Exception.Message)"
    }
    Assert-True $failed "Expected failure: $Text"
}

$environment = @{}
foreach ($name in @('RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'CARGO_TARGET_DIR', 'CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS')) {
    $environment[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
    Remove-Item -LiteralPath "Env:$name" -ErrorAction SilentlyContinue
}
$foreign = Join-Path $fixture 'foreign working directory'
New-Item -ItemType Directory -Path $foreign -Force | Out-Null
Push-Location $foreign
try {
    New-State $null
    & $copiedBuild -TargetDir 'custom target' -OutputDir 'custom exports'
    $customTarget = Join-Path $foreign 'custom target'
    $exports = Join-Path $foreign 'custom exports'
    Assert-True ($global:BuildAllTest.Calls.Count -eq 2) 'Expected two builds'
    Assert-True ($global:BuildAllTest.Staged.Count -eq 2) 'Both binaries require staging'
    Assert-True ((Get-Content -Raw -LiteralPath (Join-Path $exports 'audio_server.exe')).Trim() -eq 'x86-64-v3') 'Wrong AVX2 export'
    Assert-True ((Get-Content -Raw -LiteralPath (Join-Path $exports 'audio_server_avx512.exe')).Trim() -eq 'x86-64-v4') 'Wrong AVX-512 export'
    Assert-True (Test-Path -LiteralPath (Join-Path $exports 'fixture.dll')) 'Runtime DLL not exported'
    foreach ($cpu in @('x86-64-v3', 'x86-64-v4')) {
        Assert-True (Test-Path -LiteralPath (Join-Path $customTarget "$cpu/x86_64-pc-windows-msvc/release/audio_server.exe")) 'Cargo artifact was moved'
    }
    Assert-True (@($global:BuildAllTest.Locations | Where-Object { $_ -ne (Join-Path $fixture 'repo') }).Count -eq 0) 'Build ran outside repository'
    Assert-True ((Get-Location).Path -eq $foreign) 'Working directory was not restored'
    Assert-True ($null -eq $env:CARGO_TARGET_DIR -and $null -eq $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS) 'Absent environment was not restored'
    Write-Output 'PASS: relative overrides, foreign cwd, isolated CPUs, runtime export, copied artifacts, absent environment'

    $env:CARGO_TARGET_DIR = Join-Path $fixture 'environment target'
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = '-C debuginfo=1'
    New-State '-C debuginfo=1'
    & $copiedBuild -OutputDir (Join-Path $fixture 'environment exports')
    Assert-True ($global:BuildAllTest.Flags[0] -match 'debuginfo=1.*crt-static.*x86-64-v3') 'Existing target flags were lost'
    Assert-True ($env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS -eq '-C debuginfo=1') 'Existing flags were not restored'
    Assert-True ($env:CARGO_TARGET_DIR -eq (Join-Path $fixture 'environment target')) 'Existing target was not restored'
    Write-Output 'PASS: existing environment preserved on success'

    foreach ($case in @('FailBuild', 'FailStage', 'MissingBinary')) {
        New-State '-C debuginfo=1'
        $global:BuildAllTest[$case] = $true
        $out = Join-Path $fixture $case
        $expected = switch ($case) {
            'FailBuild' { 'exit 7' }
            'FailStage' { 'Fixture stage failure' }
            'MissingBinary' { 'Server binary not found' }
        }
        Expect-Failure { & $copiedBuild -TargetDir (Join-Path $fixture "$case-target") -OutputDir $out } $expected
        Assert-True (-not (Test-Path -LiteralPath $out)) 'Failed build/staging published exports'
        Assert-True ($global:BuildAllTest.Calls.Count -eq 1) 'Failure did not stop the second build'
        Assert-True ($env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS -eq '-C debuginfo=1') 'Failure leaked target flags'
        Assert-True ($env:CARGO_TARGET_DIR -eq (Join-Path $fixture 'environment target')) 'Failure leaked target directory'
        Assert-True ((Get-Location).Path -eq $foreign) 'Failure leaked current directory'
        Write-Output "PASS: $case stops export and restores environment"
    }
    foreach ($name in @('RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS')) {
        New-State '-C debuginfo=1'
        [Environment]::SetEnvironmentVariable($name, '-C target-cpu=native', 'Process')
        Expect-Failure { & $copiedBuild } 'Unset RUSTFLAGS/CARGO_ENCODED_RUSTFLAGS'
        Remove-Item -LiteralPath "Env:$name" -ErrorAction SilentlyContinue
        Assert-True ($global:BuildAllTest.Calls.Count -eq 0) 'Global flags were silently ignored'
    }
    Write-Output 'PASS: conflicting global flags rejected before building'
    Write-Output "Fixture retained at $fixture"
} finally {
    Pop-Location
    foreach ($name in $environment.Keys) {
        if ($null -eq $environment[$name]) {
            Remove-Item -LiteralPath "Env:$name" -ErrorAction SilentlyContinue
        } else {
            [Environment]::SetEnvironmentVariable($name, $environment[$name], 'Process')
        }
    }
    Remove-Variable BuildAllTest -Scope Global -ErrorAction SilentlyContinue
}

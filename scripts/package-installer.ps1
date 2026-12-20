# 构建 release 二进制并打成一个按用户安装的 Inno Setup 安装包。
# 产物：output/installer/Sumi-<version>-x64-setup.exe 与同目录 SHA256SUMS.txt
[CmdletBinding()]
param(
    [string]$Version = '',
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
$repoRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$manifestPath = Join-Path $repoRoot 'apps/desktop-gpui/Cargo.toml'
$issPath = Join-Path $repoRoot 'installer/sumi.iss'

. (Join-Path $PSScriptRoot 'project-cargo-env.ps1')
$cargoEnvironment = Set-ProjectCargoEnvironment -RepositoryRoot $repoRoot

function Find-Iscc {
    $candidates = @(
        $env:ISCC_PATH,
        (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
        (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe'),
        (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe')
    )
    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate)) { return $candidate }
    }
    $command = Get-Command iscc.exe -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
    throw 'ISCC.exe not found. Install Inno Setup 6 or set ISCC_PATH to its ISCC.exe.'
}

function Read-CargoVersion([string]$Path) {
    $match = Select-String -LiteralPath $Path -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
    if (-not $match) { throw "no package version found in $Path" }
    return $match.Matches[0].Groups[1].Value
}

function ConvertTo-QuadVersion([string]$Semantic) {
    # Windows VERSIONINFO 只接受四段纯数字，语义化后缀（-preview.2、+build）在这里剥离。
    if ($Semantic -cnotmatch '^(?<core>(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*))(?:[-+].+)?$') {
        throw "cannot convert version '$Semantic' to a four-part version"
    }
    return "$($Matches.core).0"
}

function Ensure-Utf8Bom([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF) { return }
    $text = [IO.File]::ReadAllText($Path, [Text.UTF8Encoding]::new($false))
    [IO.File]::WriteAllText($Path, $text, [Text.UTF8Encoding]::new($true))
}

Push-Location $repoRoot
$previousReleaseVersion = $env:SUMI_BUILD_RELEASE_VERSION
try {
    if (-not $Version) { $Version = Read-CargoVersion $manifestPath }
    $quadVersion = ConvertTo-QuadVersion $Version

    if (-not $SkipBuild) {
        $env:SUMI_BUILD_RELEASE_VERSION = $Version
        & (Join-Path $repoRoot 'scripts/build-desktop.ps1')
    }

    $targetDir = $env:CARGO_TARGET_DIR
    $sourceDir = Join-Path $targetDir 'release'
    $exePath = Join-Path $sourceDir 'sumi-desktop-gpui.exe'
    if (-not (Test-Path -LiteralPath $exePath)) { throw "missing build output: $exePath" }
    $resourceVersion = [Diagnostics.FileVersionInfo]::GetVersionInfo($exePath).ProductVersion
    if ($resourceVersion -cne $Version) {
        throw "version mismatch: packaging $Version but $exePath reports $resourceVersion"
    }

    Ensure-Utf8Bom $issPath
    $iscc = Find-Iscc
    # ISCC 的 /D 值必须裸传：外层加引号会被 PowerShell 转义成 \"，ISPP 收到 "\D:\..." 后报 Unknown filename prefix。
    if ($sourceDir -match '\s') {
        throw "build output path contains whitespace and cannot be passed to ISCC: $sourceDir"
    }
    $languagePath = Join-Path $repoRoot 'installer/languages/ChineseSimplified.isl'
    if (-not (Test-Path -LiteralPath $languagePath)) {
        throw "missing installer language file: $languagePath (download it from https://jrsoftware.org/files/istrans/)"
    }
    $defineArguments = @(
        ('/DSourceDir={0}' -f $sourceDir),
        ('/DAppVersion={0}' -f $Version),
        ('/DAppVersionQuad={0}' -f $quadVersion)
    )

    & $iscc @defineArguments $issPath
    if ($LASTEXITCODE -ne 0) { throw "ISCC failed with exit code $LASTEXITCODE" }

    $setupPath = Join-Path $repoRoot ("output/installer/Sumi-{0}-x64-setup.exe" -f $Version)
    if (-not (Test-Path -LiteralPath $setupPath)) { throw "installer was not produced: $setupPath" }

    $hash = (Get-FileHash -LiteralPath $setupPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $file = Get-Item -LiteralPath $setupPath
    $sumPath = Join-Path $file.DirectoryName 'SHA256SUMS.txt'
    # Use LF even on Windows: some sha256sum readers treat CR as part of the filename.
    Set-Content -LiteralPath $sumPath -Value ("{0}  {1}`n" -f $hash, $file.Name) -NoNewline -Encoding utf8NoBOM

    Write-Output ("installer: {0}" -f $file.FullName)
    Write-Output ("bytes: {0}" -f $file.Length)
    Write-Output ("sha256: {0}" -f $hash)
    Write-Output ("sums: {0}" -f $sumPath)
}
finally {
    $env:SUMI_BUILD_RELEASE_VERSION = $previousReleaseVersion
    Pop-Location
    Restore-ProjectCargoEnvironment -PreviousEnvironment $cargoEnvironment
}

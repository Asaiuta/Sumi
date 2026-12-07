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
$rcPath = Join-Path $repoRoot 'apps/desktop-gpui/resources/windows/sumi.rc'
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

function Read-ResourceVersion([string]$Path) {
    $match = Select-String -LiteralPath $Path -Pattern 'FILEVERSION\s+(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)' | Select-Object -First 1
    if (-not $match) { throw "no FILEVERSION found in $Path" }
    $groups = $match.Matches[0].Groups
    return '{0}.{1}.{2}.{3}' -f $groups[1].Value, $groups[2].Value, $groups[3].Value, $groups[4].Value
}

function ConvertTo-QuadVersion([string]$Semantic) {
    # Windows VERSIONINFO 只接受四段纯数字，语义化后缀（-preview.2、+build）在这里剥离。
    $core = $Semantic.Split('-')[0].Split('+')[0]
    $parts = $core.Split('.')
    switch ($parts.Count) {
        3 { return "$core.0" }
        4 { return $core }
        default { throw "cannot convert version '$Semantic' to a four-part version" }
    }
}

function Ensure-Utf8Bom([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF) { return }
    $text = [IO.File]::ReadAllText($Path, [Text.UTF8Encoding]::new($false))
    [IO.File]::WriteAllText($Path, $text, [Text.UTF8Encoding]::new($true))
}

Push-Location $repoRoot
try {
    if (-not $Version) { $Version = Read-CargoVersion $manifestPath }
    $quadVersion = ConvertTo-QuadVersion $Version

    # exe 的 VERSIONINFO 是手写常量，这里挡住它与 Cargo.toml 漂移。
    $resourceVersion = Read-ResourceVersion $rcPath
    if ($resourceVersion -ne $quadVersion) {
        throw "version mismatch: Cargo.toml is $Version ($quadVersion) but $rcPath declares FILEVERSION $resourceVersion"
    }

    if (-not $SkipBuild) {
        & (Join-Path $repoRoot 'scripts/build-desktop.ps1')
    }

    $targetDir = $env:CARGO_TARGET_DIR
    $sourceDir = Join-Path $targetDir 'release'
    foreach ($name in @('sumi-desktop-gpui.exe', 'avrt.dll', 'mfplat.dll', 'mfreadwrite.dll')) {
        $path = Join-Path $sourceDir $name
        if (-not (Test-Path -LiteralPath $path)) { throw "missing build output: $path" }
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
    Set-Content -LiteralPath $sumPath -Value ("{0}  {1}" -f $hash, $file.Name) -Encoding utf8NoBOM

    Write-Output ("installer: {0}" -f $file.FullName)
    Write-Output ("bytes: {0}" -f $file.Length)
    Write-Output ("sha256: {0}" -f $hash)
    Write-Output ("sums: {0}" -f $sumPath)
}
finally {
    Pop-Location
    Restore-ProjectCargoEnvironment -PreviousEnvironment $cargoEnvironment
}

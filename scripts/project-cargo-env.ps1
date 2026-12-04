function Get-ProjectCargoCacheRoot {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)]
        [string]$RepositoryRoot
    )

    $root = [IO.Path]::GetFullPath($RepositoryRoot)
    if (-not (Test-Path -LiteralPath (Join-Path $root '.git'))) {
        return $root
    }

    $commonDirectory = & git -C $root rev-parse --path-format=absolute --git-common-dir 2>$null
    if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($commonDirectory)) {
        return $root
    }

    $commonDirectory = [IO.Path]::GetFullPath($commonDirectory.Trim())
    $cacheRoot = [IO.Path]::GetFullPath((Split-Path $commonDirectory -Parent))
    if ([IO.Path]::GetPathRoot($cacheRoot) -ine [IO.Path]::GetPathRoot($root)) {
        throw "Git common directory is on a different drive from the project: $commonDirectory"
    }

    return $cacheRoot
}

function Assert-ProjectBuildPath {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)]
        [string]$Path,

        [Parameter(Mandatory = $true)]
        [string]$RepositoryRoot
    )

    $root = (Get-ProjectCargoCacheRoot -RepositoryRoot $RepositoryRoot).TrimEnd('\', '/')
    $resolvedPath = if ([IO.Path]::IsPathRooted($Path)) {
        [IO.Path]::GetFullPath($Path)
    } else {
        [IO.Path]::GetFullPath((Join-Path $root $Path))
    }
    $rootPrefix = $root + [IO.Path]::DirectorySeparatorChar

    if ($resolvedPath -ine $root -and -not $resolvedPath.StartsWith($rootPrefix, [StringComparison]::OrdinalIgnoreCase)) {
        throw "Build path must stay inside the repository: $resolvedPath"
    }

    return $resolvedPath
}

function Resolve-ProjectCargoTargetDir {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)]
        [string]$Path,

        [Parameter(Mandatory = $true)]
        [string]$RepositoryRoot
    )

    $repositoryRoot = [IO.Path]::GetFullPath($RepositoryRoot).TrimEnd('\', '/')
    $cacheRoot = Get-ProjectCargoCacheRoot -RepositoryRoot $repositoryRoot
    $resolvedPath = if ([IO.Path]::IsPathRooted($Path)) {
        [IO.Path]::GetFullPath($Path)
    } else {
        [IO.Path]::GetFullPath((Join-Path $repositoryRoot $Path))
    }
    $repositoryPrefix = $repositoryRoot + [IO.Path]::DirectorySeparatorChar

    if ($resolvedPath.StartsWith($repositoryPrefix, [StringComparison]::OrdinalIgnoreCase)) {
        $relativePath = $resolvedPath.Substring($repositoryPrefix.Length)
        $resolvedPath = [IO.Path]::GetFullPath((Join-Path $cacheRoot $relativePath))
    } elseif ($resolvedPath -ieq $repositoryRoot) {
        $resolvedPath = $cacheRoot
    }

    return Assert-ProjectBuildPath -Path $resolvedPath -RepositoryRoot $cacheRoot
}

function Resolve-ProjectCargoHome {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)]
        [string]$CacheRoot
    )

    if (-not [string]::IsNullOrWhiteSpace($env:CARGO_HOME)) {
        return [IO.Path]::GetFullPath($env:CARGO_HOME)
    }

    $globalCargoHome = 'D:\Rust\.cargo'
    if (Test-Path -LiteralPath $globalCargoHome) {
        return $globalCargoHome
    }

    $defaultCargoHome = Join-Path $HOME '.cargo'
    if ([IO.Path]::GetPathRoot($defaultCargoHome) -ieq [IO.Path]::GetPathRoot($CacheRoot)) {
        return [IO.Path]::GetFullPath($defaultCargoHome)
    }

    return [IO.Path]::GetFullPath((Join-Path $CacheRoot '.tmp/cargo-home'))
}

function Resolve-ProjectSccacheDir {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)]
        [string]$CargoHome,

        [Parameter(Mandatory = $true)]
        [string]$CacheRoot
    )

    if (-not [string]::IsNullOrWhiteSpace($env:SCCACHE_DIR)) {
        return [IO.Path]::GetFullPath($env:SCCACHE_DIR)
    }

    $cargoRoot = Split-Path $CargoHome -Parent
    if (-not [string]::IsNullOrWhiteSpace($cargoRoot) -and
        [IO.Path]::GetPathRoot($cargoRoot) -ieq [IO.Path]::GetPathRoot($CacheRoot)) {
        return [IO.Path]::GetFullPath((Join-Path $cargoRoot '.sccache'))
    }

    return [IO.Path]::GetFullPath((Join-Path $CacheRoot '.tmp/sccache'))
}

function Set-ProjectCargoEnvironment {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)]
        [string]$RepositoryRoot
    )

    $names = @('CARGO_HOME', 'CARGO_TARGET_DIR', 'TEMP', 'TMP', 'RUSTC_WRAPPER', 'SCCACHE_DIR', 'SCCACHE_CACHE_SIZE')
    $previous = @{}
    foreach ($name in $names) {
        $previous[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
    }

    $root = [IO.Path]::GetFullPath($RepositoryRoot)
    $cacheRoot = Get-ProjectCargoCacheRoot -RepositoryRoot $root
    $cargoHome = Resolve-ProjectCargoHome -CacheRoot $cacheRoot
    $cargoTemp = Join-Path $cacheRoot '.tmp/cargo-temp'
    $targetDir = if ([string]::IsNullOrWhiteSpace($env:CARGO_TARGET_DIR)) {
        Join-Path $cacheRoot 'target'
    } else {
        Resolve-ProjectCargoTargetDir -Path $env:CARGO_TARGET_DIR -RepositoryRoot $root
    }

    New-Item -ItemType Directory -Path $cargoHome, $cargoTemp -Force | Out-Null
    $env:CARGO_HOME = $cargoHome
    $env:CARGO_TARGET_DIR = $targetDir
    $env:TEMP = $cargoTemp
    $env:TMP = $cargoTemp

    if ([string]::IsNullOrWhiteSpace($env:RUSTC_WRAPPER)) {
        $sccache = Get-Command sccache -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($null -ne $sccache) {
            $sccacheDir = Resolve-ProjectSccacheDir -CargoHome $cargoHome -CacheRoot $cacheRoot
            New-Item -ItemType Directory -Path $sccacheDir -Force | Out-Null
            $env:RUSTC_WRAPPER = $sccache.Source
            $env:SCCACHE_DIR = $sccacheDir
            if ([string]::IsNullOrWhiteSpace($env:SCCACHE_CACHE_SIZE)) {
                $env:SCCACHE_CACHE_SIZE = '16G'
            }
        }
    }

    return $previous
}

function Restore-ProjectCargoEnvironment {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)]
        [hashtable]$PreviousEnvironment
    )

    foreach ($name in $PreviousEnvironment.Keys) {
        $value = $PreviousEnvironment[$name]
        if ([string]::IsNullOrEmpty($value)) {
            Remove-Item -LiteralPath "Env:$name" -ErrorAction SilentlyContinue
        } else {
            [Environment]::SetEnvironmentVariable($name, $value, 'Process')
        }
    }
}

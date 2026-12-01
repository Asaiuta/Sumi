$ErrorActionPreference = 'Stop'
$repositoryRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
. (Join-Path $PSScriptRoot 'project-cargo-env.ps1')

$cargoArguments = @($args)
$previousEnvironment = Set-ProjectCargoEnvironment -RepositoryRoot $repositoryRoot
$exitCode = 1

try {
    for ($index = 0; $index -lt $cargoArguments.Count; $index++) {
        if ($cargoArguments[$index] -eq '--target-dir' -and ($index + 1) -lt $cargoArguments.Count) {
            $cargoArguments[$index + 1] = Resolve-ProjectCargoTargetDir `
                -Path $cargoArguments[$index + 1] `
                -RepositoryRoot $repositoryRoot
        } elseif ($cargoArguments[$index].StartsWith('--target-dir=')) {
            $path = $cargoArguments[$index].Substring('--target-dir='.Length)
            $cargoArguments[$index] = '--target-dir=' + (Resolve-ProjectCargoTargetDir `
                -Path $path `
                -RepositoryRoot $repositoryRoot)
        }
    }

    & cargo.exe @cargoArguments
    $exitCode = $LASTEXITCODE
} catch {
    Write-Error -Message $_.Exception.Message -ErrorAction Continue
} finally {
    Restore-ProjectCargoEnvironment -PreviousEnvironment $previousEnvironment
}

exit $exitCode

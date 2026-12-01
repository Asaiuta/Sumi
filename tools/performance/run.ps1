param(
    [Parameter(Position = 0)]
    [ValidateSet('validate', 'test', 'lint', 'help')]
    [string]$Action = 'validate'
)

$ErrorActionPreference = 'Stop'
$toolRoot = $PSScriptRoot

function Invoke-ToolCommand {
    param(
        [Parameter(Mandatory)]
        [string]$Command,
        [Parameter(Mandatory)]
        [string[]]$Arguments
    )

    & $Command @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "Command '$Command $($Arguments -join ' ')' exited with code $LASTEXITCODE."
    }
}

function Invoke-UnitTests {
    Write-Host 'Running portable Python performance-tool tests'
    Invoke-ToolCommand -Command 'python' -Arguments @(
        '-m', 'unittest', 'discover', '-s', 'native', '-p', 'test_*.py', '-v'
    )

    Write-Host 'Running Node.js performance-tool tests'
    Invoke-ToolCommand -Command 'npm' -Arguments @('test')
}

function Invoke-StaticChecks {
    Write-Host 'Checking Python performance-tool style'
    Invoke-ToolCommand -Command 'python' -Arguments @('-m', 'ruff', 'check', 'native')

    Write-Host 'Checking JavaScript syntax'
    $scripts = Get-ChildItem -LiteralPath (Join-Path $toolRoot 'scripts') -Filter '*.cjs' -File -Recurse
    foreach ($script in $scripts) {
        Invoke-ToolCommand -Command 'node' -Arguments @('--check', $script.FullName)
    }
}

Push-Location $toolRoot
try {
    switch ($Action) {
        'validate' {
            Invoke-UnitTests
            Invoke-StaticChecks
        }
        'test' {
            Invoke-UnitTests
        }
        'lint' {
            Invoke-StaticChecks
        }
        'help' {
            @'
Usage: pwsh -NoProfile -File tools/performance/run.ps1 [validate|test|lint|help]

validate  Run Python and Node tests, Python lint, and Node syntax checks.
test      Run the portable Python and Node unit tests.
lint      Run static checks without collecting performance data.
'@ | Write-Host
        }
    }
}
catch {
    Write-Error $_
    exit 1
}
finally {
    Pop-Location
}

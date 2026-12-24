# Runs the native desktop's own lifecycle test with a temporary profile.
[CmdletBinding()]
param(
    [switch] $Measure,
    [ValidateRange(2,40)][int] $Cycles = 3,
    [switch] $DebugBuild,
    [switch] $Taskbar
)

$ErrorActionPreference = 'Stop'
$oldCycles = $env:MC_QA_SHELL_CYCLES
$oldMeasure = $env:MC_QA_SHELL_MEASURE
$oldTaskbar = $env:MC_QA_SHELL_TASKBAR
Push-Location -LiteralPath "$PSScriptRoot\.."
try {
    $env:MC_QA_SHELL_CYCLES = "$Cycles"
    $env:MC_QA_SHELL_TASKBAR = if ($Taskbar) { '1' } else { '0' }
    $env:MC_QA_SHELL_MEASURE = if ($Measure) { '1' } else { '0' }
    $flags = @('test', '--locked', '--lib')
    if (!$DebugBuild) { $flags += '--release' }
    $case = 'desktop::native::benchmark::tray_lifecycle'
    & cargo @flags $case -- --ignored --exact --nocapture --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw 'Native window lifecycle test failed' }
} finally {
    $env:MC_QA_SHELL_CYCLES = $oldCycles
    $env:MC_QA_SHELL_MEASURE = $oldMeasure
    $env:MC_QA_SHELL_TASKBAR = $oldTaskbar
    Pop-Location
}

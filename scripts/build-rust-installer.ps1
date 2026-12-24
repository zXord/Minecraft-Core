# Use the checksum-pinned NSIS bundle from package-lock.json. No Electron
# application, archive worker, browser or Node runtime ships in the installer.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$OutputDirectory)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$target = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
$previous = $env:NSISDIR
Push-Location -LiteralPath "$PSScriptRoot\.."
try {
    if ($env:OS -ne 'Windows_NT') { throw 'Windows x64 is required' }
    if ($env:ELECTRON_BUILDER_NSIS_DIR) { throw 'Unset the NSIS override to build a release' }
    $lines = & node -e "require('app-builder-lib/out/toolsets/windows').getMakeNsisPath('1.2.1').then(tool => console.log(tool.path))"
    if ($LASTEXITCODE -or !$lines) { throw 'Could not locate the NSIS bundle' }
    $entry = @($lines)[-1]
    if (![IO.Path]::IsPathFullyQualified($entry) -or [IO.Path]::GetFileName($entry) -ine 'makensis.cmd') {
        throw 'Unexpected NSIS toolset layout'
    }
    $env:NSISDIR = Join-Path (Split-Path -Parent $entry) 'windows'
    $compiler = Join-Path $env:NSISDIR 'makensis.exe'
    if ((Get-FileHash -LiteralPath $compiler -Algorithm SHA256).Hash -ne 'B043E554AFEFBFC56315669D0B4779793AEAE67F0F2A7A790E2EA91F05298EFF') {
        throw 'Unexpected NSIS compiler. Verify the pinned NSIS 3.12 bundle.'
    }
    # Rehearse with an isolated payload and a local file in place of the
    # Windows registry. Never execute the distribution installer on the runner.
    & "$PSScriptRoot\test-rust-installer.ps1" -MakeNsis $compiler
    & "$PSScriptRoot\package-rust.ps1" -Installer -OutputDirectory $target -MakeNsis $compiler
} finally {
    $env:NSISDIR = $previous
    Pop-Location
}

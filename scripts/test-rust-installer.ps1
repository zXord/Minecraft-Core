# Exercise the actual setup/uninstall engine in a private folder. The shell
# include is replaced BEFORE compilation. Never run a public setup /S for QA.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$MakeNsis,
    [string]$Workspace = [IO.Path]::GetTempPath()
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$repository = (Resolve-Path -LiteralPath "$PSScriptRoot\..").Path
$parent = (Resolve-Path -LiteralPath $Workspace).Path
$previousNsis = $env:NSISDIR
$previousTest = $env:CORE_SETUP_TEST
$compiler = (Resolve-Path -LiteralPath $MakeNsis).Path
if ((Get-FileHash -LiteralPath $compiler -Algorithm SHA256).Hash -ne 'B043E554AFEFBFC56315669D0B4779793AEAE67F0F2A7A790E2EA91F05298EFF') {
    throw 'Use the pinned NSIS toolset.'
}
$source = Get-Content -LiteralPath "$repository\rust\windows\installer.nsi" -Raw
if ($source -notmatch '!include "integration.nsh"' -or $source -match '(?im)^\s*(WriteReg|DeleteReg|CreateShortcut)|\$(?:LOCALAPPDATA|SMPROGRAMS)|--register-shortcut') {
    throw 'Setup needs a replaceable Windows shell boundary for this rehearsal.'
}
$version = & node -p 'require(process.argv[1]).rustVersion()' "$PSScriptRoot\verify-release-artifacts.cjs"
if ($LASTEXITCODE -or !$version) { throw 'Cannot read the installer version from rust/Cargo.toml.' }
$name = "Core-Setup-Test-$([guid]::NewGuid().ToString('N'))"
$root = (New-Item -ItemType Directory -Path (Join-Path $parent $name)).FullName
$metadata = Join-Path $root "registration"
$program = Join-Path $root "App folder"
$binary = Join-Path $program "minecraft-core.exe"
$uninstaller = Join-Path $program "Uninstall.exe"
$setup = Join-Path $root "Core-Launcher-Test.exe"
$cache = Join-Path $root "Minecraft Core Rust\updates"
$cachedSetup = Join-Path $cache "Core-Launcher-Setup-$version.exe"
$payload = Join-Path $root "Test payload"
$restarts = Join-Path $root "restarts"
function Assert-ProgramFiles([bool] $Present) {
    foreach ($file in @($binary,$uninstaller,"$program\Third-party notices.txt",$metadata)) {
        if ((Test-Path -LiteralPath $file -PathType Leaf) -ne $Present) { throw "Unexpected file state at $file" }
    }
    if ($Present -and (Get-FileHash -LiteralPath $binary).Hash -ne (Get-FileHash -LiteralPath "$payload\minecraft-core.exe").Hash) {
        throw "Setup copied different bytes."
    }
}
function Invoke-SetupCheck([string] $Mode, [string] $Reply, [string] $Expected, [string[]] $Options=@(), [switch] $Cached) {
    $entry = if ($Mode -eq 'remove') { $uninstaller } elseif ($Cached) { $cachedSetup } else { $setup }
    [IO.File]::WriteAllText("$root\reply", $Reply)
    [IO.File]::WriteAllText("$root\result", '')
    [IO.File]::WriteAllText("$root\mode", '')
    $arguments = @{}
    if ($Options.Count) { $arguments.ArgumentList = $Options }
    $process = Start-Process -FilePath $entry -PassThru -WindowStyle Hidden @arguments
    if (!$process.WaitForExit(30000)) { throw "Timed out waiting for $Mode" }
    # The ordinary NSIS uninstaller starts a temp copy. Wait for the child.
    $limit = [datetime]::UtcNow.AddSeconds(10)
    $ready = $false
    $actual = $result = ''
    do {
        try {
            $actual = [IO.File]::ReadAllText("$root\mode")
            $result = [IO.File]::ReadAllText("$root\result")
        } catch [IO.IOException] {
            # The test probe may still have the status file open for writing.
            Start-Sleep -Milliseconds 40
            continue
        }
        if ($Options -contains '/S' -and $Mode -ne 'replace-silent') {
            $removed = !(Test-Path -LiteralPath $binary) -and !(Test-Path -LiteralPath $uninstaller) -and !(Test-Path -LiteralPath $metadata)
            $ready = ($Mode -ne 'remove' -or $removed) -and !$actual -and !$result
        } else {
            $ready = $actual -eq $Mode -and $result -eq $Expected
            if ($actual -eq $Mode -and $result -and $result -ne $Expected) { throw "Expected $Expected for $Mode, received $result." }
        }
        if (!$ready) { Start-Sleep -Milliseconds 40 }
    } while (!$ready -and [datetime]::UtcNow -lt $limit)
    if (!$ready) { throw "Unexpected handoff for $Mode ($Reply). Screen '$actual' result '$result'." }
    if ($Mode -ne 'remove' -and (($Reply -eq 'allow' -and $Expected -ne 'failed') -ne ($process.ExitCode -eq 0))) {
        throw "Unexpected setup exit code $($process.ExitCode)"
    }
    if (Test-Path -LiteralPath $restarts) { throw 'An ordinary installer run unexpectedly opened the launcher.' }
    "Passed $Mode $Reply $Expected $Options"
}
function Invoke-LateReaderRemoval([switch]$Silent) {
    # A reader can arrive between preflight and deleting the application.
    [IO.File]::WriteAllText("$root\late-reader",'')
    try {
        if ($Silent) {
            Invoke-SetupCheck remove allow '' @('/S')
        } else {
            Invoke-SetupCheck remove allow done
        }
    } finally {
        # Allow the fixture to release the executable even on a regression.
        $limit = [DateTime]::UtcNow.AddSeconds(3)
        while (!(Test-Path -LiteralPath "$root\reader-finished") -and [DateTime]::UtcNow -lt $limit) {
            Start-Sleep -Milliseconds 50
        }
    }
    foreach ($name in 'reader-ready','reader-finished','late-reader') {
        Remove-Item -LiteralPath (Join-Path $root $name)
    }
    Assert-ProgramFiles $false
    "Passed uninstall after a late file lock, silent=$Silent."
}
function Invoke-AppUpdateCheck([string] $Installed, [switch] $AlreadyClosed, [switch] $FailRegistration) {
    # Match the command already sent by published native launchers. A wizard
    # would get "cancel" so success cannot depend on clicking Update again.
    $exitSignal = Join-Path $root 'exit-launcher'
    foreach ($path in @($exitSignal,$restarts)) {
        if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
    }
    [IO.File]::WriteAllText("$root\reply",'cancel')
    [IO.File]::WriteAllText("$root\mode",'')
    [IO.File]::WriteAllText("$root\result",'')
    [IO.File]::WriteAllText($metadata,'previous')
    if ($FailRegistration) { [IO.File]::WriteAllText("$root\fail-register",'') }
    $previous = Start-Process -FilePath $Installed -PassThru -WindowStyle Hidden -ArgumentList '--hold'
    try {
        if ($AlreadyClosed) {
            [IO.File]::WriteAllText($exitSignal,'')
            if (!$previous.WaitForExit(15000) -or $previous.ExitCode) { throw 'Test launcher did not exit.' }
        }
        $process = Start-Process -FilePath $cachedSetup -PassThru -WindowStyle Hidden -ArgumentList "/WAITPID=$($previous.Id)"
        if (!$AlreadyClosed) {
            if ($process.WaitForExit(1000) -or [IO.File]::ReadAllText("$root\mode") -or
                [IO.File]::ReadAllText($metadata) -ne 'previous' -or (Test-Path -LiteralPath $restarts)) {
                throw 'Setup ran before the previous application exited.'
            }
            [IO.File]::WriteAllText($exitSignal,'')
        }
        if (!$process.WaitForExit(30000)) { throw 'Timed out waiting for a launcher update.' }
        if ([IO.File]::ReadAllText("$root\mode") -ne 'update-auto') { throw 'An approved update opened the wizard again.' }
        $result = [IO.File]::ReadAllText("$root\result")
        if ($FailRegistration) {
            if ($process.ExitCode -ne 2 -or $result -ne 'failed' -or (Test-Path -LiteralPath $restarts)) {
                throw 'Failed update must report the error without reopening.'
            }
        } else {
            if ($process.ExitCode -or $result -ne 'done') { throw 'Approved update failed.' }
            $limit = [datetime]::UtcNow.AddSeconds(10)
            while (!(Test-Path -LiteralPath $restarts) -and [datetime]::UtcNow -lt $limit) { Start-Sleep -Milliseconds 40 }
            if (!(Test-Path -LiteralPath $restarts)) { throw 'The updated launcher never reopened.' }
            Start-Sleep -Milliseconds 200
            $paths = [IO.File]::ReadAllLines($restarts)
            if ($paths.Length -ne 1 -or $paths[0] -ine $Installed) { throw 'Expected one restart in the original folder.' }
            Remove-Item -LiteralPath $restarts
        }
        "Passed in-app update, already closed=$AlreadyClosed, registration failure=$FailRegistration."
    } finally {
        [IO.File]::WriteAllText($exitSignal,'')
        if (!$previous.WaitForExit(15000) -or $previous.ExitCode) { throw 'The test launcher did not exit normally.' }
        if ($FailRegistration) { Remove-Item -LiteralPath "$root\fail-register" }
    }
}
try {
    $env:CORE_SETUP_TEST = $root
    $env:NSISDIR = Split-Path -Parent $compiler
    foreach ($dir in @('rust\windows','build-resources','Test payload')) { [void][IO.Directory]::CreateDirectory((Join-Path $root $dir)) }
    Copy-Item -LiteralPath "$repository\build-resources\icon.ico" -Destination "$root\build-resources\icon.ico"
    [IO.File]::WriteAllText("$root\rust\windows\installer.nsi",$source)
    $integration = @'
!define PROGRAM_DIR "__TEST_DIR__\App folder"
!define FORMER_DIR "__TEST_DIR__\Former"
!define UPDATE_DIR "__TEST_DIR__\Minecraft Core Rust\updates"
!macro SetupUnavailable
    CreateDirectory "__TEST_DIR__\window-error"
!macroend
!macro RestartUnavailable
    CreateDirectory "__TEST_DIR__\restart-error"
!macroend
!macro DetectOriginal
    IfFileExists "__TEST_DIR__\original" 0 +2
    StrCpy $mode "replace"
!macroend
!macro RegisterApp
    IfFileExists "__TEST_DIR__\fail-register" 0 +2
    Goto failed
    FileOpen $5 "__TEST_DIR__\registration" w
    FileWrite $5 "test"
    FileClose $5
!macroend
!macro RemoveShortcuts
    IfFileExists "__TEST_DIR__\App folder\minecraft-core.exe" +2 0
    Goto failed
    IfFileExists "__TEST_DIR__\late-reader" 0 reader_done
    Exec '"__TEST_DIR__\Test payload\minecraft-core.exe" --brief-lock'
    IfErrors failed
    StrCpy $4 100
    wait_for_reader:
    IfFileExists "__TEST_DIR__\reader-ready" reader_done
    Sleep 20
    IntOp $4 $4 - 1
    StrCmp $4 0 failed wait_for_reader
    reader_done:
!macroend
!macro UnregisterApp
    Delete "__TEST_DIR__\registration"
!macroend
'@
    [IO.File]::WriteAllText("$root\rust\windows\integration.nsh", $integration.Replace('__TEST_DIR__',$root.Replace('$','$$')))
    & rustc --edition=2024 "$repository\rust\tests\fixtures\installer-probe.rs" -o "$payload\minecraft-core.exe"
    if ($LASTEXITCODE) { throw 'Could not build the setup probe.' }
    [IO.File]::WriteAllText("$payload\Third-party notices.txt",'fixture')
    & $compiler '/V2' "/DVERSION=$version" "/DINPUT=$payload" "/DOUTPUT=$setup" "$root\rust\windows\installer.nsi"
    if ($LASTEXITCODE) { throw 'Could not compile the isolated installer.' }
    [void][IO.Directory]::CreateDirectory($cache)
    Copy-Item -LiteralPath $setup -Destination $cachedSetup

    Invoke-SetupCheck install cancel ''
    # No such PID can be a Windows process. This models an already exited app.
    $exited = '/WAITPID=2147483647'
    Invoke-SetupCheck install cancel '' @($exited) -Cached
    Assert-ProgramFiles $false
    Invoke-SetupCheck install crash ''
    if (!(Test-Path -LiteralPath "$root\window-error" -PathType Container)) { throw 'No window error was reported.' }
    Assert-ProgramFiles $false
    # Electron's quitAndInstall flags should use the replacement screen.
    $old = Join-Path $root 'original'
    [IO.File]::WriteAllText($old, 'old app')
    Invoke-SetupCheck replace cancel '' @($exited) -Cached
    Invoke-SetupCheck replace cancel '' @('--updated','--force-run')
    Assert-ProgramFiles $false
    if (!(Test-Path -LiteralPath $old)) { throw 'Cancellation retired the original app.' }
    [IO.File]::WriteAllText("$root\fail-register", '')
    Invoke-SetupCheck replace allow failed
    if (!(Test-Path -LiteralPath $old)) { throw 'Failed registration retired the original app.' }
    Remove-Item -LiteralPath "$root\fail-register"
    Invoke-SetupCheck replace cleanup-error done
    if (!(Test-Path -LiteralPath $old)) { throw 'Failed replacement was reported as complete.' }
    Invoke-SetupCheck replace allow done @('--updated','--force-run')
    if (Test-Path -LiteralPath $old) { throw 'The original app was left installed.' }
    Assert-ProgramFiles $true
    [IO.File]::WriteAllText("$program\personal.txt",'preserved')
    Invoke-SetupCheck update cancel ''
    Assert-ProgramFiles $true
    Invoke-SetupCheck update allow done
    Assert-ProgramFiles $true
    Invoke-AppUpdateCheck $binary
    Invoke-AppUpdateCheck $binary -AlreadyClosed
    Invoke-AppUpdateCheck $binary -FailRegistration
    Assert-ProgramFiles $true
    Invoke-SetupCheck update cancel '' -Cached
    Invoke-SetupCheck update cancel '' @($exited)
    Invoke-SetupCheck update cancel '' @('/WAITPID=invalid') -Cached
    Invoke-SetupCheck update cancel '' @('/WAITPID=0') -Cached
    Invoke-SetupCheck update cancel '' @($exited,'/other') -Cached
    Invoke-SetupCheck update allow '' @('/S',$exited) -Cached
    Invoke-SetupCheck update allow '' @('/S')
    Invoke-SetupCheck remove cancel ''
    Assert-ProgramFiles $true
    foreach ($file in @("$program\Third-party notices.txt",$binary,$uninstaller)) {
        $locked = [IO.File]::Open($file,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
        try {
            Invoke-SetupCheck remove allow failed
            Assert-ProgramFiles $true
            Invoke-SetupCheck update allow failed
            Assert-ProgramFiles $true
        } finally { $locked.Dispose() }
    }
    Invoke-LateReaderRemoval
    [IO.File]::WriteAllText($old, 'old app')
    Invoke-SetupCheck replace-silent allow done @('/S')
    if (Test-Path -LiteralPath $old) { throw 'Silent upgrade missed the original app.' }
    Assert-ProgramFiles $true
    Invoke-LateReaderRemoval -Silent
    Invoke-SetupCheck install allow done
    Assert-ProgramFiles $true
    Invoke-SetupCheck remove allow done
    Assert-ProgramFiles $false
    Invoke-SetupCheck install allow '' @('/S')
    Assert-ProgramFiles $true
    Invoke-SetupCheck remove allow '' @('/S')
    Assert-ProgramFiles $false
    [void][IO.Directory]::CreateDirectory("$root\Former")
    Copy-Item -LiteralPath "$payload\minecraft-core.exe" -Destination "$root\Former\minecraft-core.exe"
    [IO.File]::WriteAllText("$root\Former\Uninstall.exe",'placeholder')
    Invoke-SetupCheck update allow done
    if ((Test-Path -LiteralPath $binary) -or !(Test-Path -LiteralPath "$root\Former\Third-party notices.txt")) {
        throw 'The previous install location was lost.'
    }
    Invoke-AppUpdateCheck "$root\Former\minecraft-core.exe"
    if ([IO.File]::ReadAllText("$program\personal.txt") -ne 'preserved') {throw 'An unrelated file was touched.'}
    'Rehearsal passed. No system registration or real profile was used.'
} finally {
    $env:NSISDIR = $previousNsis
    $env:CORE_SETUP_TEST = $previousTest
    $actual = (Resolve-Path -LiteralPath $root).Path
    if ($actual -ne (Join-Path $parent $name) -or (Get-Item -LiteralPath $actual -Force).LinkType -or
        (Get-ChildItem -LiteralPath $actual -Force -Recurse -Attributes ReparsePoint | Select-Object -First 1)) {
        throw 'Unexpected rehearsal path. Nothing was removed.'
    }
    Remove-Item -LiteralPath $actual -Recurse -Force
}

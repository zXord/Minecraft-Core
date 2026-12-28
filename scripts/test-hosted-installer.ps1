# Test the real distribution on a fresh, disposable GitHub Windows runner.
# Local development uses test-rust-installer.ps1 with redirected setup instead.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
    $env:RUNNER_OS -cne 'Windows' -or $env:RUNNER_ARCH -cne 'X64' -or $env:GITHUB_EVENT_NAME -cne 'workflow_dispatch') {
    throw 'Run this check only on a disposable GitHub-hosted Windows x64 runner.'
}
$repo = (Resolve-Path -LiteralPath "$PSScriptRoot\..").Path
if ($repo -ne $env:GITHUB_WORKSPACE -or !(Test-Path -LiteralPath $env:RUNNER_TEMP -PathType Container)) {
    throw 'Expected the release workflow workspace.'
}
$version = (Get-Content -LiteralPath "$repo\package.json" -Raw | ConvertFrom-Json).version
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Invalid release version' }
$programs = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Programs'
$folder = Join-Path $programs 'Core Launcher'
$old = Join-Path $programs 'Minecraft Core'
$start = [Environment]::GetFolderPath('Programs')
$desktop = [Environment]::GetFolderPath('DesktopDirectory')
$oldKey = 'HKCU:\Software\ade4bf3b-9814-5be8-858f-034b41fd69d2'
$uninstall = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall'
$legacy = Join-Path $uninstall 'ade4bf3b-9814-5be8-858f-034b41fd69d2'
$native = Join-Path $uninstall 'MinecraftCoreRust'
$setup = "$repo\dist\Core-Launcher-Setup-$version.exe"
$releases = [ordered]@{
    '26.12.2' = '7d01dd591f8939da3e024e1e4a6888421cd516d3a58c778f9dbfcdb976f0f70d'
    '26.12.3' = '537fea6451cb53bf587ba826e7f693310412e2ec55b5f9db096cfc182adc8899'
    '26.12.4' = '295e3818e7d94e59e7725d7b1267db1c2145c2678f1d44d557b999ef061e5d6a'
    '26.12.5' = '2e1c68e3e414eee8d45a7abcebd299c06216152ca64efa0c9f4e3e48bc5ee5b2'
}
$previous = $null
$app = "$folder\minecraft-core.exe"
$remove = "$folder\Uninstall.exe"
if (!$start -or !$desktop) { throw 'Missing Windows shell folders' }
foreach ($p in @($folder, $old, "$programs\Minecraft Core Rust", $oldKey, $legacy, $native,
    "$start\Core Launcher.lnk", "$desktop\Core Launcher.lnk", "$start\Minecraft Core.lnk", "$desktop\Minecraft Core.lnk")) {
    if (Test-Path -LiteralPath $p) { throw "Expected a clean runner. Found $p" }
}
$run = Get-ItemProperty -LiteralPath 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -ErrorAction SilentlyContinue
if ($run -and ($run.PSObject.Properties['Minecraft Core Rust'] -or $run.PSObject.Properties['Minecraft Core'])) {
    throw 'Unexpected existing startup entry.'
}
$source = Join-Path $env:RUNNER_TEMP 'installer\Core Launcher'
$hash = (Get-FileHash -LiteralPath $setup).Hash
if ($hash -ne (Get-FileHash -LiteralPath "$env:RUNNER_TEMP\installer\Core-Launcher-Setup-$version.exe").Hash) {
    throw 'Setup differs from the verified release.'
}
$shell = New-Object -ComObject WScript.Shell
function Invoke-TestSetup([string]$File) {
    if ($File -notin @($setup,$remove,$previous) -or (Get-Item -LiteralPath $File -Force).LinkType) { throw 'Unexpected setup path' }
    if ($File -eq $previous -and (Get-FileHash -LiteralPath $previous).Hash -ne $previousHash) {
        throw "The previous setup differs from the original $previousVersion release"
    }
    $process = Start-Process -FilePath $File -ArgumentList '/S' -WindowStyle Hidden -WorkingDirectory $env:RUNNER_TEMP -PassThru
    if (!$process.WaitForExit(120000) -or $process.ExitCode -ne 0) { throw "Failed to run $File" }
}
function Confirm-CoreInstallation {
    $registration = Get-ItemProperty -LiteralPath $native
    if ($registration.InstallLocation -ne $folder -or $registration.DisplayName -cne 'Core Launcher' -or
        $registration.DisplayVersion -ne $version -or $registration.UninstallString -ne ('"'+$remove+'"') -or
        !(Test-Path -LiteralPath $remove -PathType Leaf) -or
        $shell.CreateShortcut("$start\Core Launcher.lnk").TargetPath -ne $app) {
        throw 'Invalid application registration or Start shortcut'
    }
    foreach ($name in 'minecraft-core.exe','Third-party notices.txt') {
        if ((Get-FileHash -LiteralPath "$folder\$name").Hash -ne (Get-FileHash -LiteralPath "$source\$name").Hash) {
            throw "Unexpected installed $name"
        }
    }
}
function Confirm-CoreRemoval {
    Invoke-TestSetup $remove
    $until = [DateTime]::UtcNow.AddSeconds(45)
    do {
        $remaining = @($app,$remove,$native,"$folder\Third-party notices.txt","$start\Core Launcher.lnk","$desktop\Core Launcher.lnk") |
            Where-Object { Test-Path -LiteralPath $_ }
        if (!$remaining) { return }
        Start-Sleep -Milliseconds 250
    } while ([DateTime]::UtcNow -lt $until)
    throw "Uninstall left $remaining"
}
Invoke-TestSetup $setup
Confirm-CoreInstallation
Write-Output 'Clean install matched the binaries, notices, Start shortcut and Windows registration.'
Invoke-TestSetup $setup
Confirm-CoreInstallation
Confirm-CoreRemoval
Write-Output 'Reinstallation and silent uninstall passed.'

# Exercise real native upgrades on a machine with both profile lists.
$saved = @{}
foreach ($label in 'Minecraft Core','Minecraft Core Rust') {
    $data = Join-Path ([Environment]::GetFolderPath('ApplicationData')) $label
    $config = Join-Path $data 'config\minecraft-core-config.json'
    $game = Join-Path $env:RUNNER_TEMP "test-profile-$label"
    $world = Join-Path $game 'saves\Example\level.dat'
    if ((Test-Path -LiteralPath $data) -or (Test-Path -LiteralPath $game)) { throw 'Expected an unused profile folder' }
    [void][IO.Directory]::CreateDirectory((Split-Path -Parent $config))
    [void][IO.Directory]::CreateDirectory((Split-Path -Parent $world))
    $row = @{id = [guid]::NewGuid().ToString(); name = $label; type = 'client'; path = $game}
    [IO.File]::WriteAllText($config, (@{instances = @($row)} | ConvertTo-Json -Depth 5))
    [IO.File]::WriteAllText($world, "world for $label")
    foreach ($file in $world,$config) { $saved[$file] = (Get-FileHash -LiteralPath $file).Hash }
}
function Confirm-SavedProfiles {
    foreach ($file in $saved.Keys) {
        if ((Get-FileHash -LiteralPath $file).Hash -ne $saved[$file]) { throw "Changed profile data at $file" }
    }
}
foreach ($previousVersion in $releases.Keys) {
    if ([version]$version -le [version]$previousVersion) { throw 'The test must upgrade an earlier public release.' }
    $previousHash = $releases[$previousVersion]
    $previous = Join-Path $env:RUNNER_TEMP "Core-Launcher-Setup-$previousVersion.exe"
    if (Test-Path -LiteralPath $previous) { throw 'Unexpected previous installer' }
    Invoke-WebRequest -Uri "https://github.com/zXord/Minecraft-Core/releases/download/v$previousVersion/Core-Launcher-Setup-$previousVersion.exe" -OutFile $previous -TimeoutSec 180 -MaximumRetryCount 2
    Invoke-TestSetup $previous
    if ((Get-ItemProperty -LiteralPath $native).DisplayVersion -ne $previousVersion -or
        $shell.CreateShortcut("$start\Core Launcher.lnk").TargetPath -ne $app) {
        throw 'The previous native version did not install correctly'
    }
    Confirm-SavedProfiles
    Invoke-TestSetup $setup
    Confirm-CoreInstallation
    Confirm-SavedProfiles
    Confirm-CoreRemoval
    Confirm-SavedProfiles
    Write-Output "$previousVersion update and silent removal preserved both profile lists and test worlds."
}

# For the Electron migration, use the original release as data only. Do not launch
# the older installer, its app, or its uninstaller on the runner.
$fixture = Join-Path $env:RUNNER_TEMP ('legacy-' + [guid]::NewGuid().ToString('N'))
[void](New-Item -ItemType Directory -Path $fixture)
$archive = Join-Path $repo 'vendor\7zip\x64\7z.exe'
$package = Join-Path $fixture 'Minecraft-Core-Setup-26.6.1.exe'
Invoke-WebRequest -Uri 'https://github.com/zXord/Minecraft-Core/releases/download/v26.6.1/Minecraft-Core-Setup-26.6.1.exe' -OutFile $package -TimeoutSec 180 -MaximumRetryCount 2
if ((Get-FileHash -LiteralPath $package).Hash -ne '5d90869787cab386741441425dd95a8d1743e968170fb31b9cbea882ca3d09cb') {
    throw 'The legacy setup differs from the original 26.6.1 release'
}
[void](New-Item -Path $old -ItemType Directory)
& $archive e $package -r 'app-64.7z' "-o$fixture" -aos -bso0
if ($LASTEXITCODE) { throw 'Missing original archive' }
& $archive e $package -r 'uninstallerIcon.ico' 'Uninstall Minecraft Core.exe' "-o$old" -aos -bso0
if ($LASTEXITCODE) { throw 'Missing legacy installation metadata' }
& $archive x "$fixture\app-64.7z" "-o$old" -aos -bso0
if ($LASTEXITCODE -or @(Get-ChildItem -LiteralPath $old -File -Recurse).Count -ne 78) { throw 'Incomplete original app' }
[void][IO.Directory]::CreateDirectory("$old\saves\Fixture")
[IO.File]::WriteAllText("$old\saves\Fixture\level.dat",'saved world')
foreach ($dir in @($start,$desktop)) {
    $link = $shell.CreateShortcut("$dir\Minecraft Core.lnk")
    $link.TargetPath = "$old\Minecraft Core.exe"
    $link.Save()
}
[void](New-Item -Path $oldKey)
[void](New-Item -Path $legacy)
Set-ItemProperty -LiteralPath $oldKey -Name InstallLocation -Value $old
Set-ItemProperty -LiteralPath $legacy -Name DisplayName -Value 'Minecraft Core'
Set-ItemProperty -LiteralPath $legacy -Name Publisher -Value 'zXord'
Set-ItemProperty -LiteralPath $legacy -Name DisplayVersion -Value '26.6.1'
Set-ItemProperty -LiteralPath $legacy -Name UninstallString -Value ('"'+$old+'\Uninstall Minecraft Core.exe" /currentuser')
Invoke-TestSetup $setup
Confirm-CoreInstallation
if ((Test-Path -LiteralPath $oldKey) -or (Test-Path -LiteralPath $legacy) -or
    (Test-Path -LiteralPath "$start\Minecraft Core.lnk") -or (Test-Path -LiteralPath "$desktop\Minecraft Core.lnk") -or
    $shell.CreateShortcut("$desktop\Core Launcher.lnk").TargetPath -ne $app -or
    @(Get-ChildItem -LiteralPath $old -Recurse -File).Count -ne 1) {
    throw 'Expected one registered launcher and only the saved world to remain in the old folder'
}
Confirm-CoreRemoval
Confirm-SavedProfiles
if ([IO.File]::ReadAllText("$old\saves\Fixture\level.dat") -cne 'saved world') { throw 'Lost test world' }
Write-Output '26.6.1 replacement, desktop shortcut migration and saved world retention passed.'
if ((Get-FileHash -LiteralPath $setup).Hash -ne $hash) { throw 'The staged installer changed during testing' }

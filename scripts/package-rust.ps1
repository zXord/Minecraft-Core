# Windows x64. The default build creates an isolated, portable preview.
# -Installer is the only path that opts into the native distribution feed.
[CmdletBinding()]
param(
    [string]$OutputDirectory,
    [switch]$Installer,
    [ValidateRange(0,65535)][int]$AlphaNumber = 0,
    [string]$MakeNsis = 'makensis.exe'
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if ($Installer -and $AlphaNumber) { throw 'An alpha cannot be packaged as an installer' }
if ($PSBoundParameters.ContainsKey('AlphaNumber') -and !$AlphaNumber) { throw 'Specify a positive alpha number' }

function Invoke-ProjectCargo {
    param([string[]]$Arguments)
    & cargo @Arguments
    if ($LASTEXITCODE -ne 0) { throw "cargo $Arguments failed ($LASTEXITCODE)" }
}

function Write-DependencyNotices {
    param($Metadata, [string[]]$Tree, [string]$Destination)
    $packages = @{}
    foreach ($entry in $Tree) {
        if ($entry -match '^(\S+ v\S+)') { $packages[$Matches[1]] = $true }
    }
    $lines = [Text.StringBuilder]::new()
    $texts = [Collections.Generic.Dictionary[string,int]]::new([StringComparer]::Ordinal)
    $null = $lines.AppendLine('Core Launcher | Rust dependencies and notices')
    $null = $lines.AppendLine('License texts are listed once below, in order of first use.')
    $crates = @($Metadata.packages | Where-Object { $_.source -and $packages.ContainsKey("$($_.name) v$($_.version)") } | Sort-Object name,version)
    if (!$crates.Count -or $crates.Count -ne ($packages.Count - 1)) { throw 'Unexpected Cargo dependency graph' }
    foreach ($crate in $crates) {
        $folder = Split-Path -Parent $crate.manifest_path
        $files = @(Get-ChildItem -LiteralPath $folder -File | Where-Object Name -Match '^(LICENSE|LICENCE|COPYING|NOTICE)')
        switch ($crate.name) {
            'epaint_default_fonts' { $files += @(Get-ChildItem -LiteralPath $folder -File -Recurse -Filter '*.txt') }
            'aws-lc-sys' { $files = @(Get-ChildItem -LiteralPath $folder -File -Recurse -Filter 'LICENSE') }
            # Upstream blake2_simd 47714dc3c424e82213d7f2eb4a833e3843017be5, omitted from the crate.
            'blake2s_simd' { $files += Get-Item -LiteralPath "$PSScriptRoot\..\rust\windows\blake2s_simd-LICENSE.txt" }
            'clipboard-win' {
                $boost = ($crates | Where-Object name -EQ 'error-code' | Select-Object -First 1)
                if ($boost.license -ne 'BSL-1.0' -or $crate.license -ne $boost.license) { throw 'Check Boost license' }
                $files += Get-Item -LiteralPath (Join-Path (Split-Path -Parent $boost.manifest_path) 'LICENSE')
            }
        }
        # Several workspace members leave the standard Apache license in
        # the upstream workspace. Include that text for each such crate.
        if ($crate.license -match 'Apache-2.0' -and !($files | Where-Object Name -Match '^LICENSE-APACHE')) {
            $apache = ($crates | Where-Object name -EQ 'anyhow' | Select-Object -First 1)
            $files += Get-Item -LiteralPath (Join-Path (Split-Path -Parent $apache.manifest_path) 'LICENSE-APACHE')
        }
        if (!$files.Count) { throw "Check notices for $($crate.name)" }
        $ids = foreach ($file in ($files | Sort-Object FullName)) {
            $body = [IO.File]::ReadAllText($file.FullName).Trim()
            if (!$body) { throw "Missing text in $($file.Name)" }
            if (!$texts.ContainsKey($body)) { $texts.Add($body, $texts.Count + 1) }
            $texts[$body]
        }
        $numbers = ($ids | Sort-Object -Unique) -join ', '
        $null = $lines.AppendLine()
        $null = $lines.AppendLine("$($crate.name) $($crate.version)  [$numbers]")
        $null = $lines.AppendLine($crate.license)
        $null = $lines.AppendLine(($crate.authors -join ', '))
        $null = $lines.AppendLine($crate.repository)
    }
    foreach ($entry in $texts.GetEnumerator() | Sort-Object Value) {
        $null = $lines.AppendLine()
        $null = $lines.AppendLine("[$($entry.Value)]")
        $null = $lines.AppendLine($entry.Key)
    }
    $null = $lines.AppendLine("Lucide UI icons (0.511.0)")
    $null = $lines.AppendLine([IO.File]::ReadAllText("$PSScriptRoot\..\rust\assets\LUCIDE-LICENSE.txt"))
    $standard = Join-Path (& rustc --print sysroot) 'share\doc\rust\COPYRIGHT-library.html'
    if (Test-Path -LiteralPath $standard) {
        $html = [IO.File]::ReadAllText($standard)
        $null = $lines.AppendLine([Net.WebUtility]::HtmlDecode(($html -replace '<[^>]*>', '')))
    }
    [IO.File]::WriteAllText($Destination, $lines.ToString(), [Text.UTF8Encoding]::new($true))
}

if ($env:OS -ne 'Windows_NT') { throw 'Use a Windows build host' }
if ($Installer) { $MakeNsis = (Get-Command $MakeNsis -CommandType Application).Source }
if ($OutputDirectory) { $OutputDirectory = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory) }
if ($AlphaNumber -and $OutputDirectory -and (Test-Path -LiteralPath $OutputDirectory)) {
    if (!(Test-Path -LiteralPath $OutputDirectory -PathType Container) -or
        (Get-ChildItem -LiteralPath $OutputDirectory -Force | Select-Object -First 1)) {
        throw 'Use an empty directory for the alpha package'
    }
}
$previousAlpha = $env:CORE_LAUNCHER_ALPHA
Push-Location -LiteralPath "$PSScriptRoot\.."
try {
    $env:CORE_LAUNCHER_ALPHA = if ($AlphaNumber) { "$AlphaNumber" } else { $null }
    $triple = ((& rustc -vV | Select-String '^host: ').ToString() -split ' ')[1]
    if ($triple -notmatch '^x86_64-pc-windows-(msvc|gnu)$') { throw "Unsupported target $triple" }
    $features = @()
    if ($Installer) { $features += @('--features','distribution') }
    # Release binaries retain paths in panic messages even with symbols stripped.
    # Pass these to dependencies too and keep the caller's environment unchanged.
    $portable = @()
    if ($AlphaNumber -or $Installer) {
        $homePath = [Environment]::GetFolderPath('UserProfile')
        $cargoPath = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $homePath '.cargo' }
        $flags = @(
            "--remap-path-prefix=$homePath=C:\build\home"
            "--remap-path-prefix=$cargoPath=C:\build\cargo"
            "--remap-path-prefix=$((Get-Location).Path)=C:\build\source"
        )
        $portable = @('--config', ('build.rustflags=' + (ConvertTo-Json -InputObject $flags -Compress)))
    }
    Invoke-ProjectCargo -Arguments ($portable + @('build', '--release', '--locked', '--bin', 'minecraft-core') + $features)
    $metadata = Invoke-ProjectCargo -Arguments (@('metadata', '--locked', '--format-version', '1', '--filter-platform', $triple) + $features) | ConvertFrom-Json
    $tree = Invoke-ProjectCargo -Arguments (@('tree', '--locked', '-e', 'normal', '--prefix', 'none', '--format', '{p}', '--no-dedupe') + $features)
    $version = ($metadata.packages | Where-Object name -EQ 'minecraft-core').version
    if (!$OutputDirectory) {
        $OutputDirectory = Join-Path $metadata.target_directory 'packages'
        if ($AlphaNumber) {
            $OutputDirectory = Join-Path $OutputDirectory "$version-alpha.$AlphaNumber"
            if (Test-Path -LiteralPath $OutputDirectory) { throw 'Choose an empty -OutputDirectory or a new alpha number' }
        }
    }
    $label = if ($Installer) { 'Core Launcher' } elseif ($AlphaNumber) { 'Core Launcher Alpha' } else { 'Core Launcher Preview' }
    $folder = [IO.Directory]::CreateDirectory((Join-Path $OutputDirectory $label)).FullName
    $binary = Join-Path $metadata.target_directory 'release\minecraft-core.exe'
    $info = (Get-Item -LiteralPath $binary).VersionInfo
    $expected = if ($Installer) { 'Core Launcher' } elseif ($AlphaNumber) { "Core Launcher - Alpha $AlphaNumber" } else { 'Core Launcher - Preview' }
    if ($info.FileVersion -ne $version -or $info.FileDescription -ne $expected) { throw 'Unexpected build version or channel' }
    Copy-Item -LiteralPath $binary -Destination (Join-Path $folder 'minecraft-core.exe')
    Write-DependencyNotices -Metadata $metadata -Tree $tree -Destination (Join-Path $folder 'Third-party notices.txt')
    if ($Installer) {
        $name = "Core-Launcher-Setup-$version.exe"
        $file = Join-Path $OutputDirectory $name
        & $MakeNsis '/V3' "/DVERSION=$version" "/DINPUT=$folder" "/DOUTPUT=$file" "$PSScriptRoot\..\rust\windows\installer.nsi"
        if ($LASTEXITCODE -ne 0) { throw "NSIS failed ($LASTEXITCODE)" }
    } else {
        $members = @((Join-Path $folder 'minecraft-core.exe'), (Join-Path $folder 'Third-party notices.txt'))
        if ($AlphaNumber) {
            $name = "Core-Launcher-$version-alpha.$AlphaNumber-Windows-x64.zip"
            $readme = Join-Path $folder 'START HERE.txt'
            Copy-Item -LiteralPath "$PSScriptRoot\..\docs\alpha-testing.txt" -Destination $readme
            $members += $readme
        } else {
            $name = "Core-Launcher-Preview-$version.zip"
        }
        $file = Join-Path $OutputDirectory $name
        Compress-Archive -LiteralPath $members -DestinationPath $file -Force:(!$AlphaNumber)
    }
    $sum = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant()
    "$sum  $name" | Set-Content -LiteralPath "$file.sha256" -Encoding ascii
    & "$PSScriptRoot\test-rust-package.ps1" -OutputDirectory $OutputDirectory -Installer:$Installer -AlphaNumber $AlphaNumber
    if ($AlphaNumber) {
        $guide = [IO.File]::ReadAllText($readme).Trim()
        $notes = @(
            "## Core Launcher $version-alpha.$AlphaNumber for Windows x64", '',
            $guide, '', '**SHA-256**', '', "    $sum  $name", ''
        ) -join [Environment]::NewLine
        [IO.File]::WriteAllText((Join-Path $OutputDirectory 'RELEASE-NOTES.md'), $notes)
    }
} finally {
    $env:CORE_LAUNCHER_ALPHA = $previousAlpha
    Pop-Location
}

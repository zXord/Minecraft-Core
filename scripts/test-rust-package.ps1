# Check package contents without running an installer or opening an account.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$OutputDirectory,
    [switch]$Installer,
    [ValidateRange(0,65535)][int]$AlphaNumber = 0
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($Installer -and $AlphaNumber) { throw 'An alpha cannot be packaged as an installer' }
$root = (Resolve-Path -LiteralPath $OutputDirectory).Path
$line = Get-Content -LiteralPath "$PSScriptRoot\..\rust\Cargo.toml" |
    Where-Object { $_ -match '^version\s*=' } | Select-Object -First 1
$version = ($line.Split('"'))[1]
$stem = if ($Installer) { 'Core-Launcher-Setup' } else { 'Core-Launcher-Preview' }
$ext = if ($Installer) { 'exe' } else { 'zip' }
$name = if ($AlphaNumber) { "Core-Launcher-$version-alpha.$AlphaNumber-Windows-x64.zip" } else { "$stem-$version.$ext" }
$file = Join-Path $root $name

# Inspect the Windows resource section directly. VersionInfo alone would
# miss a stale assembly identity or an extra linker-generated manifest.
$folder = if ($Installer) { 'Core Launcher' } elseif ($AlphaNumber) { 'Core Launcher Alpha' } else { 'Core Launcher Preview' }
$notices = Get-Content -LiteralPath (Join-Path $root "$folder\Third-party notices.txt") -Raw -Encoding UTF8
foreach ($token in @('aws-lc-sys', 'egui_software_backend', 'egui-winit', 'softbuffer', "2018 Jack O'Connor", 'Ubuntu Font', 'rars', 'rustls', 'Boost Software License', 'Lucide UI icons')) {
    if ($notices -notmatch [regex]::Escape($token)) { throw "Missing notice for $token" }
}
$binary = Join-Path (Join-Path $root $folder) 'minecraft-core.exe'
$identity = if ($Installer) { 'MinecraftCore.Rust' } elseif ($AlphaNumber) { 'MinecraftCore.RustAlpha' } else { 'MinecraftCore.RustPreview' }
if ($AlphaNumber -or $Installer) {
    $homePath = [Environment]::GetFolderPath('UserProfile')
    if ($homePath) {
        $image = [Text.Encoding]::UTF8.GetString([IO.File]::ReadAllBytes($binary))
        foreach ($prefix in @(($homePath + '\'), ($homePath.Replace('\', '/') + '/'))) {
            if ($image.Contains($prefix, [StringComparison]::OrdinalIgnoreCase)) {
                throw 'The package still contains this Windows profile path. Check custom rustflags before sharing.'
            }
        }
        $image = $null
    }
}
$stream = [IO.File]::OpenRead($binary)
try {
    $reader = [Reflection.PortableExecutable.PEReader]::new($stream)
    try {
        $resource = $reader.PEHeaders.PEHeader.ResourceTableDirectory
        $block = $reader.GetSectionData($resource.RelativeVirtualAddress)
        $bytes = [byte[]]$block.GetContent(0, $resource.Size)
        $text = [Text.Encoding]::UTF8.GetString($bytes)
        $manifests = [regex]::Matches($text, '(?s)<assembly\s+[^>]*>.*?</assembly>')
        if ($manifests.Count -ne 1) { throw 'Expected one embedded application manifest' }
        [xml]$document = $manifests[0].Value
        $assembly = $document.assembly
        if ($assembly.assemblyIdentity.name -cne $identity -or $assembly.assemblyIdentity.version -cne "$version.0") {
            throw 'The embedded Windows assembly does not match the package channel and version'
        }
        if ($assembly.trustInfo.security.requestedPrivileges.requestedExecutionLevel.level -ne 'asInvoker' -or
            $assembly.application.windowsSettings.longPathAware.InnerText -ne 'true' -or
            $assembly.application.windowsSettings.dpiAwareness.InnerText -notmatch '^PerMonitorV2\b') {
            throw 'The native application manifest is missing its execution level or long path support'
        }
    } finally { $reader.Dispose() }
} finally { $stream.Dispose() }
$sum = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant()
if ((Get-Content -LiteralPath "$file.sha256" -Raw).Trim() -cne "$sum  $name") {
    throw 'Package hash mismatch'
}
if ($Installer) {
    $info = (Get-Item -LiteralPath $file).VersionInfo
    if ($info.FileVersion -ne $version -or $info.FileDescription -ne 'Core Launcher native installer') {
        throw 'The installer does not match the Cargo package'
    }
} else {
    $preview = Join-Path $root $folder
    $info = (Get-Item -LiteralPath $binary).VersionInfo
    $expected = if ($AlphaNumber) { "Core Launcher - Alpha $AlphaNumber" } else { 'Core Launcher - Preview' }
    if ($info.FileVersion -ne $version -or $info.FileDescription -cne $expected) {
        throw 'Unexpected portable version or channel'
    }
    $members = @('minecraft-core.exe', 'Third-party notices.txt')
    if ($AlphaNumber) {
        $members += 'START HERE.txt'
        if ((Get-FileHash -LiteralPath (Join-Path $preview 'START HERE.txt')).Hash -ne
            (Get-FileHash -LiteralPath "$PSScriptRoot\..\docs\alpha-testing.txt").Hash) {
            throw 'Alpha test instructions have changed'
        }
        if (Get-ChildItem -LiteralPath $root -File | Where-Object Name -Match '^(latest\.yml|.*\.(exe|blockmap))$') {
            throw 'An alpha must stay separate from the stable release feed'
        }
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($file)
    try {
        if ($zip.Entries.Count -ne $members.Count) { throw 'Unexpected files in portable package' }
        foreach ($leaf in $members) {
            $member = $zip.GetEntry($leaf)
            if (!$member) { throw "Missing preview file $leaf" }
            $stream = $member.Open()
            try { $hash = (Get-FileHash -Algorithm SHA256 -InputStream $stream).Hash }
            finally { $stream.Dispose() }
            if ($hash -ne (Get-FileHash -LiteralPath (Join-Path $preview $leaf) -Algorithm SHA256).Hash) {
                throw "Archived $leaf does not match the unpacked file"
            }
        }
    } finally { $zip.Dispose() }
}
"Verified $name ($sum)"

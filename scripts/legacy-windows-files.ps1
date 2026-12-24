# Reproduce the embedded per-version allowlist from the seven public x64
# installers. Offline only. Never derive deletion permissions from a live app.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Directory)
$ErrorActionPreference = 'Stop'
$archive = Join-Path $PSScriptRoot '..\vendor\7zip\x64\7z.exe'
$releases = [ordered]@{
    '25.12.5' = '3d0c4f8872ef93a212aedd2c08f53836c7ee05bfc662a9a4e4716b39a6810858'
    '26.3.1' = 'ee0fac2dcbfd954a4eb5dac966f2f5e5ab57beb749a23ee67c5e2dc268b975f5'
    '26.3.2' = '2286b93194a97f982a926a4df19a476748bff0bc44ad5253338cceb8b1210a29'
    '26.4.1' = '730dd8ff59f7b49d2f2e5fbc0101fd5db42e67957b9c66727f756777aaa97bf6'
    '26.4.2' = '91e605ad98b3eaf951d03e357c866cfc73ed954625941733bd0f07244ba214a1'
    '26.4.3' = '989ec97859e6915ac97e88d03ff9cf9645e6a648ba686cedb31943965a3fca3b'
    '26.6.1' = '5d90869787cab386741441425dd95a8d1743e968170fb31b9cbea882ca3d09cb'
}
$files = @{}
foreach ($version in $releases.Keys) {
    $setup = Join-Path $Directory "Minecraft-Core-Setup-$version.exe"
    if ((Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash -ne $releases[$version]) {
        throw "Unexpected installer for $version"
    }
    $parent = (Resolve-Path -LiteralPath $Directory).Path
    $target = Join-Path $parent ("Extract-" + [guid]::NewGuid().ToString('N'))
    $dir = (New-Item -ItemType Directory -Path $target).FullName
    try {
        & $archive e $setup -r 'app-64.7z' 'uninstallerIcon.ico' 'Uninstall Minecraft Core.exe' "-o$dir" -aos -bso0
        if ($LASTEXITCODE) { throw "Could not extract $version" }
        & $archive x "$dir\app-64.7z" "-o$dir" -aos -bso0
        if ($LASTEXITCODE) { throw "Could not extract the $version application" }
        $payload = @(Get-ChildItem -LiteralPath $dir -Recurse -File | Where-Object Name -ne 'app-64.7z')
        if ($payload.Count -notin @(76,78)) { throw "Unexpected file count for $version" }
        foreach ($file in $payload) {
            $name = $file.FullName.Substring($dir.Length + 1).Replace('\','/')
            $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
            $row = $hash + [char]9 + $file.Length + [char]9 + $name
            if (!$files.ContainsKey($row)) { $files[$row] = @() }
            $files[$row] += $version
        }
    } finally {
        $actual = (Resolve-Path -LiteralPath $dir).Path
        if ($actual -ne $target -or (Split-Path $actual -Parent) -ne $parent -or
            (Get-Item -LiteralPath $actual -Force).LinkType -or
            (Get-ChildItem -LiteralPath $actual -Force -Recurse -Attributes ReparsePoint | Select-Object -First 1)) {
            throw 'Unexpected extraction directory. Nothing removed.'
        }
        Remove-Item -LiteralPath $actual -Recurse -Force
    }
}
$rows = foreach ($key in ($files.Keys | Sort-Object)) {
    ($files[$key] -join ',') + [char]9 + $key
}
[IO.File]::WriteAllText((Join-Path $PSScriptRoot '..\rust\windows\legacy-files.tsv'),
    ($rows -join [char]10) + [char]10, [Text.UTF8Encoding]::new($false))

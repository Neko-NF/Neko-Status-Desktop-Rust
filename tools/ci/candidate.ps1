#requires -Version 7.0
# Run after a clean, locked x64 MSVC release build and its runtime import check.
# Packaging is not acceptance. Never execute any input here.
param(
    [Parameter(Mandatory)][string]$BinDir,
    [Parameter(Mandatory)][string]$Resources,
    [Parameter(Mandatory)][string]$OutDir,
    [Parameter(Mandatory)][string]$Unpacked
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

function Get-PlainPath([string]$Path, [switch]$Directory, [switch]$Create) {
    $full = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path)
    $full = [IO.Path]::TrimEndingDirectorySeparator($full)
    for ($name = $full; $name; $name = [IO.Path]::GetDirectoryName($name)) {
        $item = Get-Item -LiteralPath $name -Force -ErrorAction SilentlyContinue
        if (!$item -and $Create) { continue }
        if (!$item -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Missing or linked candidate path.'
        }
        if ($name -ceq $full -and !$Directory) {
            if ($item -isnot [IO.FileInfo] -or !$item.Length) { throw 'Invalid package file.' }
        } elseif ($item -isnot [IO.DirectoryInfo]) { throw 'Invalid package directory.' }
    }
    if ($Create) {
        [void][IO.Directory]::CreateDirectory($full)
        if (Get-ChildItem -LiteralPath $full -Force) { throw 'Candidate directories must be empty.' }
    }
    $full
}
function Get-Digest([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

$source = Get-PlainPath "$PSScriptRoot/../../desktop" -Directory
$manifest = Get-PlainPath "$source/Cargo.toml"
[void](Get-PlainPath "$source/Cargo.lock")
$target = 'x86_64-pc-windows-msvc'
$raw = cargo metadata --manifest-path $manifest --format-version 1 --locked --offline --filter-platform $target
if ($LASTEXITCODE -ne 0) { throw 'Locked desktop metadata unavailable.' }
$metadata = $raw | ConvertFrom-Json -AsHashtable
$app = @($metadata.packages | Where-Object id -CEQ $metadata.resolve.root)
if ($app.Count -ne 1 -or $app[0].name -cne 'neko-desktop' -or
    $app[0].manifest_path -cne $manifest) { throw 'Unexpected Cargo package.' }
$tag = "v$($app[0].version)"
if ($tag.Length -gt 118 -or
    $tag -cnotmatch '^v(0|[1-9][0-9]*)(\.(0|[1-9][0-9]*)){2}(-(dev|alpha|beta|rc)\.[1-9][0-9]*)?$') {
    throw 'Unsupported desktop version.'
}
$internal = $tag -cmatch '-dev\.'
$bin = Get-PlainPath $BinDir -Directory
if ($bin -cne (Get-PlainPath "$($metadata.target_directory)/$target/release" -Directory)) {
    throw 'Use the original Cargo Windows release directory.'
}
$docs = Get-PlainPath $Resources -Directory
$files = [ordered]@{
    'neko-desktop.exe' = Get-PlainPath "$bin/neko-desktop.exe"
    'README.md' = Get-PlainPath "$docs/README.md"
    'THIRD-PARTY.txt' = Get-PlainPath "$docs/THIRD-PARTY.txt"
    'PulsoIcon-LICENSE.txt' = Get-PlainPath "$docs/PulsoIcon-LICENSE.txt"
    'NOTES.md' = Get-PlainPath "$source/NOTES.md"
    'DISTRIBUTION.txt' = Get-PlainPath "$source/DISTRIBUTION.txt"
}
$hashes = @{}
foreach ($name in $files.Keys) { $hashes[$name] = Get-Digest $files[$name] }
if ($hashes['README.md'] -ne (Get-Digest (Get-PlainPath "$source/README.md")) -or
    $hashes['PulsoIcon-LICENSE.txt'] -ne (Get-Digest (Get-PlainPath "$source/assets/icons/PulsoIcon-LICENSE.txt"))) {
    throw 'Staged documentation differs from source.'
}
foreach ($other in "$docs/neko-desktop.exe", "$($metadata.target_directory)/debug/neko-desktop.exe",
        "$($metadata.target_directory)/$target/debug/neko-desktop.exe") {
    if ((Test-Path -LiteralPath $other) -and (Get-Digest (Get-PlainPath $other)) -eq $hashes['neko-desktop.exe']) {
        throw 'Release binary matches a staged or debug executable.'
    }
}

# This pipeline has no signing keys. A signed build requires a separate check of
# the signing identity, certificate and release notes on the final bytes.
$stream = [IO.File]::OpenRead($files['neko-desktop.exe'])
try {
    $pe = [Reflection.PortableExecutable.PEReader]::new($stream)
    try {
        $h = $pe.PEHeaders
        if ($h.CoffHeader.Machine -ne [Reflection.PortableExecutable.Machine]::Amd64 -or $h.IsDll -or
            !($h.CoffHeader.Characteristics -band [Reflection.PortableExecutable.Characteristics]::ExecutableImage) -or
            $h.PEHeader.Magic -ne [Reflection.PortableExecutable.PEMagic]::PE32Plus -or
            $h.PEHeader.Subsystem -ne [Reflection.PortableExecutable.Subsystem]::WindowsGui -or
            $h.PEHeader.CertificateTableDirectory.Size -ne 0) {
            throw 'Expected an unsigned Windows x64 GUI executable.'
        }
    } finally { $pe.Dispose() }
} finally { $stream.Dispose() }

$utf8 = [Text.UTF8Encoding]::new($false, $true)
$blocked = @(
    '开发版|开发包|开发专用|开发验证|开发程序|仅供开发|仅限开发|禁止公开|不得公开|未完成分发验收'
    '未经公开分发审核|待核对|仍需独立核对|仍需向上游核对|发布前须核对|需另审|需回查上游'
    'Review upstream attribution before distribution|copyright notice not verified|-dev\.[0-9]+|DEVELOPMENT ONLY'
) -join '|'
foreach ($name in 'NOTES.md', 'DISTRIBUTION.txt', 'README.md', 'THIRD-PARTY.txt') {
    $text = $utf8.GetString([IO.File]::ReadAllBytes($files[$name]))
    if ([string]::IsNullOrWhiteSpace($text) -or $text.Contains([char]0)) { throw "Invalid text in $name." }
    if ($name -ceq 'NOTES.md' -and ($utf8.GetByteCount($text) -gt 60000 -or
        ($text -split '\r?\n', 2)[0] -cne "# Neko Desktop $tag" -or $text -notmatch '未签名')) {
        throw 'Check release notes version, length and unsigned status.'
    }
    if ($name -ceq 'THIRD-PARTY.txt' -and $text -cnotmatch '\ANeko Desktop / [^\r\n]+\r?\nCargo x86_64-pc-windows-msvc') {
        throw 'Expected desktop_notices.py Windows x64 output.'
    }
    if (!$internal -and $text -match $blocked) {
        throw "Development or unresolved distribution notice in $name."
    }
}

if (($files.Values | ForEach-Object { (Get-Item -LiteralPath $_).Length } | Measure-Object -Sum).Sum -ge 256MB) {
    throw 'Candidate exceeds the acceptance size limit.'
}
$out = Get-PlainPath $OutDir -Directory -Create
$clean = Get-PlainPath $Unpacked -Directory -Create
if ($out -eq $clean -or (Get-ChildItem -LiteralPath $out -Force)) { throw 'Use separate empty directories.' }
$zip = Join-Path $out 'Neko-Status-Desktop-Rust-windows-x64.zip'
$archive = [IO.Compression.ZipFile]::Open("$zip.partial", 'Create')
try {
    foreach ($name in $files.Keys) {
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $files[$name], $name)
    }
} finally { $archive.Dispose() }

$archive = [IO.Compression.ZipFile]::OpenRead("$zip.partial")
try {
    if ($archive.Entries.Count -ne $files.Count) { throw 'Unexpected archive layout.' }
    $index = 0
    foreach ($name in $files.Keys) {
        $entry = $archive.Entries[$index++]
        if ($entry.FullName -cne $name -or $entry.Length -ne (Get-Item -LiteralPath $files[$name]).Length) {
            throw "Unexpected entry for $name."
        }
        $dest = Join-Path $clean $name
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $dest, $false)
        if ((Get-Digest $dest) -ne $hashes[$name] -or (Get-Digest $files[$name]) -ne $hashes[$name]) {
            throw "Bytes differ for $name."
        }
    }
} finally { $archive.Dispose() }
[IO.File]::Copy("$clean/NOTES.md", "$out/NOTES.md", $false)
$tag | Out-File -LiteralPath "$out/VERSION" -Encoding ascii -NoClobber
if ((Get-Item -LiteralPath "$zip.partial").Length -ge 127MB -or
    @(Get-ChildItem -LiteralPath $clean -Force).Count -ne 6 -or
    @(Get-ChildItem -LiteralPath $out -Force).Count -ne 3 -or
    (Get-Digest "$out/NOTES.md") -ne $hashes['NOTES.md']) { throw 'Unexpected candidate output.' }
[IO.File]::Move("$zip.partial", $zip)
$zipSha256 = Get-Digest $zip
if ($env:GITHUB_OUTPUT) {
    "publishable=$((!$internal).ToString().ToLowerInvariant())" >> $env:GITHUB_OUTPUT
    if ($internal) { "zip_sha256=$zipSha256" >> $env:GITHUB_OUTPUT }
}
Write-Host "$tag unsigned. EXE SHA-256 $($hashes['neko-desktop.exe']). ZIP SHA-256 $zipSha256"
if ($internal) { Write-Host 'Development rehearsal only. Do not publish.' }

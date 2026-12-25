#requires -Version 7.0
<#
.SYNOPSIS
Package the unsigned GPUI release-profile build for development measurements.
.EXAMPLE
./tools/ci/desktop-release.ps1 -Exe desktop/target/release/neko-desktop.exe -Resources out/desktop -OutDir out/desktop-evaluation
.NOTES
The evaluation archive must never be promoted to a release candidate or a
public release. No publishing metadata or acceptance verdict is generated.
Use the verified unpacked/neko-desktop.exe for a separate synthetic soak.
#>
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$Resources,
    [Parameter(Mandatory)][string]$OutDir
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Get-RegularFile([string]$Path) {
    $file = Get-Item -LiteralPath $Path
    if ($file -isnot [IO.FileInfo] -or $file.Length -le 0 -or
        ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Evaluation inputs must be nonempty regular files.'
    }
    return $file
}

function Get-Digest([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

$binary = Get-RegularFile $Exe
if ($binary.Name -cne 'neko-desktop.exe' -or $binary.Directory.Name -cne 'release' -or
    ($binary.Directory.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Use the Cargo release output directly. Debug and staged EXEs are not evaluation inputs.'
}
# Check the PE rather than trusting an extension. The project does not sign
# these binaries. An embedded certificate needs a separate distribution review.
$stream = $binary.OpenRead()
try {
    $pe = [Reflection.PortableExecutable.PEReader]::new($stream)
    try {
        $headers = $pe.PEHeaders
        if ($headers.CoffHeader.Machine -ne [Reflection.PortableExecutable.Machine]::Amd64 -or
            $headers.IsDll -or $headers.PEHeader.Magic -ne [Reflection.PortableExecutable.PEMagic]::PE32Plus -or
            $headers.PEHeader.Subsystem -ne [Reflection.PortableExecutable.Subsystem]::WindowsGui -or
            $headers.PEHeader.CertificateTableDirectory.Size -ne 0) {
            throw 'Expected an unsigned Windows x64 GUI executable.'
        }
    } finally { $pe.Dispose() }
} finally { $stream.Dispose() }

# out/desktop also contains the debug EXE. Select each document by name.
$docs = Get-Item -LiteralPath $Resources
if ($docs -isnot [IO.DirectoryInfo] -or ($docs.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Expected a regular desktop resource directory.'
}
$files = [ordered]@{ 'neko-desktop.exe' = $binary }
foreach ($name in 'README.md', 'THIRD-PARTY.txt', 'PulsoIcon-LICENSE.txt') {
    $files[$name] = Get-RegularFile (Join-Path $docs.FullName $name)
}
$hashes = @{}
foreach ($name in $files.Keys) { $hashes[$name] = Get-Digest $files[$name].FullName }
$debug = Join-Path $docs.FullName 'neko-desktop.exe'
if ((Test-Path -LiteralPath $debug) -and
    (Get-Digest (Get-RegularFile $debug).FullName) -eq $hashes['neko-desktop.exe']) {
    throw 'The evaluation EXE matches the staged debug build.'
}
$source = (Resolve-Path -LiteralPath "$PSScriptRoot/../../desktop").Path
if ($hashes['README.md'] -ne (Get-Digest "$source/README.md") -or
    $hashes['PulsoIcon-LICENSE.txt'] -ne (Get-Digest "$source/assets/icons/PulsoIcon-LICENSE.txt")) {
    throw 'Desktop documentation or icon license differs from this checkout.'
}
$header = Get-Content -LiteralPath $files['THIRD-PARTY.txt'].FullName -TotalCount 2 -Encoding utf8
if ($header.Count -ne 2 -or $header[0] -cnotlike 'Neko Desktop / *' -or
    $header[1] -cnotlike 'Cargo x86_64-pc-windows-msvc*') {
    throw 'Expected the Windows x64 notices produced by desktop_notices.py.'
}

$root = (New-Item -ItemType Directory -Path $OutDir).FullName
$unpacked = (New-Item -ItemType Directory -Path (Join-Path $root 'unpacked')).FullName
$name = 'neko-desktop-evaluation-windows-x64.zip'
$zip = Join-Path $root $name
$archive = [IO.Compression.ZipFile]::Open("$zip.partial", 'Create')
try {
    foreach ($item in $files.GetEnumerator()) {
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $item.Value.FullName, $item.Key)
    }
} finally { $archive.Dispose() }

# Read the ZIP back into a new directory. Exact ordered names reject duplicates,
# unexpected paths and extra entries before any untrusted name can become a path.
$archive = [IO.Compression.ZipFile]::OpenRead("$zip.partial")
try {
    if ($archive.Entries.Count -ne $files.Count) { throw 'Unexpected evaluation ZIP layout.' }
    $index = 0
    foreach ($expected in $files.Keys) {
        $entry = $archive.Entries[$index++]
        if ($entry.FullName -cne $expected -or $entry.Length -ne $files[$expected].Length) {
            throw "Unexpected evaluation entry for $expected."
        }
        $destination = Join-Path $unpacked $expected
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $destination, $false)
        if ((Get-Digest $destination) -ne $hashes[$expected]) {
            throw "Extracted bytes do not match $expected."
        }
    }
} finally { $archive.Dispose() }
if (@(Get-ChildItem -LiteralPath $unpacked -Force).Count -ne $files.Count) {
    throw 'Unexpected files in the clean extraction.'
}
$digest = Get-Digest "$zip.partial"
"$digest  $name" | Out-File -LiteralPath "$zip.sha256" -Encoding ascii -NoClobber
[IO.File]::Move("$zip.partial", $zip)
Write-Host "Unsigned GPUI evaluation only. Do not promote to a candidate or release."
Write-Host "ZIP SHA-256 $digest"
Write-Host "Verified all four extracted files. EXE SHA-256 $($hashes['neko-desktop.exe'])"

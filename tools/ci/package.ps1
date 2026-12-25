param([Parameter(Mandatory)][string]$BinDir, [Parameter(Mandatory)][string]$OutDir)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = (Resolve-Path "$PSScriptRoot/../..").Path
$target = (Resolve-Path -LiteralPath $OutDir).Path
if (Get-ChildItem -LiteralPath $target -Force) { throw 'Output directory must be empty' }

$metadata = cargo metadata --manifest-path "$root/Cargo.toml" --offline --locked --no-deps --format-version 1 | ConvertFrom-Json
$app = @($metadata.packages | Where-Object name -eq 'neko-status')
if ($app.Count -ne 1 -or $app[0].version -cnotmatch '^\d+\.\d+\.\d+-dev\.\d+$') {
    throw 'Only local development packages are supported until licensing and distribution review'
}
$tag = "v$($app[0].version)"
$notes = Join-Path $root docs/NOTES.md
$entries = [ordered]@{
    'neko-status.exe' = Join-Path $BinDir neko-status.exe
    'NOTES.md' = $notes
    'THIRD-PARTY.txt' = Join-Path $root docs/THIRD-PARTY.txt
}
$bundle = Join-Path $target Neko-Status-Desktop-Rust-windows-x64.zip
$archive = [IO.Compression.ZipFile]::Open($bundle, 'Create')
try {
    foreach ($pair in $entries.GetEnumerator()) {
        $file = Get-Item -LiteralPath $pair.Value
        if ($file.PSIsContainer -or !$file.Length -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Unexpected package input $($pair.Key)"
        }
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $file.FullName, $pair.Key)
    }
} finally { $archive.Dispose() }
Copy-Item -LiteralPath $notes -Destination $target
Set-Content -LiteralPath (Join-Path $target VERSION) -Value $tag -Encoding ascii
$check = [IO.Compression.ZipFile]::OpenRead($bundle)
try {
    if ($check.Entries.Count -ne $entries.Count) { throw 'Wrong archive layout' }
    foreach ($entry in $check.Entries) {
        $stream = $entry.Open()
        try {
            $expected = Get-FileHash -LiteralPath $entries[$entry.FullName] -Algorithm SHA256
            if ((Get-FileHash -InputStream $stream -Algorithm SHA256).Hash -ne $expected.Hash) { throw 'Archive mismatch' }
        } finally { $stream.Dispose() }
    }
} finally { $check.Dispose() }
Get-FileHash -LiteralPath $bundle -Algorithm SHA256

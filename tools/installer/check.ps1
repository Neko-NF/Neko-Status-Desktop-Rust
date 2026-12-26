#requires -Version 7.4
param([Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{64}$')][string]$ZipSha256)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

if (!$IsWindows) { throw 'Use a Windows x64 MSVC build host.' }
$root = (Get-Item -LiteralPath "$PSScriptRoot/../..").FullName
$candidate = "$root/out/distribution"
$clean = "$root/out/clean"
$tag = [IO.File]::ReadAllText("$candidate/VERSION").TrimEnd([char[]]"`r`n")
if ($tag -cnotmatch '^v[0-9]+\.[0-9]+\.[0-9]+-dev\.[1-9][0-9]*$') {
    throw 'Only development rehearsals can build an internal installer.'
}
$manifest = "$PSScriptRoot/Cargo.toml"
$target = 'x86_64-pc-windows-msvc'
$build = @('--manifest-path', $manifest, '--workspace', '--target', $target,
    '--release', '--locked', '--target-dir', "$PSScriptRoot/target")
cargo test @build
cargo build @build
$bin = "$PSScriptRoot/target/$target/release"
& "$root/tools/ci/check-runtime.ps1" -Exe "$bin/neko_msi_guard.dll"
python -I "$PSScriptRoot/check_notices.py" "$clean/THIRD-PARTY.txt"

# Keep the unsigned MSI outside every upload path and never invoke it.
$out = (New-Item -ItemType Directory -Path "$root/out/installer").FullName
$paths = @($candidate, $clean, $ZipSha256, $out)
& "$bin/neko-msi.exe" pack-dev @paths
& "$bin/neko-msi.exe" verify-dev @paths

#requires -Version 7.0
# Isolated package fixtures. The placeholder only has PE headers and is never run.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$here = Join-Path ([IO.Path]::GetTempPath()) ("neko-package-" + [guid]::NewGuid())
$oldTarget = $env:CARGO_TARGET_DIR
$oldOutput = $env:GITHUB_OUTPUT
$src = "$here/desktop"
$docs = "$here/docs"
$bin = "$src/target/x86_64-pc-windows-msvc/release"
$scriptPath = "$here/tools/ci/candidate.ps1"
$exe = "$bin/neko-desktop.exe"

function Set-Version([string]$Version) {
    @"
[package]
name = "neko-desktop"
version = "$Version"
edition = "2024"
"@ | Set-Content -LiteralPath "$src/Cargo.toml" -Encoding utf8
    cargo generate-lockfile --offline --manifest-path "$src/Cargo.toml"
    if ($LASTEXITCODE -ne 0) { throw 'Cannot create fixture manifest.' }
    "# Neko Desktop v$Version`n`n未签名。" | Set-Content -LiteralPath "$src/NOTES.md" -Encoding utf8
}
function Invoke-Example([string]$Name, [string]$Expect, [string]$From = $bin) {
    $out = "$here/$Name"
    $env:GITHUB_OUTPUT = Join-Path $here ([guid]::NewGuid().ToString())
    try {
        & $scriptPath -BinDir $From -Resources $docs -OutDir $out -Unpacked "$out.clean"
    } catch {
        if ($Expect -eq 'reject' -and !(Test-Path -LiteralPath $env:GITHUB_OUTPUT)) { return }
        throw
    }
    $record = @(Get-Content -LiteralPath $env:GITHUB_OUTPUT)
    $expected = @("publishable=$Expect")
    if ($Expect -ceq 'false') {
        $zip = Join-Path $out 'Neko-Status-Desktop-Rust-windows-x64.zip'
        $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
        $expected += "zip_sha256=$hash"
    }
    if ($Expect -eq 'reject' -or $record.Count -ne $expected.Count -or
        ($record -join "`n") -cne ($expected -join "`n") -or
        @(Get-ChildItem -LiteralPath $out -Force).Count -ne 3 -or
        @(Get-ChildItem -LiteralPath "$out.clean" -Force).Count -ne 6 -or
        (Test-Path -LiteralPath "$out.clean/private")) { throw "Unexpected candidate result for $Name." }
}
try {
    $env:CARGO_TARGET_DIR = "$src/target"
    foreach ($d in $bin, "$src/assets/icons", "$src/src", "$here/tools/ci", $docs) {
        [void][IO.Directory]::CreateDirectory($d)
    }
    Copy-Item -LiteralPath "$PSScriptRoot/candidate.ps1" -Destination $scriptPath
    'fn main() {}' | Set-Content -LiteralPath "$src/src/main.rs"
    'client' | Set-Content -LiteralPath "$src/README.md"
    'terms' | Set-Content -LiteralPath "$src/DISTRIBUTION.txt"
    'icons' | Set-Content -LiteralPath "$src/assets/icons/PulsoIcon-LICENSE.txt"
    Copy-Item -LiteralPath "$src/README.md","$src/assets/icons/PulsoIcon-LICENSE.txt" -Destination $docs
    'ignored' | Set-Content -LiteralPath "$docs/private"
    $notice = "Neko Desktop / 第三方声明`nCargo x86_64-pc-windows-msvc"
    $notice | Set-Content -LiteralPath "$docs/THIRD-PARTY.txt"
    $bytes = [byte[]]::new(512)
    $bytes[0]=77; $bytes[1]=90; $bytes[60]=128; $bytes[128]=80; $bytes[129]=69
    $bytes[132]=100; $bytes[133]=134; $bytes[148]=240; $bytes[150]=34
    $bytes[152]=11; $bytes[153]=2; $bytes[213]=2; $bytes[220]=2; $bytes[260]=16
    [IO.File]::WriteAllBytes($exe, $bytes)
    Set-Version '0.3.0-dev.1'
    Invoke-Example rehearsal false
    if ((Get-Content "$here/rehearsal/VERSION") -cne 'v0.3.0-dev.1') { throw 'Wrong version.' }
    Invoke-Example rehearsal reject
    foreach ($name in 'alpha.1', 'beta.2', 'rc.3', 'stable') {
        Set-Version $(if ($name -eq 'stable') { '1.0.0' } else { "1.0.0-$name" })
        Invoke-Example $name true
    }
    Invoke-Example staged reject "$here/stable.clean"
    Copy-Item -LiteralPath $exe -Destination $docs
    Invoke-Example debug reject
    'differs' | Set-Content -LiteralPath "$docs/neko-desktop.exe"
    '仅供开发验证' | Add-Content -LiteralPath "$docs/THIRD-PARTY.txt"
    Invoke-Example notice reject
    $notice | Set-Content -LiteralPath "$docs/THIRD-PARTY.txt"
    '未完成分发验收' | Set-Content -LiteralPath "$src/DISTRIBUTION.txt"
    Invoke-Example license reject
    'terms' | Set-Content -LiteralPath "$src/DISTRIBUTION.txt"
    '# Neko Desktop v1.0.1 未签名' | Set-Content -LiteralPath "$src/NOTES.md"
    Invoke-Example mismatch reject
    Set-Version '1.0.0-rc.0'
    Invoke-Example badVersion reject
    Set-Version '1.0.0'
    if (!$IsWindows) {
        New-Item -ItemType SymbolicLink -Path "$here/linked" -Target $bin | Out-Null
        Invoke-Example linkedSource reject "$here/linked"
        New-Item -ItemType SymbolicLink -Path "$here/linkedOut" -Target "$here" | Out-Null
        Invoke-Example 'linkedOut/nested' reject
    }
    'invalid' | Set-Content -LiteralPath $exe
    Invoke-Example invalidPE reject
    Write-Host 'Candidate packaging fixtures passed.'
} finally {
    $env:GITHUB_OUTPUT = $oldOutput
    $env:CARGO_TARGET_DIR = $oldTarget
    if ([IO.Directory]::Exists($here)) { [IO.Directory]::Delete($here, $true) }
}

param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$vswhere = "${env:ProgramFiles(x86)}/Microsoft Visual Studio/Installer/vswhere.exe"
$tools = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -find 'VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe'
$dumpbin = $tools | Select-Object -First 1
if (!$dumpbin) { throw 'MSVC dumpbin not found' }
$report = & $dumpbin /nologo /dependents (Resolve-Path -LiteralPath $Exe).Path
$imports = @($report | ForEach-Object { $_.Trim() } | Where-Object { $_ -match '\.dll$' })
if ($imports -notcontains 'kernel32.dll') { throw 'Cannot verify dependency report' }
$imports
if ($imports -match '^(vcruntime|msvcp|concrt|msvcr[0-9]|vcomp|ucrtbase|api-ms-win-crt-)') {
  throw 'Unexpected dynamic C/C++ runtime dependency in the portable application'
}

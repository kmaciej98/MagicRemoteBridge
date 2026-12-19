# SPDX-License-Identifier: Apache-2.0

<#
.SYNOPSIS
    Builds dist\MagicRemoteBridge-Setup.exe from a clean checkout.
.PARAMETER Version
    The version of this build, three numbers such as 1.2.3. Without it the build is 0.0.0, a development build, which
    installs over any version and any version over it. The files in the repository always say 0.0.0.
.PARAMETER CopyTo
    Also copies the result to this folder.
#>
[CmdletBinding()]
param([string] $Version = '0.0.0', [string] $CopyTo)

Set-StrictMode -Version 3
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot

# Windows keeps each part in 16 bits, the TV wants three plain numbers. Leading zeros would make two spellings of one
# version.
if ($Version -notmatch '^(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})$' -or
    ($Version.Split('.') | Where-Object { [int] $_ -gt 65535 })) {
    throw "The version must be three numbers from 0 to 65535 without leading zeros, such as 1.2.3, not '$Version'."
}

# Stops at the first program that fails. PowerShell alone would go on.
function Invoke-Tool([string] $Folder, [string] $Program, [string[]] $Arguments) {
    Write-Host "> $Program $Arguments" -ForegroundColor Cyan
    Push-Location $Folder
    try {
        & $Program @Arguments
        if ($LASTEXITCODE -ne 0) { throw "$Program failed with exit code $LASTEXITCODE." }
    }
    finally { Pop-Location }
}

function Find-Tool([string] $Name, [string] $Hint) {
    $command = Get-Command $Name -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $command) { throw "$Name was not found. $Hint" }
    $command.Source
}

# rustup adds this to PATH, but windows that were open before do not know it.
$cargoFolder = Join-Path $env:USERPROFILE '.cargo\bin'
if (Test-Path $cargoFolder) { $env:PATH = "$env:PATH;$cargoFolder" }

$cargo = Find-Tool 'cargo.exe' 'Install Rust from https://rustup.rs.'
$node = Find-Tool 'node.exe' 'Install Node.js 22.18 or newer from https://nodejs.org.'
$npm = Find-Tool 'npm.cmd' 'Install Node.js 22.18 or newer from https://nodejs.org.'
$nodeVersion = & $node --version
if ([version] $nodeVersion.TrimStart('v') -lt [version] '22.18') { throw "Node.js 22.18 or newer is needed, this is $nodeVersion." }

foreach ($project in 'tv-app', 'app\ui') {
    $folder = Join-Path $root $project
    Invoke-Tool $folder $npm @('ci', '--no-audit', '--no-fund')
    Invoke-Tool $folder $npm @('run', 'build')
}
Invoke-Tool $root $node @('tools/licenses.mjs')
# Panic messages contain the paths of the source files. Those of this computer, with the user's name, stay here.
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$sysroot = (& (Find-Tool 'rustc.exe' 'Install Rust from https://rustup.rs.') --print sysroot).Trim()
$remap = @{ $root = 'MagicRemoteBridge'; $cargoHome = 'cargo'; $sysroot = 'rust' }
# TOML literal strings, so that backslashes need no escaping. Added to the flags of .cargo\config.toml, not instead.
$flags = ($remap.GetEnumerator() | ForEach-Object { "'--remap-path-prefix=$($_.Key)=$($_.Value)'" }) -join ', '
# The version reaches the build through the environment, so no file of the repository changes: MRB_VERSION for the program
# (crates/host/src/lib.rs) and TAURI_CONFIG for the version resource of the exe. Cargo rebuilds what depends on them when
# they change.
$saved = @{ MRB_VERSION = $env:MRB_VERSION; TAURI_CONFIG = $env:TAURI_CONFIG }
try {
    $env:MRB_VERSION = $Version
    $env:TAURI_CONFIG = '{"version":"' + $Version + '"}'
    Invoke-Tool $root $cargo @(
        'build', '--release', '--locked', '--package', 'magic-remote-bridge',
        '--target', 'x86_64-pc-windows-msvc', '--target-dir', (Join-Path $root 'target'),
        '--config', "target.x86_64-pc-windows-msvc.rustflags=[$flags]")
}
finally {
    $env:MRB_VERSION = $saved.MRB_VERSION
    $env:TAURI_CONFIG = $saved.TAURI_CONFIG
}

$built = Join-Path $root 'target\x86_64-pc-windows-msvc\release\MagicRemoteBridge.exe'
$info = (Get-Item $built).VersionInfo
if ($info.ProductVersion -ne $Version -or $info.FileVersion -ne $Version) {
    throw "The program says version $($info.ProductVersion) / $($info.FileVersion) instead of $Version."
}
$bytes = [IO.File]::ReadAllBytes($built)
$texts = [Text.Encoding]::GetEncoding(28591).GetString($bytes), [Text.Encoding]::Unicode.GetString($bytes)
$texts += [Text.Encoding]::Unicode.GetString($bytes, 1, $bytes.Length - 1)
foreach ($private in 'C:\Users\', 'C:/Users/', $env:USERPROFILE, $env:USERPROFILE.Replace('\', '/')) {
    foreach ($text in $texts) {
        if ($text.IndexOf($private, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
            throw "The program contains the path $private. It must not be published like this."
        }
    }
}

$dist = Join-Path $root 'dist'
$setup = Join-Path $dist 'MagicRemoteBridge-Setup.exe'
New-Item -ItemType Directory -Force $dist | Out-Null
Copy-Item $built $setup -Force
if ($CopyTo) {
    New-Item -ItemType Directory -Force $CopyTo | Out-Null
    Copy-Item $setup $CopyTo -Force
}

$file = Get-Item $setup
Write-Host ('{0}: version {1}, {2:N1} MB' -f $file.FullName, $file.VersionInfo.ProductVersion, ($file.Length / 1MB)) -ForegroundColor Green

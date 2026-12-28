# Builds the apps and the installer: dist\copyra-setup.exe
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
Push-Location $root
try {
    cargo build --release
    if ($LASTEXITCODE) { throw 'Building the apps failed.' }
    cargo build --release -p copyra-setup
    if ($LASTEXITCODE) { throw 'Building the installer failed.' }
    New-Item -ItemType Directory -Force dist | Out-Null
    Copy-Item target\release\copyra-setup.exe dist\ -Force
    Get-Item dist\copyra-setup.exe | Select-Object FullName, Length
}
finally { Pop-Location }

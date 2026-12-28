# Build Murmur from source on Windows, install it for the current user, and start it.
#
# Needs: Rust (https://rustup.rs), Node 18+ and Visual Studio 2022 Build Tools (C++ workload).
# Quick setup with winget:
#   winget install Rustlang.Rustup OpenJS.NodeJS.LTS
#   winget install Microsoft.VisualStudio.2022.BuildTools --override "--add Microsoft.VisualStudio.Workload.VCTools --includeRecommended --passive"
#
# Usage (PowerShell, from the repo root):  powershell -ExecutionPolicy Bypass -File scripts\install-windows.ps1
$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)

# $ErrorActionPreference doesn't stop on a failing program, only on a failing cmdlet: without these
# checks a failed build would go on to install an older installer left in src-tauri\target.
npm ci
if ($LASTEXITCODE -ne 0) { throw "npm ci failed." }
# The speech model isn't in the repo. Git's own bash runs the script (plain "bash" may be WSL's).
$gitBash = Join-Path $env:ProgramFiles "Git\bin\bash.exe"
if (-not (Test-Path $gitBash)) { throw "Install Git for Windows (winget install Git.Git): its bash downloads the speech model." }
& $gitBash scripts/fetch-model.sh
if ($LASTEXITCODE -ne 0) { throw "Couldn't download the speech model." }
# No update packages: signing them needs the release key, which only the release workflow has.
# (The override goes in a file because Windows PowerShell strips the quotes from inline JSON.)
$override = Join-Path $env:TEMP "murmur-local-build.json"
Set-Content -Path $override -Encoding ascii -Value '{"bundle":{"createUpdaterArtifacts":false}}'
# without these the cmake crate builds whisper.cpp unoptimised, about ten times slower
$env:CMAKE_C_FLAGS_RELEASE = "-MD -O2 -Ob2 -DNDEBUG -utf-8"
$env:CMAKE_CXX_FLAGS_RELEASE = "-MD -O2 -Ob2 -DNDEBUG -utf-8 -EHsc"
npx tauri build --bundles nsis --config $override
if ($LASTEXITCODE -ne 0) { throw "The build failed, so nothing was installed." }

$installer = Get-ChildItem "src-tauri\target\release\bundle\nsis\*-setup.exe" |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $installer) { throw "Installer not found under src-tauri\target\release\bundle\nsis" }

Get-Process murmur -ErrorAction SilentlyContinue | Stop-Process -Force
$setup = Start-Process $installer.FullName -ArgumentList "/S" -Wait -PassThru   # silent, per-user install
if ($setup.ExitCode -ne 0) { throw "The installer exited with code $($setup.ExitCode)." }

$exe = Join-Path $env:LOCALAPPDATA "Murmur\murmur.exe"
if (-not (Test-Path $exe)) { $exe = Join-Path $env:LOCALAPPDATA "Programs\Murmur\murmur.exe" }
Start-Process $exe
Write-Host "Murmur installed and running. Turn on Settings > Privacy & security > Speech > Online speech recognition, then tap Ctrl+Shift+Space, speak, and pause."

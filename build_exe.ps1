param(
    [switch]$Clean
)

$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

if ($Clean) {
    Remove-Item -Recurse -Force dist, ui\dist -ErrorAction SilentlyContinue
}

# Native tools write notices to stderr; Windows PowerShell 5.1 would stop on them, so they
# are judged by their exit code instead.
function Invoke-Native([string]$What, [scriptblock]$Command) {
    $saved = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { & $Command 2>&1 | ForEach-Object { "$_" } } finally { $ErrorActionPreference = $saved }
    if ($LASTEXITCODE -ne 0) { throw "$What failed with exit code $LASTEXITCODE" }
}

Invoke-Native 'npm ci' { npm ci }
# Builds the page (ui\dist) and the one exe that holds it; no installer.
Invoke-Native 'tauri build' { npx tauri build --no-bundle }

$manifest = Get-Content (Join-Path $PSScriptRoot 'manifest.json') -Raw | ConvertFrom-Json
$version = [string]$manifest.version
$dist = Join-Path $PSScriptRoot 'dist'
New-Item -ItemType Directory -Force $dist | Out-Null
$exePath = Join-Path $dist 'LmApiManager.exe'
Copy-Item (Join-Path $PSScriptRoot 'src-tauri\target\release\lm-api-manager.exe') $exePath -Force

# The exe and the manifest must name the same version (the updater compares the manifest).
# The exe has no console, so its output is read through a pipe (as Pal Engine does).
$info = New-Object System.Diagnostics.ProcessStartInfo $exePath, '--version'
$info.UseShellExecute = $false
$info.RedirectStandardOutput = $true
$probe = [System.Diagnostics.Process]::Start($info)
$exeVersion = $probe.StandardOutput.ReadToEnd().Trim()
$probe.WaitForExit()
if ($exeVersion -ne $version) { throw "Exe version $exeVersion does not match manifest.json version $version" }

Copy-Item (Join-Path $PSScriptRoot 'manifest.json') $dist -Force
Copy-Item (Join-Path $PSScriptRoot 'README.md') $dist -Force
Copy-Item (Join-Path $PSScriptRoot 'LICENSE') (Join-Path $dist 'LICENSE.txt') -Force

$zipPath = Join-Path $dist "LmApiManager-$version.zip"
if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
Push-Location $dist
try {
    Compress-Archive -Path @('LmApiManager.exe', 'manifest.json', 'README.md', 'LICENSE.txt') `
        -DestinationPath $zipPath -CompressionLevel Optimal
} finally {
    Pop-Location
}

$hash = (Get-FileHash $exePath -Algorithm SHA256).Hash.ToLower()
Write-Host ''
Write-Host 'Plugin zip:' $zipPath
Write-Host 'LmApiManager.exe SHA-256:' $hash

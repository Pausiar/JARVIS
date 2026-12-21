# Construye el instalador de J.A.R.V.I.S. (NSIS) en dist\JARVIS-Setup-<version>.exe
# Uso:  powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build-installer.ps1
param(
    [switch]$SkipBuild,
    [string]$Version = ""
)

$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

# Version del workspace (Cargo.toml)
if (-not $Version) {
    $cargoToml = Get-Content (Join-Path $root "Cargo.toml") -Raw
    if ($cargoToml -match '(?ms)\[workspace\.package\].*?^\s*version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "No se encontro la version en Cargo.toml"
    }
}
Write-Host "Version: $Version"

# 1. Compilar el ejecutable release
if (-not $SkipBuild) {
    Write-Host "Compilando jarvis (release)..."
    cargo build --release --bin jarvis
    if ($LASTEXITCODE -ne 0) { throw "cargo build fallo (codigo $LASTEXITCODE)" }
}

$exe = Join-Path $root "target\release\jarvis.exe"
if (-not (Test-Path $exe)) { throw "No existe $exe. Ejecute sin -SkipBuild." }

# 2. Localizar NSIS (instalado o descarga local en target\tools)
$makensis = $null
$cmd = Get-Command makensis.exe -ErrorAction SilentlyContinue
if ($cmd) { $makensis = $cmd.Source }
if (-not $makensis) {
    $candidates = @(
        "${env:ProgramFiles(x86)}\NSIS\makensis.exe",
        "$env:ProgramFiles\NSIS\makensis.exe",
        (Join-Path $root "target\tools\nsis-3.13\makensis.exe")
    )
    foreach ($c in $candidates) {
        if ($c -and (Test-Path $c)) { $makensis = $c; break }
    }
}
if (-not $makensis) {
    $toolsDir = Join-Path $root "target\tools"
    $zip = Join-Path $toolsDir "nsis-3.13.zip"
    New-Item -ItemType Directory -Force -Path $toolsDir | Out-Null
    $url = "https://downloads.sourceforge.net/project/nsis/NSIS%203/3.13/nsis-3.13.zip"
    Write-Host "Descargando NSIS 3.13..."
    Invoke-WebRequest -Uri $url -OutFile $zip -UseBasicParsing
    Expand-Archive -Path $zip -DestinationPath $toolsDir -Force
    Remove-Item $zip -Force
    $makensis = Join-Path $toolsDir "nsis-3.13\makensis.exe"
    if (-not (Test-Path $makensis)) { throw "No se pudo preparar NSIS en $toolsDir" }
}
Write-Host "NSIS: $makensis"

# 3. Generar el instalador
$dist = Join-Path $root "dist"
New-Item -ItemType Directory -Force -Path $dist | Out-Null
$nsi = Join-Path $root "installer\jarvis.nsi"
& $makensis "/DVERSION=$Version" "/DSRCDIR=$root" "/DOUTDIR=$dist" $nsi
if ($LASTEXITCODE -ne 0) { throw "makensis fallo (codigo $LASTEXITCODE)" }

$out = Join-Path $dist "JARVIS-Setup-$Version.exe"
if (-not (Test-Path $out)) { throw "No se genero el instalador: $out" }
$sizeMb = [math]::Round((Get-Item $out).Length / 1MB, 1)
$sha = (Get-FileHash $out -Algorithm SHA256).Hash
Write-Host ""
Write-Host "Instalador listo: $out ($sizeMb MB)"
Write-Host "SHA256: $sha"

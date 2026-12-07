# Compila Unic Center desde el código y deja el resultado en dist\.
# Solo hace falta si cambias el código: dist\ ya trae el .exe listo.
# Uso: powershell -ExecutionPolicy Bypass -File compilar.ps1

$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

# Rust (toolchain GNU) y el compilador MinGW (WinLibs). Se instalan con winget si faltan.
if (-not (Get-Command cargo -EA SilentlyContinue)) {
    winget install --id Rustlang.Rustup -e --accept-source-agreements --accept-package-agreements
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
}
rustup toolchain install stable-x86_64-pc-windows-gnu
rustup default stable-x86_64-pc-windows-gnu

$winlibs = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages" -Directory -Filter 'BrechtSanders.WinLibs*' -EA SilentlyContinue | Select-Object -First 1
if (-not $winlibs) {
    winget install --id BrechtSanders.WinLibs.POSIX.UCRT -e --accept-source-agreements --accept-package-agreements
    $winlibs = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages" -Directory -Filter 'BrechtSanders.WinLibs*' | Select-Object -First 1
}
$env:PATH = (Join-Path $winlibs.FullName 'mingw64\bin') + ";$env:PATH"

cargo build --release
if ($LASTEXITCODE -ne 0) { throw 'La compilación ha fallado' }
New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item 'target\release\teclado-rgb.exe' 'dist\Unic Center.exe' -Force
Write-Host 'Compilado: dist\Unic Center.exe. Ahora ejecuta instalar.ps1.' -ForegroundColor Green

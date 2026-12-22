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
# Solo se instala el toolchain; rust-toolchain.toml lo activa para este proyecto (no se cambia tu toolchain global).
rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal
if ($LASTEXITCODE -ne 0) { throw "No se pudo instalar el toolchain de Rust (stable-x86_64-pc-windows-gnu)" }

$winlibs = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages" -Directory -Filter 'BrechtSanders.WinLibs*' -EA SilentlyContinue | Select-Object -First 1
if (-not $winlibs) {
    winget install --id BrechtSanders.WinLibs.POSIX.UCRT -e --accept-source-agreements --accept-package-agreements
    $winlibs = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages" -Directory -Filter 'BrechtSanders.WinLibs*' | Select-Object -First 1
}
if (-not $winlibs) { throw "No se encontró WinLibs (compilador MinGW) tras instalarlo con winget. Instala BrechtSanders.WinLibs.POSIX.UCRT a mano y vuelve a ejecutar compilar.ps1." }
$env:PATH = (Join-Path $winlibs.FullName 'mingw64\bin') + ";$env:PATH"

# Que el .exe no incluya rutas con tu nombre de usuario (registro de cargo y carpeta del proyecto).
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
# (CARGO_ENCODED_RUSTFLAGS separa con el carácter 0x1F, así que admite rutas con espacios.)
$env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$cargoHome=cargo", "--remap-path-prefix=$PSScriptRoot=src-root" -join [char]0x1f

cargo build --release
if ($LASTEXITCODE -ne 0) { throw 'La compilación ha fallado' }
New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item 'target\release\teclado-rgb.exe' 'dist\Unic Center.exe' -Force
Write-Host 'Compilado: dist\Unic Center.exe. Ahora ejecuta instalar.ps1.' -ForegroundColor Green

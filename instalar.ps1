# Instala Unic Center en este PC (Gigabyte G5 KF / Clevo).
# Uso: clic derecho > "Ejecutar con PowerShell", o:  powershell -ExecutionPolicy Bypass -File instalar.ps1
# No hace falta ser administrador.

$ErrorActionPreference = 'Stop'
$repo = $PSScriptRoot
$dest = Join-Path $env:LOCALAPPDATA 'TecladoRGB'
$cfgDir = Join-Path $env:APPDATA 'TecladoRGB'

function Paso($t) { Write-Host "`n== $t" -ForegroundColor Cyan }
function Aviso($t) { Write-Host "   ! $t" -ForegroundColor Yellow }
function Bien($t) { Write-Host "   ok $t" -ForegroundColor Green }

Paso 'Comprobando el driver de Clevo'
$dev = Get-PnpDevice -PresentOnly -EA SilentlyContinue | Where-Object { $_.InstanceId -like 'ACPI\CLV0001\*' }
$svc = Get-Service CCDCHUService -EA SilentlyContinue
if ($dev) { Bien 'Driver "Acpi Bridge" instalado' } else {
    Aviso 'Falta el driver "Acpi Bridge" (sin él no van el teclado RGB, los ventiladores ni las teclas Fn).'
    Aviso 'Instálalo con Windows Update (actualizaciones opcionales > controladores) o desde la web de soporte de Gigabyte G5 KF.'
}
if ($svc) { Bien "Servicio DCHU: $($svc.Status)" } else { Aviso 'Falta el servicio CCDCHUService (viene con el mismo driver).' }

Paso 'Quitando la app de Clevo si ha vuelto'
# Si FnKey está instalado se queda las teclas Fn antes que Unic Center.
$clevo = Get-AppxPackage *FnhotkeysandOSD* -EA SilentlyContinue
if ($clevo) {
    Get-Process FnKey, CC40 -EA SilentlyContinue | Stop-Process -Force
    $clevo | Remove-AppxPackage
    Bien 'Desinstalada CLEVOCO.FnhotkeysandOSD'
} else { Bien 'No está instalada' }

Paso 'Copiando Unic Center'
Get-Process 'Unic Center' -EA SilentlyContinue | Stop-Process -Force
Start-Sleep -Seconds 1
New-Item -ItemType Directory -Force $dest | Out-Null
$exe = Join-Path $repo 'dist\Unic Center.exe'
if (-not (Test-Path $exe)) { throw "No encuentro $exe. Ejecuta antes compilar.ps1." }
Copy-Item $exe $dest -Force
Copy-Item (Join-Path $repo 'vendor\*.dll') $dest -Force
Bien "Instalado en $dest"

Paso 'Ajustes'
$cfg = Join-Path $cfgDir 'config.json'
$saved = Join-Path $repo 'config\config.json'
if (-not (Test-Path $cfg) -and (Test-Path $saved)) {
    New-Item -ItemType Directory -Force $cfgDir | Out-Null
    Copy-Item $saved $cfg
    Bien 'Restaurados tus ajustes guardados (color, ventiladores, batería...)'
} elseif (Test-Path $cfg) { Bien 'Ya había ajustes; no los toco' } else { Bien 'Se usarán los ajustes por defecto' }

Paso 'Arranque con Windows'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
Set-ItemProperty -Path $run -Name 'TecladoRGB' -Value ('"' + (Join-Path $dest 'Unic Center.exe') + '" --bg')
Bien 'Unic Center se abrirá al iniciar sesión'

Paso 'Abriendo Unic Center'
Start-Process (Join-Path $dest 'Unic Center.exe') -ArgumentList '--bg'
Start-Sleep -Seconds 2
Start-Process (Join-Path $dest 'Unic Center.exe')
Bien 'Listo'

Write-Host "`nPara ver los FPS: Métricas > Dar permiso, y después cerrar sesión y volver a entrar." -ForegroundColor Gray
Write-Host 'Pulsa Intro para salir.'
[void][Console]::ReadLine()

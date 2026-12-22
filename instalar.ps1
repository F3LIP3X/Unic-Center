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
$problemas = @()

# Antes de cerrar o quitar nada: comprobar que está todo lo que hay que copiar.
$exe = Join-Path $repo 'dist\Unic Center.exe'
if (-not (Test-Path $exe)) { throw "No encuentro $exe. Ejecuta antes compilar.ps1." }
if (-not (Test-Path (Join-Path $repo 'vendor\InsydeDCHU.dll'))) { throw 'Falta vendor\InsydeDCHU.dll. Descarga el repositorio completo.' }
$primeraVez = -not (Test-Path (Join-Path $dest 'Unic Center.exe'))

Paso 'Comprobando el driver de Clevo'
$dev = Get-PnpDevice -PresentOnly -EA SilentlyContinue | Where-Object { $_.InstanceId -like 'ACPI\CLV0001\*' }
$svc = Get-Service CCDCHUService -EA SilentlyContinue
if ($dev) { Bien 'Driver "Acpi Bridge" instalado' } else {
    $problemas += 'Falta el driver de Clevo (Acpi Bridge): el teclado RGB, los ventiladores y las teclas Fn no funcionarán hasta instalarlo.'
    Aviso 'Falta el driver "Acpi Bridge" (sin él no van el teclado RGB, los ventiladores ni las teclas Fn).'
    Aviso 'Instálalo con Windows Update (actualizaciones opcionales > controladores) o desde la web de soporte de Gigabyte G5 KF.'
}
if ($svc) { Bien "Servicio DCHU: $($svc.Status)" } else {
    Aviso 'Falta el servicio CCDCHUService (viene con el mismo driver).'
    $problemas += 'Falta el servicio CCDCHUService de Clevo (viene con el driver): sin él la app no puede controlar el hardware.'
}

Paso 'Quitando la app de Clevo si ha vuelto'
# Si FnKey está instalado se queda las teclas Fn antes que Unic Center.
$clevo = Get-AppxPackage *FnhotkeysandOSD* -EA SilentlyContinue
if ($clevo) {
    try {
        Get-Process FnKey, CC40 -EA SilentlyContinue | Stop-Process -Force
        $clevo | Remove-AppxPackage
        Bien 'Desinstalada CLEVOCO.FnhotkeysandOSD'
    } catch {
        $problemas += "No se pudo quitar la app de Clevo (se quedará las teclas Fn): $($_.Exception.Message)"
        Aviso 'No se pudo quitar. Desinstálala desde Configuración > Aplicaciones.'
    }
} else { Bien 'No está instalada' }

Paso 'Copiando Unic Center'
Aviso 'Si Unic Center está abierto, se cerrará ahora para poder reemplazarlo.'
Get-Process 'Unic Center' -EA SilentlyContinue | Stop-Process -Force
Start-Sleep -Seconds 1
New-Item -ItemType Directory -Force $dest | Out-Null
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
$yaEstaba = Get-ItemProperty -Path $run -Name 'TecladoRGB' -EA SilentlyContinue
if ($primeraVez -or $yaEstaba) {
    Set-ItemProperty -Path $run -Name 'TecladoRGB' -Value ('"' + (Join-Path $dest 'Unic Center.exe') + '" --bg')
    Bien 'Unic Center se abrirá al iniciar sesión'
} else { Bien 'Lo tenías desactivado; se queda así (se cambia en el panel)' }

Paso 'Abriendo Unic Center'
Start-Process (Join-Path $dest 'Unic Center.exe') -ArgumentList '--bg'
Start-Sleep -Seconds 2
Start-Process (Join-Path $dest 'Unic Center.exe')
if ($problemas.Count -eq 0) { Bien 'Listo' } else {
    Write-Host "`nInstalado, pero con avisos:" -ForegroundColor Yellow
    foreach ($p in $problemas) { Aviso $p }
    Aviso 'Resuélvelo y vuelve a ejecutar este script.'
}

Write-Host "`nPara ver los FPS: en Métricas pulsa Configurar (Métricas flotantes), marca FPS y pulsa Dar permiso; después cierra sesión y vuelve a entrar." -ForegroundColor Gray
Write-Host 'Pulsa Intro para salir.'
[void][Console]::ReadLine()

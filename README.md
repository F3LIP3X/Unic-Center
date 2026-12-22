# Unic Center 1.0 · F3LIP3X

App propia para el **Gigabyte G5 KF** (portátil Clevo) que sustituye a las apps de Clevo y Gigabyte:

- luz RGB del teclado: efectos, brillo y apagado por inactividad;
- ventiladores: automático, máximo y curva propia;
- modos de energía y límite de carga de la batería;
- pantalla: frecuencia, resolución, brillo y filtro cálido;
- controles: bloqueo de Fn y de Win, cámara, touchpad y modo avión;
- métricas con ventana flotante (CPU, GPU, FPS...);
- teclas Fn con avisos propios en pantalla.

## Instalar después de formatear

1. **Driver de Clevo.** Necesitas el dispositivo «Acpi Bridge» y el servicio `CCDCHUService`. Suelen llegar solos por Windows Update. Si no, búscalos en *Configuración > Windows Update > Opciones avanzadas > Actualizaciones opcionales > Controladores*, o en la web de soporte de Gigabyte para el G5 KF.
2. Descarga este repositorio.
3. Haz clic derecho en **`instalar.ps1`** y elige **Ejecutar con PowerShell**. El script:
   - comprueba el driver;
   - quita la app de Clevo (FnKey) si ha vuelto, porque se quedaría las teclas Fn;
   - copia el programa y las DLL a `%LOCALAPPDATA%\TecladoRGB`;
   - restaura tus ajustes;
   - activa el arranque con Windows y abre la app.
4. Para ver los FPS: en *Métricas* pulsa *Configurar* (ventana «Métricas flotantes»), marca *FPS* y pulsa *Dar permiso*; después cierra sesión y vuelve a entrar.

No necesitas compilar nada: `dist\Unic Center.exe` ya está listo.

## Compilar (solo si cambias el código)

Ejecuta `compilar.ps1`. Instala Rust (toolchain GNU) y MinGW con winget si faltan, compila y deja el `.exe` en `dist\`. Después ejecuta `instalar.ps1`.

## Qué hay en cada carpeta

| Carpeta | Contenido |
|---|---|
| `src/` | Código (Rust, egui) |
| `dist/` | Ejecutable listo para instalar |
| `vendor/` | `InsydeDCHU.dll` e `InsydeAirplanemodehid.dll`, las DLL de Clevo con las que la app habla con el portátil |
| `config/` | Copia de tus ajustes (`%APPDATA%\TecladoRGB\config.json`) |

Para guardar tus ajustes actuales antes de formatear, copia `%APPDATA%\TecladoRGB\config.json` encima de `config\config.json`.

> Las DLL de `vendor/` son propiedad de Clevo/Insyde; se incluyen solo para que la app funcione en este portátil.

<div align="center">

# Unic Center

**Un solo panel, ligero y en español, para el portátil Gigabyte G5 KF.**<br>
Luz del teclado, ventiladores, energía, batería, pantalla y métricas, sin las apps de Clevo ni de Gigabyte.

[![Descargar](https://img.shields.io/github/v/release/F3LIP3X/Unic-Center?label=Descargar&style=for-the-badge&color=00c853)](https://github.com/F3LIP3X/Unic-Center/releases/latest)
![Windows 11](https://img.shields.io/badge/Windows-11-0078d4?style=for-the-badge)
![Rust](https://img.shields.io/badge/Rust-egui-b7410e?style=for-the-badge)

<img src="docs/paseo.webp" width="860" alt="Recorrido por las páginas de Unic Center">

</div>

## Qué hace

| | |
|---|---|
| **Teclado** | 8 efectos de luz, color, velocidad, brillo y apagado por inactividad |
| **Ventiladores** | Automático, máximo o tu propia curva para procesador y gráfica |
| **Rendimiento** | 4 modos de energía, con lo que cambia en cada uno, y modo automático: rendimiento al abrir un juego y uso diario al cerrarlo, con aviso animado |
| **Batería** | Límite de carga para que dure más años |
| **Pantalla** | Frecuencia, resolución, brillo, filtro cálido y tema de Windows |
| **Controles** | Bloqueo de Win y de Fn, cámara, touchpad y modo avión |
| **Métricas** | CPU, gráficas, memoria, disco, red y FPS, también flotando sobre los juegos |

## Instalar

1. Descarga **`Unic-Center-Setup-1.0.0.exe`** desde [Releases](https://github.com/F3LIP3X/Unic-Center/releases/latest).
2. Ábrelo y sigue los pasos. No necesita permisos de administrador.
3. Unic Center queda en la bandeja, junto al reloj.

> [!NOTE]
> El instalador no está firmado, así que Windows puede mostrar «Windows protegió su PC». Para continuar, pulsa **Más información > Ejecutar de todas formas**.

> [!WARNING]
> Solo está probado en el **Gigabyte G5 KF**. Controla ventiladores y energía a través del firmware de Clevo: en otro modelo puede no funcionar o comportarse de otra manera.

**Hace falta el driver de Clevo** (dispositivo «Acpi Bridge» y servicio `CCDCHUService`). Suele llegar por Windows Update; si falta, el instalador avisa. Búscalo en *Windows Update > Opciones avanzadas > Actualizaciones opcionales > Controladores* o en la web de soporte de Gigabyte.

## Míralo por dentro

### Teclado

Los efectos se ven en el panel antes de enviarlos al teclado.

<img src="docs/efectos.webp" width="860" alt="Efectos del teclado: arcoíris, respirar, latido, destello, fuego y aurora">

### Ventiladores

Arrastra los puntos para dibujar la curva. A partir de 85 °C siempre van al 99 % o más, y al salir de la app vuelven a automático.

<img src="docs/ventiladores.png" width="860" alt="Página Ventiladores con la curva personalizada">

### Rendimiento y batería

| Rendimiento | Batería |
|---|---|
| <img src="docs/rendimiento.png" alt="Modos de energía"> | <img src="docs/bateria.png" alt="Límite de carga"> |

### Pantalla y controles

Si una resolución nueva no se ve bien, se deshace sola.

| Pantalla | Controles |
|---|---|
| <img src="docs/pantalla.png" alt="Frecuencia, resolución y brillo"> | <img src="docs/controles.png" alt="Interruptores de teclado y dispositivos"> |

### Métricas

| En el panel | Flotando sobre los juegos |
|---|---|
| <img src="docs/metricas.png" alt="Página Métricas"> | <img src="docs/metricas-flotantes.png" alt="Configuración de las métricas flotantes"> |

Para ver los **FPS**: *Métricas > Configurar*, marca *FPS*, pulsa *Dar permiso* y después cierra sesión y vuelve a entrar.

### Avisos de las teclas Fn

<img src="docs/avisos-fn.png" width="640" alt="Avisos de cámara, modo avión, luz del teclado, ventiladores, touchpad y Bloq Mayús">

> [!IMPORTANT]
> **En pruebas.** En algunos arranques las pulsaciones de las teclas Fn no llegan a la app y el aviso no sale. La 1.0.0 incluye un posible arreglo, todavía sin confirmar en el portátil.

## Preguntas rápidas

**¿Cómo la cierro del todo?** Clic derecho en el icono de la bandeja > *Salir*. Los ventiladores vuelven a automático.

**¿Dónde están mis ajustes?** En `%APPDATA%\TecladoRGB\config.json`. Se conservan al actualizar y al desinstalar.

**¿Choca con la app de Clevo?** Sí: FnKey se queda las teclas Fn. Si la tienes, el instalador ofrece quitarla.

<details>
<summary><b>Compilar desde el código</b></summary>

<br>

```powershell
powershell -ExecutionPolicy Bypass -File compilar.ps1   # deja el .exe en dist\
powershell -ExecutionPolicy Bypass -File instalar.ps1   # lo instala en este PC
```

`compilar.ps1` instala Rust (toolchain GNU) y MinGW con winget si faltan. `instalar.ps1` además quita FnKey si está y, si no tienes ajustes, copia los de `config\config.json`.

Para generar el instalador hace falta [Inno Setup 6](https://jrsoftware.org/isinfo.php): `ISCC.exe instalador\unic-center.iss`

| Carpeta | Contenido |
|---|---|
| `src/` | Código (Rust, egui) |
| `dist/` | Ejecutable ya compilado |
| `vendor/` | DLL de Clevo/Insyde con las que la app habla con el portátil |
| `config/` | Copia de ajustes que restaura `instalar.ps1` |
| `instalador/` | Script de Inno Setup |
| `docs/` | Imágenes de este README |

</details>

---

Hecho por **F3LIP3X**. Proyecto personal, sin relación con Gigabyte, Clevo ni Insyde. Las DLL de `vendor/` son propiedad de Clevo/Insyde y se incluyen solo para que la app funcione.

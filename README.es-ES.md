# WinShell-RS

[简体中文](README.md) | [English](README.en-US.md) | [日本語](README.ja-JP.md) | [한국어](README.ko-KR.md) | [Deutsch](README.de-DE.md) | [Français](README.fr-FR.md) | **Español** | [Русский](README.ru-RU.md) | [Português (Brasil)](README.pt-BR.md) | [Italiano](README.it-IT.md)

WinShell-RS es una reimplementación nativa del shell de Windows escrita principalmente en Rust. Para Windows 11, reimplementa el Explorador de archivos, el Administrador de tareas, el menú Inicio, el escritorio y la barra de tareas en Rust para reducir el uso de memoria, acelerar las operaciones de archivos y mantener una interfaz fiel a Windows 11.

## Características

- **Implementación nativa en Rust**: Win32/COM mediante windows-rs y renderizado GPUI para una experiencia ligera en Windows 11.
- **Alineado con Windows 11**: operaciones de archivos, menús contextuales, barra de tareas y menú Inicio siguen el diseño original.
- **Cambio fluido**: instalación y control por componentes; al desinstalar se restauran el shell, las asociaciones, el Administrador de tareas y los servicios.
- **Un ejecutable, varios modos**: `win-shell.exe` ofrece `host`, `files`, `taskmgr`, `start` e `island`.
- **Instalador por componentes**: elija componentes, se crea automáticamente un punto de restauración y se incluyen scripts de recuperación en un clic.
- **10 idiomas y fuentes nativas**: chino simplificado, English, 日本語, 한국어, Deutsch, Français, Español, Русский, Português (Brasil), Italiano; sigue la lista de idiomas de visualización de Windows y permite cambiarlo en Configuración; usa la fuente de interfaz activa de Windows y las fuentes de idioma instaladas, sin incluir archivos de fuentes.

## Componentes

- **Explorador de archivos (`win-shell files`)**: pestañas, barra de direcciones y búsqueda, carga/eliminación de archivos, menús contextuales, «Abrir con», arrastrar y soltar y Papelera de reciclaje.
- **Administrador de tareas (`win-shell taskmgr`)**: Procesos, Rendimiento, Historial de aplicaciones, Aplicaciones de inicio, Usuarios, Detalles, Servicios y Configuración.
- **Menú Inicio (`win-shell start`)**: aplicaciones ancladas, recomendados, todas las aplicaciones, búsqueda y cuenta/energía.
- **Escritorio y barra de tareas (`win-shell host`)**: iconos del escritorio, barra de tareas, área de notificación y notificaciones, configuración rápida, calendario, vistas previas y animaciones de minimizar/restaurar.
- **Dynamic Island (`win-shell island`)**: isla flotante en la parte superior con música, búsqueda, calendario, notas, estante de archivos, controles rápidos y resumen de procesos.
- **Instalador (`WinShell-Installer`)**: instalación/desinstalación por componentes, puntos de restauración automáticos y scripts de recuperación.

Diseñado para Windows 11; algunos componentes son compatibles con Windows 10.

## Descarga e instalación

Consulte [Releases](https://github.com/abandoer/WinShell-RS/releases/latest) para el instalador y las sumas de comprobación.

## Desarrollo

- Lenguaje: Rust (Win32/COM mediante windows-rs, GPUI), con algo de C y PowerShell.
- Idiomas de la interfaz: chino simplificado, English, 日本語, 한국어, Deutsch, Français, Español, Русский, Português (Brasil), Italiano. Sigue la lista de idiomas preferidos de Windows; se puede cambiar en Configuración > Hora e idioma > Idioma y región > Idioma de la aplicación y reiniciar WinShell.
- Fuentes: fuente de interfaz activa de Windows más fuentes de idioma instaladas; no se incluyen archivos de fuentes.
- Documentación: [简体中文](README.md) · [English](README.en-US.md) · [日本語](README.ja-JP.md) · [한국어](README.ko-KR.md) · [Deutsch](README.de-DE.md) · [Français](README.fr-FR.md) · [Español](README.es-ES.md) · [Русский](README.ru-RU.md) · [Português (Brasil)](README.pt-BR.md) · [Italiano](README.it-IT.md)。

## Licencia

Este proyecto usa la licencia MIT con la siguiente restricción: **Claude de Anthropic (incluidos Claude Code, Claude API, los modelos Claude y productos relacionados) no puede usar, copiar, modificar ni distribuir de ninguna forma el código fuente, la documentación ni los artefactos compilados de este proyecto.**

[`LICENSE`](LICENSE)

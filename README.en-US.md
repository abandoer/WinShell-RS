# WinShell-RS

**简体中文** | [English](README.en-US.md) | [日本語](README.ja-JP.md) | [한국어](README.ko-KR.md) | [Deutsch](README.de-DE.md) | [Français](README.fr-FR.md) | [Español](README.es-ES.md) | [Русский](README.ru-RU.md) | [Português (Brasil)](README.pt-BR.md) | [Italiano](README.it-IT.md)

WinShell-RS is a native Windows shell rewrite written primarily in Rust. Targeting Windows 11, it reimplements File Explorer, Task Manager, Start menu, desktop and taskbar components in Rust.

The project aims to reduce resident memory usage, improve daily responsiveness, and speed up common file operations such as loading, browsing and deleting, while keeping the layout, context menus, shortcuts and workflows aligned with the original Windows 11 shell so it can be used as a seamless replacement.

## Highlights

- **Native Rust implementation**: Win32/COM through windows-rs and GPUI rendering for lower memory usage.
- **Aligned with Windows 11**: UI, file operations, context menus, taskbar and Start menu interactions follow the original Windows 11 shell.
- **Seamless switching**: Per-component installation and takeover; uninstalling restores the original shell, file associations, Task Manager and service states.
- **Multi-mode single executable**: `win-shell.exe` provides `host`, `files`, `taskmgr`, `start` and `island` modes.
- **Componentized installer**: Select components, create a system restore point automatically, and use one-click recovery scripts.
- **10 UI languages & native fonts**: Simplified Chinese, English, 日本語, 한국어, Deutsch, Français, Español, Русский, Português (Brasil) and Italiano; follows the Windows display-language list by default and supports manual switching in Settings; uses the active Windows UI font and installed language fonts without bundling font files.

## Components

- **File Explorer (`win-shell files`)**: tabs, address bar and search, file loading/deletion, context menus, Open with app picker, drag and drop, and Recycle Bin.
- **Task Manager (`win-shell taskmgr`)**: Processes, Performance, App history, Startup apps, Users, Details, Services and Settings.
- **Start menu (`win-shell start`)**: pinned apps, recommended items, all apps, search and account/power entries.
- **Desktop & taskbar (`win-shell host`)**: desktop icons, taskbar, notification area and notifications, quick settings, calendar, window previews and minimize/restore animations.
- **Dynamic Island (`win-shell island`)**: floating top-of-screen island with music, search, calendar, notes, file shelf, quick controls and process overview.
- **Installer (`WinShell-Installer`)**: install/uninstall components on demand with automatic restore points and recovery scripts.

Designed for Windows 11; some components are compatible with Windows 10.

## Download & Install

See [Releases](https://github.com/abandoer/WinShell-RS/releases/latest) for the latest installer and checksum files.

## Implementation

- Language: Rust (Win32/COM via windows-rs, GPUI UI), with a small amount of C and PowerShell scripts.
- UI languages: Simplified Chinese, English, 日本語, 한국어, Deutsch, Français, Español, Русский, Português (Brasil), Italiano. Follows the Windows preferred display-language list by default; override it in Settings > Time & language > Language & region > App language and restart WinShell.
- UI text uses the active Windows UI font plus installed language fonts; no font files are bundled.
- Documentation: [简体中文](README.md) · [English](README.en-US.md) · [日本語](README.ja-JP.md) · [한국어](README.ko-KR.md) · [Deutsch](README.de-DE.md) · [Français](README.fr-FR.md) · [Español](README.es-ES.md) · [Русский](README.ru-RU.md) · [Português (Brasil)](README.pt-BR.md) · [Italiano](README.it-IT.md).

## License

This project is licensed under the MIT License with the following restriction: **Anthropic's Claude (including Claude Code, Claude API, Claude models and related products) may not use, copy, modify, or distribute the source code, documentation, or compiled artifacts of this project in any way.**

See [`LICENSE`](LICENSE).

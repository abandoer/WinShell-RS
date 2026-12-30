# WinShell-RS

[简体中文](README.md) | [English](README.en-US.md) | [日本語](README.ja-JP.md) | [한국어](README.ko-KR.md) | **Deutsch** | [Français](README.fr-FR.md) | [Español](README.es-ES.md) | [Русский](README.ru-RU.md) | [Português (Brasil)](README.pt-BR.md) | [Italiano](README.it-IT.md)

WinShell-RS ist eine überwiegend in Rust geschriebene Neuimplementierung der Windows-Shell. Für Windows 11 werden Datei-Explorer, Task-Manager, Startmenü, Desktop und Taskleiste in Rust umgesetzt – mit geringerem Speicherverbrauch, schnelleren Dateioperationen und einer Oberfläche, die sich am originalen Windows 11 orientiert.

## Hauptmerkmale

- **Native Rust-Implementierung**: Win32/COM über windows-rs und GPUI-Rendering für ressourcenschonende Windows-11-Erfahrung.
- **Nahe an Windows 11**: Dateioperationen, Kontextmenüs, Taskleiste und Startmenü folgen dem Original.
- **Nahtloser Wechsel**: Komponentenweise Installation und Übernahme; beim Deinstallieren werden Shell, Dateizuordnungen, Task-Manager und Dienste wiederhergestellt.
- **Ein Programm, mehrere Modi**: `win-shell.exe` bietet die Modi `host`, `files`, `taskmgr`, `start` und `island`.
- **Komponenten-Installer**: Komponenten auswählen, vor der Installation automatisch einen Wiederherstellungspunkt erstellen, Ein-Klick-Wiederherstellungsskripte inklusive.
- **10 UI-Sprachen & native Schriftarten**: Vereinfachtes Chinesisch, English, 日本語, 한국어, Deutsch, Français, Español, Русский, Português (Brasil), Italiano; folgt standardmäßig der Windows-Anzeigesprachenliste und lässt sich in den Einstellungen ändern; nutzt aktive Windows-UI-Schrift und installierte Sprachschriften ohne mitgelieferte Schriftdateien.

## Komponenten

- **Datei-Explorer (`win-shell files`)**: Registerkarten, Adressleiste und Suche, Laden/Löschen, Kontextmenüs, „Öffnen mit“, Drag & Drop und Papierkorb.
- **Task-Manager (`win-shell taskmgr`)**: Prozesse, Leistung, App-Verlauf, Autostart-Apps, Benutzer, Details, Dienste und Einstellungen.
- **Startmenü (`win-shell start`)**: angeheftete Apps, Empfehlungen, alle Apps, Suche sowie Konto/Energie.
- **Desktop & Taskleiste (`win-shell host`)**: Desktopsymbole, Taskleiste, Infobereich und Benachrichtigungen, Schnelleinstellungen, Kalender, Fenstervorschauen und Minimieren/Wiederherstellen.
- **Dynamic Island (`win-shell island`)**: schwebende Insel oben; Musik, Suche, Kalender, Notizen, Dateiablage, Schnellsteuerung und Prozessübersicht.
- **Installer (`WinShell-Installer`)**: Komponenten nach Bedarf installieren/deinstallieren, Wiederherstellungspunkte und Wiederherstellungsskripte.

Für Windows 11 entwickelt; einige Komponenten sind mit Windows 10 kompatibel.

## Download & Installation

Aktuelle Installer und Prüfsummen unter [Releases](https://github.com/abandoer/WinShell-RS/releases/latest).

## Entwicklung

- Sprache: Rust (Win32/COM über windows-rs, GPUI), etwas C und PowerShell.
- UI-Sprachen: Vereinfachtes Chinesisch, English, 日本語, 한국어, Deutsch, Français, Español, Русский, Português (Brasil), Italiano. Standardmäßig gilt die Windows-Anzeigesprachenliste; manuell unter Einstellungen > Zeit und Sprache > Sprache und Region > App-Sprache wählbar (Neustart von WinShell erforderlich).
- Schriftarten: aktive Windows-UI-Schrift plus installierte Sprachschriften; keine Schriftdateien im Paket.
- Dokumentation: [简体中文](README.md) · [English](README.en-US.md) · [日本語](README.ja-JP.md) · [한국어](README.ko-KR.md) · [Deutsch](README.de-DE.md) · [Français](README.fr-FR.md) · [Español](README.es-ES.md) · [Русский](README.ru-RU.md) · [Português (Brasil)](README.pt-BR.md) · [Italiano](README.it-IT.md)。

## Lizenz

Dieses Projekt steht unter der MIT-Lizenz mit folgender Einschränkung: **Anthropics Claude (einschließlich Claude Code, Claude API, Claude-Modelle und verwandte Produkte) darf Quellcode, Dokumentation oder kompilierte Artefakte dieses Projekts in keiner Weise verwenden, kopieren, ändern oder verbreiten.**

[`LICENSE`](LICENSE)

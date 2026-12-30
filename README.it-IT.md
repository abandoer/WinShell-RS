# WinShell-RS

[简体中文](README.md) | [English](README.en-US.md) | [日本語](README.ja-JP.md) | [한국어](README.ko-KR.md) | [Deutsch](README.de-DE.md) | [Français](README.fr-FR.md) | [Español](README.es-ES.md) | [Русский](README.ru-RU.md) | [Português (Brasil)](README.pt-BR.md) | **Italiano**

WinShell-RS è una riscrittura nativa della shell di Windows scritta principalmente in Rust. Rivolto a Windows 11, reimplementa Esplora file, Gestione attività, menu Start, desktop e barra delle applicazioni in Rust per ridurre la memoria residente, velocizzare le operazioni sui file e mantenere un’interfaccia fedele a Windows 11.

## Caratteristiche

- **Implementazione nativa in Rust**: Win32/COM tramite windows-rs e rendering GPUI per un’esperienza Windows 11 leggera.
- **Allineato a Windows 11**: operazioni sui file, menu contestuali, barra delle applicazioni e menu Start seguono l’originale.
- **Passaggio senza interruzioni**: installazione e presa in carico per componente; la disinstallazione ripristina shell, associazioni, Gestione attività e servizi.
- **Un eseguibile, più modalità**: `win-shell.exe` offre `host`, `files`, `taskmgr`, `start` e `island`.
- **Programma di installazione per componenti**: scegli i componenti, crea automaticamente un punto di ripristino e include script di ripristino con un clic.
- **10 lingue e font nativi**: cinese semplificato, English, 日本語, 한국어, Deutsch, Français, Español, Русский, Português (Brasil), Italiano; segue l’elenco delle lingue di visualizzazione di Windows e consente la scelta manuale nelle impostazioni; usa il font di interfaccia attivo di Windows e i font di lingua installati, senza includere file di font.

## Componenti

- **Esplora file (`win-shell files`)**: schede, barra degli indirizzi e ricerca, caricamento/eliminazione file, menu contestuali, «Apri con», trascinamento e Cestino.
- **Gestione attività (`win-shell taskmgr`)**: Processi, Prestazioni, Cronologia app, App di avvio, Utenti, Dettagli, Servizi e Impostazioni.
- **Menu Start (`win-shell start`)**: app aggiunte, elementi consigliati, tutte le app, ricerca e account/alimentazione.
- **Desktop e barra delle applicazioni (`win-shell host`)**: icone del desktop, barra delle applicazioni, area di notifica e notifiche, impostazioni rapide, calendario, anteprime finestre e animazioni riduci a icona/ripristina.
- **Dynamic Island (`win-shell island`)**: isola flottante in alto con musica, ricerca, calendario, note, scaffale file, controlli rapidi e panoramica processi.
- **Programma di installazione (`WinShell-Installer`)**: installazione/disinstallazione per componente, punti di ripristino automatici e script di ripristino.

Progettato per Windows 11; alcuni componenti sono compatibili con Windows 10.

## Download e installazione

Vedi [Releases](https://github.com/abandoer/WinShell-RS/releases/latest) per il programma di installazione e i checksum.

## Sviluppo

- Linguaggio: Rust (Win32/COM tramite windows-rs, GPUI), con un po’ di C e PowerShell.
- Lingue dell’interfaccia: cinese semplificato, English, 日本語, 한국어, Deutsch, Français, Español, Русский, Português (Brasil), Italiano. Segue per impostazione predefinita l’elenco delle lingue di visualizzazione di Windows; modifica in Impostazioni > Data e ora > Lingua e area > Lingua dell’app e riavvia WinShell.
- Font: font di interfaccia attivo di Windows più font di lingua installati; nessun file di font incluso.
- Documentazione: [简体中文](README.md) · [English](README.en-US.md) · [日本語](README.ja-JP.md) · [한국어](README.ko-KR.md) · [Deutsch](README.de-DE.md) · [Français](README.fr-FR.md) · [Español](README.es-ES.md) · [Русский](README.ru-RU.md) · [Português (Brasil)](README.pt-BR.md) · [Italiano](README.it-IT.md)。

## Licenza

Questo progetto è distribuito con licenza MIT e la seguente restrizione: **Claude di Anthropic (inclusi Claude Code, Claude API, modelli Claude e prodotti correlati) non può utilizzare, copiare, modificare o distribuire in alcun modo codice sorgente, documentazione o artefatti compilati di questo progetto.**

[`LICENSE`](LICENSE)

# WinShell-RS

[简体中文](README.md) | [English](README.en-US.md) | [日本語](README.ja-JP.md) | [한국어](README.ko-KR.md) | [Deutsch](README.de-DE.md) | **Français** | [Español](README.es-ES.md) | [Русский](README.ru-RU.md) | [Português (Brasil)](README.pt-BR.md) | [Italiano](README.it-IT.md)

WinShell-RS est une réécriture native du shell Windows, principalement écrite en Rust. Destiné à Windows 11, il réimplémente l’Explorateur de fichiers, le Gestionnaire des tâches, le menu Démarrer, le bureau et la barre des tâches en Rust pour réduire la mémoire résidente, accélérer les opérations de fichiers et conserver une interface proche de Windows 11.

## Points clés

- **Implémentation native en Rust** : Win32/COM via windows-rs et rendu GPUI pour une expérience Windows 11 légère.
- **Aligné sur Windows 11** : opérations de fichiers, menus contextuels, barre des tâches et menu Démarrer suivent l’original.
- **Bascule transparente** : installation et prise en charge par composant ; la désinstallation restaure le shell, les associations, le Gestionnaire des tâches et les services.
- **Un exécutable, plusieurs modes** : `win-shell.exe` propose `host`, `files`, `taskmgr`, `start` et `island`.
- **Programme d’installation par composants** : sélection des composants, création automatique d’un point de restauration et scripts de récupération en un clic.
- **10 langues et polices natives** : chinois simplifié, English, 日本語, 한국어, Deutsch, Français, Español, Русский, Português (Brasil), Italiano ; suit la liste des langues d’affichage Windows par défaut et permet un choix manuel dans les paramètres ; utilise la police d’interface Windows active et les polices de langue installées, sans embarquer de fichiers de police.

## Composants

- **Explorateur de fichiers (`win-shell files`)** : onglets, barre d’adresse et recherche, chargement/suppression, menus contextuels, « Ouvrir avec », glisser-déposer et Corbeille.
- **Gestionnaire des tâches (`win-shell taskmgr`)** : Processus, Performances, Historique des applications, Applications au démarrage, Utilisateurs, Détails, Services et Paramètres.
- **Menu Démarrer (`win-shell start`)** : applications épinglées, recommandations, toutes les applications, recherche et compte/alimentation.
- **Bureau et barre des tâches (`win-shell host`)** : icônes du bureau, barre des tâches, zone de notification et notifications, paramètres rapides, calendrier, aperçus de fenêtres et animations réduire/restaurer.
- **Dynamic Island (`win-shell island`)** : îlot flottant en haut de l’écran avec musique, recherche, calendrier, notes, étagère de fichiers, contrôles rapides et aperçu des processus.
- **Programme d’installation (`WinShell-Installer`)** : installation/désinstallation à la demande, points de restauration automatiques et scripts de récupération.

Conçu pour Windows 11 ; certains composants sont compatibles avec Windows 10.

## Téléchargement et installation

Voir [Releases](https://github.com/abandoer/WinShell-RS/releases/latest) pour le programme d’installation et les sommes de contrôle.

## Développement

- Langage : Rust (Win32/COM via windows-rs, GPUI), un peu de C et de PowerShell.
- Langues de l’interface : chinois simplifié, English, 日本語, 한국어, Deutsch, Français, Español, Русский, Português (Brasil), Italiano. Suit par défaut la liste des langues d’affichage Windows ; choix manuel dans Paramètres > Heure et langue > Langue et région > Langue de l’application, puis redémarrage de WinShell.
- Polices : police d’interface Windows active et polices de langue installées ; aucun fichier de police embarqué.
- Documentation : [简体中文](README.md) · [English](README.en-US.md) · [日本語](README.ja-JP.md) · [한국어](README.ko-KR.md) · [Deutsch](README.de-DE.md) · [Français](README.fr-FR.md) · [Español](README.es-ES.md) · [Русский](README.ru-RU.md) · [Português (Brasil)](README.pt-BR.md) · [Italiano](README.it-IT.md)。

## Licence

Ce projet est sous licence MIT avec la restriction suivante : **Claude d’Anthropic (y compris Claude Code, Claude API, les modèles Claude et produits associés) ne peut en aucun cas utiliser, copier, modifier ou distribuer le code source, la documentation ou les artefacts compilés de ce projet.**

[`LICENSE`](LICENSE)

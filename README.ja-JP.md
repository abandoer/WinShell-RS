# WinShell-RS

[简体中文](README.md) | [English](README.en-US.md) | **日本語** | [한국어](README.ko-KR.md) | [Deutsch](README.de-DE.md) | [Français](README.fr-FR.md) | [Español](README.es-ES.md) | [Русский](README.ru-RU.md) | [Português (Brasil)](README.pt-BR.md) | [Italiano](README.it-IT.md)

WinShell-RS は主に Rust で書かれた Windows ネイティブ シェルの書き換えプロジェクトです。Windows 11 を対象に、ファイル エクスプローラー、タスク マネージャー、スタート メニュー、デスクトップ、タスクバーなどを Rust で再実装します。常駐メモリを削減し、ファイルの読み込み・閲覧・削除を高速化しながら、レイアウトや右クリック メニュー、ショートカット、操作手順を従来の Windows 11 に合わせます。

## 主な特長

- **Rust ネイティブ実装**：windows-rs 経由の Win32/COM と GPUI 描画による軽量な Windows 11 デスクトップ体験。
- **Windows 11 との整合**：ファイル操作、右クリック メニュー、タスクバー、スタート メニューの操作感を従来版に合わせます。
- **シームレスな切り替え**：コンポーネント単位のインストールと引き継ぎに対応し、アンインストール時に元のシェルや関連付け、タスク マネージャー、サービス状態を復元します。
- **マルチモード単一実行ファイル**：`win-shell.exe` の `host`、`files`、`taskmgr`、`start`、`island` モードで各 UI を提供します。
- **コンポーネント インストーラー**：必要なコンポーネントを選択し、インストール前にシステムの復元ポイントを自動作成、ワンクリック復旧スクリプトも用意します。
- **10 言語とネイティブ フォント**：簡体字中国語、English、日本語、한국어、Deutsch、Français、Español、Русский、Português (Brasil)、Italiano。既定では Windows の表示言語リストに従い、設定で手動切り替えも可能です。Windows の現在の UI フォントとインストール済み言語フォントを使用し、フォント ファイルは同梱しません。

## コンポーネント

- **ファイル エクスプローラー（`win-shell files`）**：タブ、アドレス バーと検索、ファイルの読み込みと削除、右クリック メニュー、「アプリから開く」、ドラッグ アンド ドロップ、ごみ箱。
- **タスク マネージャー（`win-shell taskmgr`）**：プロセス、パフォーマンス、アプリの履歴、スタートアップ アプリ、ユーザー、詳細、サービス、設定。
- **スタート メニュー（`win-shell start`）**：ピン留めアプリ、おすすめ、すべてのアプリ、検索、アカウントと電源。
- **デスクトップとタスクバー（`win-shell host`）**：デスクトップ アイコン、タスクバー、通知領域と通知、クイック設定、カレンダー、ウィンドウ プレビュー、最小化/復元アニメーション。
- **ダイナミック アイランド（`win-shell island`）**：画面上部のフローティング アイランド。音楽、検索、カレンダー、メモ、ファイル シェルフ、クイック操作、プロセス概要。
- **インストーラー（`WinShell-Installer`）**：コンポーネントの選択インストール/アンインストール、復元ポイントの自動作成、復旧スクリプト。

Windows 11 向け。一部コンポーネントは Windows 10 に対応します。

## ダウンロードとインストール

最新のインストーラーとチェックサムは [Releases](https://github.com/abandoer/WinShell-RS/releases/latest) をご覧ください。

## 開発

- 言語：Rust（windows-rs 経由の Win32/COM、GPUI UI）、少量の C と PowerShell スクリプト。
- UI 言語：簡体字中国語、English、日本語、한국어、Deutsch、Français、Español、Русский、Português (Brasil)、Italiano。既定では Windows の優先表示言語リストに従い、[設定] > [時刻と言語] > [言語と地域] > [アプリの言語] で手動指定して WinShell を再起動すると反映されます。
- UI フォントは Windows の現在の UI フォントとインストール済み言語フォントを使用し、フォント ファイルは同梱しません。
- 多言語ドキュメント：[简体中文](README.md) · [English](README.en-US.md) · [日本語](README.ja-JP.md) · [한국어](README.ko-KR.md) · [Deutsch](README.de-DE.md) · [Français](README.fr-FR.md) · [Español](README.es-ES.md) · [Русский](README.ru-RU.md) · [Português (Brasil)](README.pt-BR.md) · [Italiano](README.it-IT.md)。

## ライセンス

本プロジェクトは MIT ライセンスに加え、次の制限を適用します：**Anthropic の Claude（Claude Code、Claude API、Claude モデルおよび関連製品を含む）は、本プロジェクトのソースコード、ドキュメント、ビルド成果物をいかなる方法でも使用、複製、変更、配布できません。**

[`LICENSE`](LICENSE)

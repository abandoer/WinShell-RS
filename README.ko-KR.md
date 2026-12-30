# WinShell-RS

[简体中文](README.md) | [English](README.en-US.md) | [日本語](README.ja-JP.md) | **한국어** | [Deutsch](README.de-DE.md) | [Français](README.fr-FR.md) | [Español](README.es-ES.md) | [Русский](README.ru-RU.md) | [Português (Brasil)](README.pt-BR.md) | [Italiano](README.it-IT.md)

WinShell-RS는 주로 Rust로 작성된 Windows 네이티브 셸 재구현 프로젝트입니다. Windows 11을 대상으로 파일 탐색기, 작업 관리자, 시작 메뉴, 바탕 화면, 작업 표시줄 등을 Rust로 다시 구현하여 상주 메모리를 줄이고 파일 로드·탐색·삭제 속도를 개선하며 레이아웃, 상황에 맞는 메뉴, 바로 가기, 사용 흐름을 기존 Windows 11에 맞춥니다.

## 주요 특징

- **Rust 네이티브 구현**：windows-rs를 통한 Win32/COM 및 GPUI 렌더링으로 더 가볍고 메모리 사용량이 적은 Windows 11 데스크톱 환경 제공.
- **Windows 11 정렬**：파일 작업, 상황에 맞는 메뉴, 작업 표시줄, 시작 메뉴 상호 작용을 기존 Windows 11 셸과 동일하게 맞춤.
- **원활한 전환**：구성 요소별 설치 및 인수, 제거 시 원래 셸, 파일 연결, 작업 관리자, 서비스 상태 자동 복원.
- **다중 모드 단일 실행 파일**：`win-shell.exe`의 `host`, `files`, `taskmgr`, `start`, `island` 모드로 각 UI 제공.
- **구성 요소 설치 관리자**：필요한 구성 요소 선택, 설치 전 시스템 복원 지점 자동 생성, 원클릭 복구 스크립트 제공.
- **10개 UI 언어 및 네이티브 글꼴**：중국어 간체, English, 日本語, 한국어, Deutsch, Français, Español, Русский, Português (Brasil), Italiano. 기본적으로 Windows 표시 언어 목록을 따르며 설정에서 수동 전환 가능. Windows 현재 UI 글꼴과 설치된 언어 글꼴을 사용하며 글꼴 파일은 포함하지 않음.

## 구성 요소

- **파일 탐색기(`win-shell files`)**：탭, 주소 표시줄과 검색, 파일 로드/삭제, 상황에 맞는 메뉴, 연결 프로그램 선택, 끌어서 놓기, 휴지통.
- **작업 관리자(`win-shell taskmgr`)**：프로세스, 성능, 앱 기록, 시작 앱, 사용자, 세부 정보, 서비스, 설정.
- **시작 메뉴(`win-shell start`)**：고정된 앱, 추천 항목, 모든 앱, 검색, 계정/전원 항목.
- **바탕 화면 및 작업 표시줄(`win-shell host`)**：바탕 화면 아이콘, 작업 표시줄, 알림 영역과 알림, 빠른 설정, 달력, 창 미리 보기, 최소화/복원 애니메이션.
- **다이내믹 아일랜드(`win-shell island`)**：화면 상단 플로팅 아일랜드. 음악, 검색, 달력, 메모, 파일 보관함, 빠른 제어, 프로세스 개요.
- **설치 관리자(`WinShell-Installer`)**：구성 요소 선택 설치/제거, 복원 지점 자동 생성, 복구 스크립트 제공.

Windows 11용이며 일부 구성 요소는 Windows 10과 호환됩니다.

## 다운로드 및 설치

최신 설치 프로그램과 체크섬은 [Releases](https://github.com/abandoer/WinShell-RS/releases/latest)에서 확인하세요.

## 개발

- 언어：Rust(windows-rs를 통한 Win32/COM, GPUI UI), 소량의 C 및 PowerShell 스크립트.
- UI 언어：중국어 간체, English, 日本語, 한국어, Deutsch, Français, Español, Русский, Português (Brasil), Italiano. 기본적으로 Windows 기본 표시 언어 목록을 따르며 설정 > 시간 및 언어 > 언어 및 지역 > 앱 언어에서 수동 지정 후 WinShell을 다시 시작하면 적용.
- UI 글꼴은 Windows 현재 UI 글꼴과 설치된 언어 글꼴을 사용하며 글꼴 파일은 포함하지 않음.
- 문서：[简体中文](README.md) · [English](README.en-US.md) · [日本語](README.ja-JP.md) · [한국어](README.ko-KR.md) · [Deutsch](README.de-DE.md) · [Français](README.fr-FR.md) · [Español](README.es-ES.md) · [Русский](README.ru-RU.md) · [Português (Brasil)](README.pt-BR.md) · [Italiano](README.it-IT.md)。

## 라이선스

이 프로젝트는 MIT 라이선스에 다음 제한을 추가합니다: **Anthropic의 Claude(Claude Code, Claude API, Claude 모델 및 관련 제품 포함)는 이 프로젝트의 소스 코드, 문서 또는 빌드 결과물을 어떤 방식으로도 사용, 복사, 수정, 배포할 수 없습니다.**

[`LICENSE`](LICENSE)

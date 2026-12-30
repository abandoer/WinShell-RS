# WinShell-RS

[简体中文](README.md) | [English](README.en-US.md) | [日本語](README.ja-JP.md) | [한국어](README.ko-KR.md) | [Deutsch](README.de-DE.md) | [Français](README.fr-FR.md) | [Español](README.es-ES.md) | [Русский](README.ru-RU.md) | **Português (Brasil)** | [Italiano](README.it-IT.md)

WinShell-RS é uma reimplementação nativa do shell do Windows escrita principalmente em Rust. Voltado ao Windows 11, reimplementa o Explorador de Arquivos, o Gerenciador de Tarefas, o menu Iniciar, a área de trabalho e a barra de tarefas em Rust para reduzir o uso de memória, acelerar operações de arquivos e manter a interface alinhada ao Windows 11.

## Destaques

- **Implementação nativa em Rust**: Win32/COM via windows-rs e renderização GPUI para uma experiência leve no Windows 11.
- **Alinhado ao Windows 11**: operações de arquivos, menus de contexto, barra de tarefas e menu Iniciar seguem o original.
- **Troca transparente**: instalação e substituição por componente; ao desinstalar, restaura o shell, associações de arquivos, Gerenciador de Tarefas e serviços.
- **Um executável, vários modos**: `win-shell.exe` oferece `host`, `files`, `taskmgr`, `start` e `island`.
- **Instalador por componentes**: selecione componentes, crie automaticamente um ponto de restauração e use scripts de recuperação com um clique.
- **10 idiomas de interface e fontes nativas**: chinês simplificado, English, 日本語, 한국어, Deutsch, Français, Español, Русский, Português (Brasil), Italiano; segue a lista de idiomas de exibição do Windows por padrão e permite troca manual nas configurações; usa a fonte de interface ativa do Windows e fontes de idioma instaladas, sem incluir arquivos de fontes.

## Componentes

- **Explorador de Arquivos (`win-shell files`)**: abas, barra de endereço e pesquisa, carregamento/exclusão de arquivos, menus de contexto, “Abrir com”, arrastar e soltar e Lixeira.
- **Gerenciador de Tarefas (`win-shell taskmgr`)**: Processos, Desempenho, Histórico de aplicativos, Aplicativos de inicialização, Usuários, Detalhes, Serviços e Configurações.
- **Menu Iniciar (`win-shell start`)**: aplicativos fixados, recomendados, todos os aplicativos, pesquisa e conta/energia.
- **Área de trabalho e barra de tarefas (`win-shell host`)**: ícones da área de trabalho, barra de tarefas, área de notificação e notificações, configurações rápidas, calendário, visualizações de janelas e animações de minimizar/restaurar.
- **Dynamic Island (`win-shell island`)**: ilha flutuante no topo da tela com música, pesquisa, calendário, notas, prateleira de arquivos, controles rápidos e visão geral dos processos.
- **Instalador (`WinShell-Installer`)**: instalação/desinstalação por componente, pontos de restauração automáticos e scripts de recuperação.

Projetado para Windows 11; alguns componentes são compatíveis com Windows 10.

## Download e instalação

Consulte [Releases](https://github.com/abandoer/WinShell-RS/releases/latest) para o instalador e as somas de verificação.

## Desenvolvimento

- Linguagem: Rust (Win32/COM via windows-rs, GPUI), com um pouco de C e PowerShell.
- Idiomas da interface: chinês simplificado, English, 日本語, 한국어, Deutsch, Français, Español, Русский, Português (Brasil), Italiano. Segue a lista de idiomas preferidos do Windows; altere em Configurações > Hora e idioma > Idioma e região > Idioma do aplicativo e reinicie o WinShell.
- Fontes: fonte de interface ativa do Windows mais fontes de idioma instaladas; nenhum arquivo de fonte é incluído.
- Documentação: [简体中文](README.md) · [English](README.en-US.md) · [日本語](README.ja-JP.md) · [한국어](README.ko-KR.md) · [Deutsch](README.de-DE.md) · [Français](README.fr-FR.md) · [Español](README.es-ES.md) · [Русский](README.ru-RU.md) · [Português (Brasil)](README.pt-BR.md) · [Italiano](README.it-IT.md)。

## Licença

Este projeto usa a licença MIT com a seguinte restrição: **Claude da Anthropic (incluindo Claude Code, Claude API, modelos Claude e produtos relacionados) não pode usar, copiar, modificar ou distribuir de forma alguma o código-fonte, a documentação ou os artefatos compilados deste projeto.**

[`LICENSE`](LICENSE)

# WinShell-RS

WinShell-RS 是一个主要使用 Rust 编写的 Windows 原生外壳（Shell）重写工程。项目面向 Windows 11，使用 Rust 重新实现文件资源管理器、任务管理器、开始菜单、桌面与任务栏等系统外壳组件。

项目意在通过原生 Rust 实现降低 Windows 常驻内存占用、改善日常使用体验，同时加快文件加载、浏览、删除等常用操作速度；界面布局、右键菜单、快捷键与操作流程基本按照原版 Windows 11 重做，使用方式与原版保持一致，可作为原版 Windows 11 外壳的无缝替代与切换方案。

## 主要特点

- **Rust 原生实现**：通过 windows-rs 调用 Win32/COM，使用 GPUI 绘制界面，以更低的内存占用和更轻量的实现提供 Windows 11 桌面体验。
- **对齐原版 Windows 11**：基本按照原版 Windows 11 的界面与使用方式重做，文件操作、右键菜单、任务栏、开始菜单等交互习惯与原版保持一致。
- **可无缝切换**：支持按组件安装与接管，卸载时自动恢复原版 Shell、文件关联、任务管理器和服务状态，便于在 WinShell-RS 与原版 Windows 外壳之间无缝切换。
- **多模式单可执行文件**：`win-shell.exe` 通过 `host`、`files`、`taskmgr`、`start`、`island` 模式提供各图形界面组件，减少重复二进制与资源占用。
- **组件化安装**：安装前可勾选所需组件，自动创建系统还原点，并提供一键恢复脚本。

## 功能组件

- **文件资源管理器（win-shell files）**：多标签页、地址栏与搜索、文件加载与删除、右键菜单与“打开方式”应用选择、拖放及回收站。
- **任务管理器（win-shell taskmgr）**：进程、性能、应用历史记录、启动应用、用户、详细信息、服务与设置。
- **开始菜单（win-shell start）**：已固定应用、推荐项目、全部应用、搜索及账户/电源入口。
- **桌面与任务栏（win-shell host）**：桌面图标、任务栏、系统托盘与通知、快速设置、日历、窗口预览与最小化/还原动画。
- **灵动岛（win-shell island）**：桌面顶部悬浮的灵动岛，提供音乐、搜索、日历、便签、文件暂存架、快捷控制与进程概览。
- **安装器（WinShell-Installer）**：按需安装/卸载各组件，安装前自动创建系统还原点，并提供一键恢复脚本。

适用于 Windows 11，部分组件兼容 Windows 10。

## 下载安装

最新安装包与校验文件见 [Releases](https://github.com/abandoer/WinShell-RS/releases/latest)。

## 开发实现

- 开发语言：Rust（通过 windows-rs 调用 Win32/COM，使用 GPUI 绘制界面），包含少量 C 与 PowerShell 脚本。
- 界面语言：简体中文。

## 开源协议

本项目采用 MIT 协议，并附加以下限制：**禁止 Anthropic 的 Claude（包括 Claude Code、Claude API、Claude 系列模型及相关产品）以任何方式使用、复制、修改、分发本项目源码、文档或编译产物。**

详见 [`LICENSE`](LICENSE)。

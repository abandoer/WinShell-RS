# WinShell-RS

WinShell-RS 是一个使用 Rust 编写的 Windows 原生外壳（Shell）组件重写项目，在 Windows 11 上提供一套可替换 Windows 默认外壳的原生组件，交互与视觉对齐 Windows 11 原版。

## 作用介绍

项目以可选组件的形式提供以下能力：

- **任务管理器（win-taskmgr）**：进程、性能、应用历史记录、启动应用、用户、详细信息、服务与设置。
- **文件资源管理器（win-files）**：多标签页、地址栏与搜索、文件操作、右键菜单、拖放与回收站。
- **开始菜单（win-start）**：已固定应用、推荐项目、全部应用、搜索及账户/电源入口。
- **桌面与任务栏（win-shell-host）**：桌面图标、任务栏、系统托盘与通知、快速设置、日历、窗口预览与最小化/还原动画。
- **灵动岛（win-island）**：桌面顶部悬浮的灵动岛，提供音乐、搜索、日历、便签、文件暂存架、快捷控制与进程概览。
- **安装器（WinShell-Installer）**：按需安装/卸载各组件，安装前自动创建系统还原点，并提供一键恢复脚本。

适用于 Windows 11，部分组件兼容 Windows 10。

## 下载安装

最新安装包与校验文件见 [Releases](https://github.com/abandoer/WinShell-RS/releases/latest)。

## 使用语言

- 开发语言：Rust（通过 windows-rs 调用 Win32/COM，使用 GPUI 绘制界面），包含少量 C 与 PowerShell 脚本。
- 界面语言：简体中文。

## 开源协议

本项目采用 MIT 协议，并附加以下限制：**禁止 Anthropic 的 Claude（包括 Claude Code、Claude API、Claude 系列模型及相关产品）以任何方式使用、复制、修改、分发本项目源码、文档或编译产物。**

详见 [`LICENSE`](LICENSE)。

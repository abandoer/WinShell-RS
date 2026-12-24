# 调研记录（Clean-room 依据）

> 规则：这里只记录参考项目的来源 URL 与“我们学到的思路/结论”，**不复制任何参考项目的代码或资源**。所有实现须独立编写。

| 日期 | 来源 | 类型 | 提取的思路/结论 | 是否引入依赖 |
|---|---|---|---|---|
| 2026-12-16 | https://github.com/Lemxy/WinRust | 开源项目（MIT/Apache-2.0） | Rust 原生 Win32 全套 shell 替代的组件划分：topbar+reshell（任务栏/开始菜单/热键）、rust-explorer（多标签文件管理器、可选替换 Explorer shell）、rtaskmgr-win32（IFEO 重定向 taskmgr.exe）、rust-search（NTFS MFT 全盘搜索）；单个安装器、保存原值、可逆卸载；自带复制引擎与 ZIP/7z；安全回退设计 | 否（只读思路） |
| 2026-12-16 | https://github.com/Ray-lea/Argus | 开源项目（AGPL-3.0） | 任务管理器架构：`core` 采集/领域模型、`app` 用例编排与调度、`view-logic` 纯界面逻辑、GPUI 视图分层；标准权限 UI + 可选特权服务分离；IFEO 接管 taskmgr.exe 与 Ctrl+Shift+Esc；Mica + 跟随系统主题；D3D11 + DirectComposition 合成 | 否 |
| 2026-12-16 | https://dev.to/textic_c6c7b8f5eff1141d20/building-a-cross-platform-windows-linux-file-explorer-in-rust-and-gpui-h8f | 开源项目（MIT） | TExplorer 的 crate 分层：platform（DWM backdrops、OLE 拖放、COM 缩略图、Restart Manager、WNet SMB、HKCU 默认 explorer）、mft（原始 `$MFT` 解析 + USN Journal 增量 + 命名管道 IPC）、disk（arena 树 + treemap） | 否 |
| 2026-12-16 | https://mtucciarone.github.io/EdenExplorer/ | 开源项目（MIT） | Rust + egui 文件管理器原型路径；Windows Shell 右键菜单通过注册表集成；标签页/搜索/拖放/便携设备清单 | 否 |
| 2026-12-16 | https://lain-lab.com/posts/rust-04-ddlauncher-start-menu-launcher/ | 开源项目 | DDlauncher：Rust + Tauri v2 的独立开始菜单应用，不注入 Explorer；全局热键、托盘、开机启动、固定磁贴布局 | 否 |
| 2026-12-16 | https://alternativeto.net/software/bevel95/about/ | 开源项目（GPL-3.0） | Bevel95：覆盖式 shell 的安全范式——不 patch Explorer、不替换系统文件、不注入；只隐藏系统任务栏；Ctrl+Win+T 立即恢复 | 否 |
| 2026-12-16 | https://crates.io/crates/window-vibrancy/0.7.1 | Rust crate（Apache-2.0/MIT） | `apply_mica/apply_tabbed/apply_acrylic/apply_blur`；Acrylic 在 Win10 1903+/Win11 22000 上拖动缩放性能差；Mica 仅 Win11 | 否（自写 `win-dwm`） |
| 2026-12-16 | https://gpui-kit.com/zh-CN/ | Rust UI 框架（Apache-2.0） | GPUI Kit：GPU 绘制、虚拟化 DataTable/VirtualList、Dock/Tab、AccessKit、120Hz；Argus 与 TExplorer 使用 | 是（1.0.0） |
| 2026-12-16 | https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwm_systembackdrop_type | 微软官方文档 | `DWMWA_SYSTEMBACKDROP_TYPE`（Win11 22621+）：`DWMSBT_MAINWINDOW`=Mica、`DWMSBT_TRANSIENTWINDOW`=Desktop Acrylic、`DWMSBT_TABBEDWINDOW`=Mica Alt、`DWMSBT_NONE` | 文档 |
| 2026-12-16 | https://learn.microsoft.com/zh-cn/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute | 微软官方文档 | `DWMWA_USE_IMMERSIVE_DARK_MODE`(20)、`DWMWA_WINDOW_CORNER_PREFERENCE`(33)、`DWMWA_BORDER_COLOR`、`DWMWA_CAPTION_COLOR`、`DWMWA_TEXT_COLOR`、`DWMWA_USE_HOSTBACKDROPBRUSH`、`DWMWA_REDIRECTIONBITMAP_ALPHA`（Win11 26100+，属性 39）、`DWMWA_BORDER_MARGINS` | 文档 |
| 2026-12-16 | https://learn.microsoft.com/en-in/windows/apps/develop/ui/system-backdrops | 微软官方文档 | Mica 不透明、采样壁纸、适合主窗口；Acrylic 半透明毛玻璃、只用于瞬态表面（flyout/菜单）；自定义控制器可用 Windows App SDK `MicaController`/`DesktopAcrylicController` | 文档 |
| 2026-12-16 | https://learn.microsoft.com/en-us/previous-versions/windows/embedded/hh300749(v=winembedded.21) | 微软官方文档 | 自定义 shell 通过 `Winlogon\Shell` 指定；自定义 shell 异常退出后无桌面/任务栏，只能靠任务管理器或离线改注册表恢复 → 必须有看门狗与恢复程序 | 文档 |
| 2026-12-16 | https://argustask.com/ | 项目官网 | IFEO Debugger 重定向 taskmgr.exe 会被 Kaspersky/Malwarebytes 等安全软件告警（恶意软件常用同款机制）→ 代码签名 + 误报申诉 + 可逆安装 | 文档 |
| 2026-12-17 | 本机 Phase 0 实测（dwm-spike） | 自有实验 | Build 26300 接受 Mica Alt/Mica/Desktop Acrylic；GDI 窗口客户区保持纯白不透明（即使 NULL 背景刷、`WM_ERASEBKGND`=1、`DwmExtendFrameIntoClientArea(-1)`、`DWMWA_REDIRECTIONBITMAP_ALPHA`）→ 必须用 alpha 合成表面（GPUI Kit/wgpu 或 Direct2D+DirectComposition） | 实验结果 |
| 2026-12-21 | https://learn.microsoft.com/zh-cn/windows/apps/get-started/best-practices | 微软官方文档 | Windows 应用最佳实践：Mica/Acrylic 材质、避免大面积纯白/纯黑、Segoe UI Variable 字体、圆角窗口、图标与高 DPI 清晰度 | 文档（仅参考规范） |
| 2026-12-21 | https://fluent2.microsoft.design/elevation/ | 微软 Fluent 2 设计规范 | Elevation 阴影层次：卡片轻阴影/分层表面，用于安装器白色圆角卡片与底部分层 | 文档（仅参考规范） |
| 2026-12-21 | https://designmd.app/library/fluent-design-2 | 第三方 Fluent 2 资料 | Fluent 2 颜色、排版（Display/Text/Caption）、圆角与间距体系，用于 4px 栅格、12–14px 圆角与字号层级 | 文档（仅参考规范） |
| 2026-12-21 | https://geekchamp.com/heres-a-better-look-at-new-windows-11-file-explorer-settings-app/ | 2026 技术媒体 | Windows 11 2026 设置/文件资源管理器卡片化与分组改版：圆角设置卡片、柔和间距、分组标题 | 文档（仅参考趋势） |
| 2026-12-21 | https://pureinfotech.com/windows-11-new-about-settings/ | 2026 技术媒体 | Windows 11 新版 About 设置页卡片布局与信息层级 | 文档（仅参考布局） |
| 2026-12-21 | https://learn.microsoft.com/ja-jp/windows/whats-new/whats-new-windows-11-version-25h2 | 微软官方文档 | Windows 11 25H2/26H2 界面与系统更新背景资料 | 文档 |
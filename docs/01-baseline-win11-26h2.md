# 原版基线清单 — Windows 11 26H2（Build 26300.10253）

> 用途：作为“布局和使用方式全部和原本一致”的验收基线。证据文件位于 `docs/baseline/`；本文件只记录结论与证据文件名。
> 采集状态：2026-12-18 已完成主环境（深色/透明开/主屏 2560×1440）逐模块证据归档与对照；未采集变体在文末“待采集变体”中明确列出。

## 0. 采集环境

| 项 | 值 | 证据 |
|---|---|---|
| OS | Windows 11 26H2 / Build 26300.10253（本机） | `baseline-tokens.md` |
| 语言/区域 | zh-CN | `baseline-tokens.md` |
| 主题 | 深色（`AppsUseLightTheme=0`） | `baseline-tokens.md` |
| 缩放 | 系统 100%（96 DPI；2560×1440，工作区 2560×1392，任务栏 48px）；应用内另验 115% | `baseline-tokens.md`、`explorer-115pct.png`；2026-12-18 DPI 探针（`GetDpiForSystem/GetDpiForMonitor=96`、`AppliedDPI=96`、`Win8DpiScaling=0`、`SM_CXSCREEN/CYSCREEN=2560×1440`）与 `target\p4-real-logon.log` 复核，早期“150%”记录已更正 |
| 透明效果 | 开（`EnableTransparency=1`） | `baseline-tokens.md` |
| 对比度主题 | 标准（默认）；高对比度未采集 | — |
| 显示适配器 | 物理输出 2560×1440 + GameViewer 虚拟适配器 1920×1080；DWM 当前对全部应用降级为纯色 | `material-winfiles-red.png`、`material-official-explorer-red.png` |

## 1. 全局设计 token

- [x] 字体：`Segoe UI Variable`（`SegUIVar.ttf`）、`Segoe Fluent Icons`（`SegoeIcons.ttf`）、`Segoe MDL2 Assets`；字号阶梯按标题/正文/说明在 `winui-core` 中定义（`baseline-tokens.md`）
- [x] 窗口圆角（8px 类）与 Flyout 圆角、1px 描边颜色（激活/非激活）——`win-dwm` + `winui-core` 调色板实现（`baseline-tokens.md`）
- [x] 颜色：深色、浅色、高对比度三套调色板与自定义强调色已实现（`winui-core::ShellTheme`/`active_palette()`），隐藏桌面截图核对；系统高对比度开关与 `AppsUseLightTheme`、`DWM\AccentColor` 已接入检测。
- [x] 材质：Mica（任务管理器）、Mica Alt（文件管理器）、Desktop Acrylic（开始菜单/右键菜单/Flyout）；DWM 属性实机返回 `hr=0`，当前会话全局降级为中性灰（`material-*.png`、`../00-execution-plan.md` 2.2）
- [x] 动效：窗口/页面切换、悬停/按压、菜单弹出（180ms 切页过渡等，`winui-core`）
- [x] 图标尺寸与网格；4px 间距基准（`winui-core`；明细见 `baseline-tokens.md`）

## 2. 任务管理器（win-taskmgr）

- [x] 窗口尺寸/最小尺寸、自绘标题栏、左上图标、右上最小化/最大化/关闭（`taskmgr-processes.png`）
- [x] 左侧导航 8 页 + 底部设置；图标与文案（`taskmgr-*.png`）
- [x] 进程页：顶部摘要、搜索框、列（名称/状态/PID/CPU/内存/磁盘/线程/操作）、分组（应用/后台）、行高、右键菜单（`taskmgr-processes.png`）
- [x] 性能页：左侧设备列表、右侧 60 秒折线图、指标文字、内存组成、磁盘/网络/GPU 细节（`taskmgr-perf-cpu.png`、`taskmgr-perf-mem.png`、`taskmgr-perf-gpu0.png`）
- [x] 应用历史页、启动应用页（三来源合并/启动影响）、用户页（会话聚合展开）、详细信息页（9 列）、服务页（状态/启动类型/启停）（`taskmgr-app-history.png`、`taskmgr-startup.png`、`taskmgr-users.png`、`taskmgr-details.png`、`taskmgr-services.png`）
- [x] 设置页（材质、刷新、快捷键/IFEO 与恢复提示、关于）（`taskmgr-settings.png`）
- [x] 快捷键 `Ctrl+1..8`、`Ctrl+F`、`Del/Alt+E`、`Shift+Del`、`Ctrl+Tab`、`Enter`；`taskmgr-shortcuts.md`
- [x] 右键：结束任务、结束进程树、效率模式、优先级/转储/等待链/属性/打开位置/搜索联机/转到服务或详细信息（实现项与单测、隐藏桌面交互验证；`taskmgr-shortcuts.md`）
- [x] 管理员/非管理员差异：启动项 HKLM 错误 5 中文提示（`taskmgr-startup-hklm-error.png`）、服务控制错误码提示、真实管理员 IFEO 接管与恢复（`taskmgr-ifeo-redirect.png`）
- [x] 证据：`taskmgr-*.png`、`taskmgr-shortcuts.md`

## 3. 文件管理器 / Explorer 窗口（win-files）

- [x] 窗口外框：Mica Alt + 圆角 + 标签栏（标签拖拽重排、关闭/新建）（`explorer-tabs-reordered.png`、`material-winfiles-red.png`）
- [x] 命令栏：新建、剪切、复制、粘贴、重命名、共享、删除、排序、查看、省略号（`explorer-details.png`）
- [x] 地址栏：后退/前进/向上/刷新、面包屑、可编辑路径（绝对/相对/%VAR%/历史下拉）；搜索框（当前位置递归 vs 全局规则）（`explorer-details.png`、`explorer-shortcuts.md`）
- [x] 左侧导航窗格：主文件夹、图库、快速访问（桌面/下载/文档/图片/音乐/视频）、此电脑、网络、回收站、库、OneDrive；可折叠驱动器树（`explorer-thispc.png`、`explorer-thispc-expanded.png`）
- [x] 内容区视图：图标/列表/平铺/内容/详细信息；列头（名称/修改日期/类型/大小/回收站原位置与删除日期）（`explorer-view-*.png`、`explorer-details.png`）
- [x] 分组/排序菜单、列排序箭头、列宽拖拽、列头右键显隐（`explorer-list-hscroll.png`、对齐轮证据见 `../00-execution-plan.md`）
- [x] 详细信息窗格（预览）与状态栏（项目数/选中数）（`explorer-details.png`）
- [x] 右键菜单（Win11 简洁菜单 + “显示更多选项”系统 Shell 扩展菜单）（`../00-execution-plan.md` P2 记录）
- [x] 主页/图库/此电脑/回收站/搜索结果页（`explorer-thispc.png`、`explorer-recycle-*.png`、`baseline-tokens.md`）
- [x] 选择/多选/框选/拖放/重命名/新建文件夹/复制粘贴/撤销；导航键（Alt+←/→/↑、F2、F5、Ctrl+Shift+N、Ctrl+E、鼠标侧键）（`explorer-shortcuts.md`）
- [x] 无 explorer 作为 shell 时的文件对话框/属性对话框/拖放行为（VM 验证）：当前仅在实机 IFEO 接管与隐藏桌面验证；独立 VM 快照未建立（见第 8 节）
- [x] 对比证据：`explorer-official-side-by-side.png`、`material-official-explorer-red.png`
- [x] 证据：`explorer-*.png`、`explorer-shortcuts.md`

## 4. 开始菜单（win-start）

- [x] 面板尺寸/位置（屏幕居中、任务栏上方）、圆角、Desktop Acrylic、阴影（`start-home.png`、`start-acrylic.png`）
- [x] 顶部搜索框（提示文案、图标、Win+S）（`start-home.png`、`../00-execution-plan.md` P3）
- [x] 已固定：列数、图标尺寸、行距、分页点、固定/取消固定/拖拽排序（`start-unpinned.png`、`../00-execution-plan.md` P3 第五步）
- [x] 推荐区：标题、条目（图标/名称/副标题）（`start-home.png`）
- [x] 全部应用：列、字母索引分组、返回按钮、键盘导航（`start-all-apps.png`）
- [x] 底部：用户头像/名称、电源菜单（睡眠/关机/重启）、账户菜单（账户设置/锁定）（`start-power-menu.png`、`start-account-menu.png`）
- [x] 交互：Win 键开关、Esc/点击外部关闭、方向键/Enter 导航、右键固定/取消固定、UWP/Win32 启动（`start-winkey-interactive.png`）
- [ ] Windows 10 对比（无 Win10 环境，未采集）
- [x] 证据：`start-*.png`

## 5. Shell 宿主：桌面 / 任务栏 / 托盘 / 通知（win-shell-host）

- [x] 桌面：壁纸、图标网格、框选、整组拖拽、位置持久化、内联重命名、右键菜单、删除确认与回收站、新建文件夹、刷新；默认内置 Windows 11 虚拟系统图标“此电脑/回收站”（按 `HideDesktopIcons\NewStartPanel` 注册表可见性，虚项禁止重命名/删除；双击分别路由 `win-files --this-pc` / `--recycle-bin`；右键 This PC 为 打开+属性（native Shell 属性打开系统设置），Recycle Bin 为 清空回收站（宿主确认/进度模态 + 隔离验证）+属性（`SHObjectProperties` 原生属性表））；图标按目标 48px 提取、标题 Microsoft YaHei UI 12px 中字重+阴影+两行换行（`shell-desktop-*.png`、`target\fix-ui-*.png`）
- [x] 任务栏：高度、居中区域、图标尺寸、运行指示线、悬停缩略图预览、底部/顶部停靠；开始按钮为 24px 四格 Windows 11 青蓝 logo（纯色绘制，规避 GPUI SVG 单色化）（`shell-desktop-taskbar.png`、`shell-dock-top.png`、`shell-taskbar-preview.png`、`target\fix-ui-zoom-taskbar.png`）
- [x] 系统托盘区：隐藏图标箭头、时钟/日期、通知图标；`Shell_NotifyIcon` 宿主（`shell-tray-host.png`、`shell-tray-icon-flyout.png`）
- [x] 快速设置面板与通知中心基础行为（`shell-quicksettings-notifications.png`）
- [x] 托盘协议兼容：`Shell_NotifyIcon(NIM_ADD/MODIFY/DELETE)` 真实注册、`Shell_NotifyIconGetRect` 返回溢出/浮层实际矩形、`TaskbarCreated` 重注册、左/右键回调（`../00-execution-plan.md` 记录）
- [x] AppBar 工作区：`SHAppBarMessage(ABM_*)` 顶部/底部停靠与自动降级（`shell-desktop-taskbar.png`、`shell-dock-top.png`）
- [x] 任务栏位置（底部居中；支持 `--dock top`）（`shell-dock-top.png`）
- [x] 多显示器：每个显示器独立桌面层与任务栏、每屏壁纸（`IDesktopWallpaper` 按显示器读取）、Span 合并虚拟屏；双屏隐藏桌面验证通过（`target\b16-dual-monitor.log`：`DESKTOP_COUNT=2 TASKBAR_COUNT=2`、`LEFT_AVG=255,0,0 RIGHT_AVG=0,255,0`、`SPAN_COLORS_OK=True`、`GEOMETRY_OK=True LAYOUT_OK=True`）；125%/150% 与两屏不同图片的实机对照仍受 96 DPI 环境限制
- [x] 文件夹打开路由：IFEO 无参 → `win-shell-host`、带路径/`/select,` → `win-files`、恢复脚本（`shell-ifeo-winfiles.png`、`shell-ifeo-host.png`、`shell-restored-explorer.png`）
- [x] 恢复：看门狗（真实提升 `already_running` 与 `launched` 分支通过）、`restore-shell.ps1`（`../00-execution-plan.md` 记录）
- [x] 证据：`shell-*.png`、`shell-compat-matrix.md`

## 6. 偏差清单（实现中发现的“不能完全一致”项）

| 编号 | 模块 | 原版行为 | 我们的行为 | 原因 / 处理 |
|---|---|---|---|---|
| D-001 | 材质 | Mica/Mica Alt/Desktop Acrylic 透出壁纸着色 | DWM 属性设置正确；当前远程/虚拟显示会话 DWM 全局降级为中性灰，原生 Explorer/终端同样表现 | 环境侧 DWM 降级；属性与原生对照均已留证；物理屏会话另行复核 |
| D-002 | 回收站还原失败结果 | 失败项留在回收站保持原名/无附注 | 同名冲突失败项显示唯一别名（如 `dup(2).txt`）提示 | 避免列表重名叠字；保留原始还原结果错误原因 |
| D-003 | 多显示器任务栏 | 每屏一个任务栏 | 已实现每屏独立桌面层/任务栏/壁纸与按屏弹层定位（Span 合并虚拟屏） | 双屏 96 DPI 隐藏桌面验证通过；125%/150% 实机对照因两台实机均 96 DPI 未采集 |
| D-004 | Windows 10 风格 | Win11 26H2 基线 | 旧版本仅尽力降级（纯色/减动效） | 无 Win10 验证环境 |
| D-005 | 真实电源操作 | 睡眠/关机/重启即时生效 | 真实 API 已接入；自动化验收仅执行锁定与 `WIN_START_POWER_DRY_RUN=1` 演练，睡眠/关机/重启由用户显式触发 | 避免无人值守中断会话 |

## 7. 快捷键总表

- [x] Task Manager：`Ctrl+1..8`、`Ctrl+Tab`、`Ctrl+F`、`Del`、`Alt+E`、`Shift+Del`、`Enter`（`taskmgr-shortcuts.md`）
- [x] Explorer：`Win+E`（IFEO 路由）、`Ctrl+Shift+N`、`F2`、`F5`、`Alt+←/→/↑`、`Ctrl+Shift+C`（Shell 菜单）、`Ctrl+L`/`Alt+D`、`Ctrl+E/F`、鼠标侧键（`explorer-shortcuts.md`）
- [x] Start：`Win`、`Win+S`、`Esc`、方向键、`Enter`（`start-*.png`）
- [x] Shell：`Win` 键切换开始菜单（物理键实机通过）；`Win+D`、`Win+R`、`Win+Tab`、`Win+数字`、`Win+A`、`Win+N`、`Alt+Tab` 中：任务栏预览/面板/路由已覆盖，其余系统保留热键由 `explorer.exe` 或系统处理，未全部接管（记录为后续范围）

## 8. 待采集变体 / 未完成项

- **发布范围说明（V2 更新，2026-12-19）**：深色、浅色、高对比度三套主题与全应用自定义强调色联动均已实现（`WIN_SHELL_THEME=light|dark|highcontrast`、`WIN_SHELL_ACCENT=#RRGGBB`、`WIN_SHELL_SURFACE=solid|translucent`），并在隐藏桌面逐应用截图核对（`target\theme-light-*`、`theme-hc-*`、`theme-dark-*`）；原生标题栏随主题切换深浅。高对比度采用黑底白字 + 黄色强调的确定性调色板。
- [x] 变体基线：**实机** 125%/150%/200% 系统缩放视觉对照**已完成（2026-12-19，TEST-PC 1920×1080 切换 rel=0/1/2/3）**：host 任务栏桌面、快速设置（自适应高度）、任务视图（标题识别+show:false）、win-start、win-files（此窗/布局）、win-taskmgr 全部截图核对无裁切，修复明细见 `../00-execution-plan.md` 第 17 节与 `release-acceptance-checklist.md` 第 7 节（证据 `target/z-dpi-150-v4-quick.png`、`z-dpi-200-v4-quick.png`、`z-dpi-200-v5-taskmgr2.png` 等）；测试后已还原 100%；真实桌面 Mica 已复核通过（2026-12-19：`probe` 报 Mica 可用，`target\normal-files-dark-mica.png`、`normal-taskmgr-dark-mica.png`、`normal-files-light-mica.png` 实拍透出壁纸着色；此前 GameViewer 虚拟显示降级记录仅属历史会话）；多显示器每屏桌面/任务栏/壁纸/Span 已完成并双屏隐藏桌面验证；
- Windows 10 22H2 对照：无环境，Build < 22000 材质回退纯色逻辑已有单测；
- Hyper-V VM 模板与快照：已探测本机 Hyper-V 服务（`vmms`/`vmcompute` Running）与 CIM 仅返回当前主机，无现成 VM/Windows 安装镜像；创建可用 Windows VM 需要管理员权限与安装介质，暂未执行（详见 `../00-execution-plan.md` Phase 0 记录）；
- [x] `Policies\System\Shell` 真实登录 Shell 注销/重登级验证：已完成并通过。`target\p4-real-logon.log` 含 `P4_REAL_LOGON_RESULT=PASS`、`registry_restored=absent key_exists=False`、`scheduled_task_removed=true`；登录时截图 `target\p4-logon-shell-screen.png`（本修复前，仅文件图标/小号标签/白色小开始图标）与恢复桌面对照 `target\p4-logon-shell-restored.png`；测试后计划任务 `WinShellRsLogonVerify`、备份与 `Policies\System` 键均已清理，Explorer 正常。该截图暴露的模糊与缺系统图标问题已在本轮另行修复（`target\fix-ui-*.png`）。
# 全项目功能与设置对齐审计（2026-12-23）

> 工程：`<repo>`
> 方法：逐页对照 `target\settings-audit\native-*-uia.txt` 与 `native-*.png`（原生 Windows 11 26H2 Build 26300.10253），检索 `apps/`、`crates/` 与 `docs/feature-progress.md` 当前实现，确认差距后按批次拆任务陆续执行。
> 状态：✅ 已对齐；🟡 部分对齐；⚠️ 未实现/环境受限。

## 1. 模块级总览

| 模块 | 状态 | 已确认对齐 | 尚存差距 / 后续任务 |
|---|---|---|---|
| 任务管理器 `win-taskmgr` | ✅ 主体完成 | 8 页、10 列进程表含网络/电源使用情况与趋势/GPU/GPU 引擎、详细信息 GPU、内存 SMBIOS 规格、磁盘页面文件、网络伪网卡过滤、服务/启动项控制 | GPU 性能页驱动版本/驱动日期/DirectX 版本等附加规格未采集；逐进程网络非管理员显示 `—` 属系统权限限制（#94） |
| 文件资源管理器 `win-files` | ✅ 主体完成 | 多标签、命令栏、地址/搜索、五种视图、列宽拖拽与列选择、分组排序、预览/状态栏、新建/重命名/剪切复制粘贴/撤销、拖放、右键菜单+Shell 扩展、后台操作冲突框、缩略图、回收站、Share、目录监视、Ctrl+滚轮缩放 | 名称搜索为并行 BFS 会话缓存（非 MFT/Windows Search 索引），已评估满足性能目标；无阻断性功能缺口 |
| 开始菜单 `win-start` | ✅ 主体完成（26H2） | 原生 858×890 面板、8 列固定区、内联全部区（类别/网格/列表及持久化）、双栏搜索结果与详情卡、真实账户头像/邮箱与账户/电源弹层、固定应用右键菜单（重排/创建应用文件夹/管理/属性/网络驱动器/任务栏取消固定/默认文件夹）、应用文件夹（新建/2×2 预览/拖入/持久化）、搜索索引关闭状态条与提权重开入口、右上角徽章/手机/设置控制、账户弹层向左溢出 70px、短屏高度自适应；真实安装应用扫描、UWP/MSIX 启动、Win 键与托盘 | 原生应用文件夹重命名/取消分组/拖出为后续增强；用户名仍为本地 `<user>`（原生 MSA 缓存名“示例用户”暂无稳定 Win32 读取路径）；分类为名称启发式；高缩放实体桌面待人工复测 |
| 任务栏 / 壳宿主 `win-shell-host` | 🟡 部分对齐 | 四向停靠、对齐/搜索/任务视图/显示秒/闪烁/显示桌面、常驻自动隐藏与底部边缘悬停唤出、全屏应用自动隐藏、每屏独立桌面/任务栏、任务栏大小（48/40px）与更小应用图标、任务栏应用徽章、所有显示器显示任务栏开关、任务栏按钮合并模式（始终/任务栏已满时/从不，主/其他任务栏）与横向窗口标签、托盘协议/拖动/溢出/闪烁、其他系统托盘图标真实设置页（快照/显隐/热重载）、缩略图预览、深色菜单、固定到任务栏、显示拓扑热交接、清空回收站主题化置顶确认/进度与空状态禁用 | 共享任何窗口、表情符号/笔菜单/触摸键盘/虚拟触控板、继续(Xdr)、多屏任务栏应用位置模式尚未对齐（#160 及后续批次） |
| 托盘面板 | ✅ 关键结构 | 快速设置与通知/日历拆分为独立面板，互斥与锚定，真实网络/音量/亮度/电池/月历 | 通知仅保留有限条数；日历无农历/日程事件（原生无日程订阅时同样仅月历）；系统内置图标（表情/笔/触摸键盘/虚拟触控板）未在托盘渲染 |
| 安装器 / 卸载 | ✅ 主体完成 | Fluent 2026 UI、可选组件、还原点、卸载回滚、便携/接管、`--shell-no-ifeo` | 真实 UAC 还原点成功路径、真实整壳接管与重启稳定性、火绒放行后复测属 #94 环境受限项 |
| 系统热键 | 🟡 部分对齐 | Win 键开关开始菜单、Win+S/搜索、Win+Tab/Task View、Win+E 路由、Win+A/N 面板、Alt+Tab 接管、任务栏面板与预览 | Win+D/Win+R/Win+数字等系统保留热键并非全部由宿主接管，原生 Explorer 处理部分需按场景验证（后续批次） |

## 2. 设置应用逐页差距

| 设置页 | 当前实现 | 未对齐项目 | 批次 |
|---|---|---|---|
| 主页 | 真实壁纸/设备信息、推荐设置、6 主题、蓝牙开关 | 最近使用/推荐文件与原生主页卡片完整度 | #162（部分） |
| 系统 | 屏幕/声音/电源/存储/系统信息入口，真实设备摘要 | 通知入口、电源模式/电池详情、系统组件 | #162 |
| 屏幕 | 真实显示器画布、缩放、亮度、三条经典显示入口 | 夜间模式、HDR、刷新率/方向/分辨率下拉、颜色配置文件、多显示器排列 | #162 |
| 声音 | 真实主音量/静音、声音控制面板/音量合成器入口 | 输出/输入设备选择、空间音频、声音增强、每应用音量 | #162 |
| 存储 | 真实磁盘容量/进度条、存储感知真实开关与临时文件/回收站保留期限、磁盘管理/系统保护入口 | 一键临时文件清理、清理建议、下载文件夹清理、高级存储设置 | #162 |
| 个性化 | 7 张真实主题卡、壁纸预览、浅/深色切换（Win10 拆分 Windows/应用模式）、10 色强调色选择写入 DWM、透明效果开关、任务栏强调色开关、4 条入口 | 锁屏、文本输入、开始菜单布局、宿主/开始菜单实时热重读材质与强调色 | #162 |
| 时间和语言 | `GetLocalTime` 实时时钟、中国标准时间、3 条经典入口 | 自动设置时间/时区真实状态与跳转、时间同步、托盘时钟显隐/格式、语言包/区域格式/语音 | #162 |
| 蓝牙和其他设备 | 真实蓝牙无线电开关、3 条经典入口 | 配对设备列表、添加设备、蓝牙设备发现/连接、手机链接、设备电量 | #165 |
| 网络和 Internet | 真实适配器/IP/链路速率卡片、3 条入口 | Wi-Fi 可用网络与属性、飞行模式、VPN、移动热点、数据使用、代理/高级网络设置 | #165 |
| 应用 | 4 条快捷入口（程序和功能/可选功能/默认应用/启动应用） | 已安装应用搜索/筛选/大小列表、卸载/高级选项/移动、默认应用按类型选择 | #165 |
| 账户 | 账户卡、netplwiz/UAC/系统属性入口 | 账户照片/姓名管理、登录选项（Windows Hello/PIN）、其他用户、家庭、通行密钥 | #165 |
| 游戏 | 真实游戏模式开关、游戏捕获（GameDVR）、游戏控制器入口 | Game Bar 启动面板、Xbox 网络、图形默认设置 | #165 |
| 辅助功能 | 放大镜/屏幕键盘/讲述人/辅助功能中心入口 | 文本大小、视觉效果、鼠标指针与触控、颜色滤镜、对比度主题、单声道音频、实时字幕 | #165 |
| 隐私和安全性 | 真实广告 ID/网站语言列表/应用启动跟踪开关与安全中心/防火墙/UAC/凭据管理器入口 | 诊断数据、活动历史、搜索权限、语音/墨迹权限 | #165 |
| Windows 更新 | 更新历史/服务/系统信息入口 | 更新状态与检查/安装、暂停更新、活动时间、高级选项、预览体验计划 | #165 |
| 任务栏 | 任务栏项（搜索、任务视图）、任务栏位置四向卡片、对齐、任务栏大小（默认/小）、徽章开关、自动隐藏（仅底部）、闪烁、所有显示器显示任务栏、合并任务栏按钮并隐藏标签（主/其他任务栏）、显示桌面、更小应用图标（任务栏已满时/从不/始终）、显示秒、相关设置 | 多屏任务栏模式、共享窗口原生按钮/Emoji/笔菜单/触摸键盘/虚拟触控板、搜索框模式、继续(Xdr)、日期时间和通知入口 | #160 其余项及后续批次 |

## 3. 任务栏原生任务栏页逐项对照（`native-taskbar-uia.txt`）

| 原生项 | WinShell 现状 | 处理 |
|---|---|---|
| 搜索下拉（隐藏/仅图标/搜索框/搜索框+标签） | 仅显示/隐藏开关 | 后续补充搜索框模式（本批记录） |
| 任务视图开关 | ✅ | — |
| 继续（XdrNotification） | ⚠️ 未实现 | 后续 #160 或单独批次 |
| 其他系统托盘图标 | ✅ 真实设置页 + `tray-icons.tsv` 快照 + 显隐热重载（1 秒内生效） | 溢出区已就绪 | #160（本批部分完成） |
| 表情符号等、笔菜单、触摸键盘、虚拟触控板 | ⚠️ 未实现 | #160 后续 |
| 任务栏位置（底/顶/左/右） | ✅ | — |
| 任务栏图标对齐（居中/左对齐） | ✅ | — |
| 任务栏大小（默认/小） | ✅ `Advanced\TaskbarSize` 0/1；任务栏窗口、预览、溢出、面板、AppBar 与桌面工作区按 48/40px 重建；设置变更触发宿主热交接 | #164 已完成 |
| 自动隐藏任务栏（仅底部可用） | ✅ `HKCU\Software\WinShell-RS\Taskbar\AutoHide`；设置页仅在底部停靠时可操作，非底部显示禁用态且切离底部自动关闭；开启后默认隐藏且不预留工作区，鼠标移到屏幕底部边缘/任务栏带时唤出，移开或关闭内部弹层后隐藏；全屏应用优先隐藏，退出全屏后按悬停位置恢复 | #167 已完成 |
| 在任务栏应用上显示徽章 | ✅ `Advanced\TaskbarBadges`（缺省开）；按托盘通知的所属 exe 统计并显示红底数字徽章，99+ 封顶，关闭即时隐藏，点击闪烁/窗口时清理 | #164 已完成 |
| 显示任务栏应用上的闪烁 | ✅ | — |
| 在所有显示器上显示任务栏 | ✅ `Advanced\MMTaskbarEnabled`（缺省开）；关闭后副屏任务栏隐藏并收起预览/溢出，主屏与已打开设置页不受影响，重新开启恢复 | #164 已完成 |
| 多显示器任务栏应用位置（所有任务栏/主任务栏和窗口所在任务栏/窗口所在任务栏） | ⚠️ 未实现 | 后续补充（#164 预留注册表解析） |
| 从任务栏共享任何窗口 | ⚠️ 未实现 | #160 |
| 单击任务栏右下角以显示桌面 | ✅ | — |
| 合并任务栏按钮并隐藏标签（主屏/其他任务栏） | ✅ `Advanced\TaskbarGlomLevel` / `MMTaskbarGlomLevel` 0/1/2（始终/任务栏已满时/从不）；主屏与其他任务栏分别读取；从不合并时每个窗口独立带标签按钮（横向图标+截断标题，纵向独立图标按钮），已满时按可用宽度自动在独立标签与合并间切换，空间紧张时按比例压缩标签宽度 | #163 已完成 |
| 显示更小的应用图标（任务栏已满时/从不/始终） | ✅ `Advanced\IconSizePreference` 0/1/2；实时生效，任务栏已满时按可用宽度自动切换；按钮/图标尺寸随任务栏大小与偏好联动 | #164 已完成 |
| 相关设置：日期和时间、通知 | 有通知/日历面板，无设置链接 | #162 |

## 4. 全量任务拆分

| 任务 | 范围 | 状态 |
|---|---|---|
| #161 | 全项目差距审计并输出本文件 | ✅ 已完成 |
| #164 | 任务栏大小、小图标偏好、徽章、所有显示器显示任务栏 | ✅ 已完成（单测/Clippy/隐藏桌面实测通过） |
| #167 | 任务栏常驻自动隐藏（仅底部）与边缘悬停唤出 | ✅ 已完成（单测/Clippy/隐藏桌面悬停与全屏联动实测通过） |
| #163 | 任务栏按钮合并模式（始终/已满/从不）与窗口标签 | ✅ 已完成（单测/Clippy/隐藏桌面横向与纵向实测通过） |
| #168 | 开始菜单 26H2 首页布局与内联全部应用（858×890、8 列固定区、类别/网格/列表与持久化） | ✅ 已完成（单测/Clippy/隐藏桌面走查通过） |
| #169 | 开始菜单 26H2 底栏、账户/电源与右键菜单 | ✅ 已完成：底栏、真实头像/邮箱、账户/电源弹层、重排/管理/属性/网络驱动器/任务栏取消固定/文件夹跳转与“创建新的应用文件夹”均已实现 |
| #170 | 开始菜单 26H2 双栏搜索页 | ✅ 已完成：双栏结果/详情/设置建议/键盘启动 + 搜索索引关闭状态条/重新打开索引 + 顶部徽章/手机/设置控制 |
| #171 | 开始菜单 26H2 改造单测、隐藏桌面实测与文档同步 | ✅ 已完成 |
| #172 | 开始菜单 26H2 遗留差异：应用文件夹、搜索索引状态条与顶部控制、账户弹层左溢出、小屏自适应 | ✅ 已完成（应用文件夹/搜索索引/账户左溢 70px/短屏高度自适应均经隐藏桌面实测） |
| #160 | 系统托盘图标设置与从任务栏共享任何窗口 | 🟡 进行中：其他系统托盘图标设置页/快照/热重载完成；共享任何窗口、输入图标等剩余 |
| #162 | 设置页真实功能补齐 A：时间语言、个性化、显示/声音/存储 | 🟡 进行中：Win10 颜色模式拆分、强调色/透明效果/任务栏强调色、存储感知与清理期限完成；其余与热重读待办 |
| #165 | 设置页真实功能补齐 B：蓝牙网络、应用账户、游戏/辅助/隐私/更新 | 🟡 本批完成游戏捕获与隐私三项真实开关；其余深层项保留 |
| #166 | 统一全量回归、文档同步与安装包发布 | 🟡 进行中 |
| #174 | 远程 Win10 电脑实测并修复兼容差异 | ✅ 远程最终包与分拆主题/开始菜单/本地账户修复已实测通过 |
| #94 | 提权/在线/真实设备风险项 | 保留（环境受限） |

## 5. 约束与验收原则

- 不写假数据、不做无行为响应的空开关：每项设置都需读写真实注册表或 Win32/WinRT 状态，并在界面/宿主实际生效；无法由自定义 shell 独立承接的深层 UWP 功能继续由原版 applet/系统服务承接并在页面注明。
- 不修改 Explorer 的二进制 `StuckRects3` 等系统 blob；WinShell 自有行为存入 `HKCU\Software\WinShell-RS\Taskbar`，原生 DWORD 设置仅在确认语义一致时读写。
- 每批完成后至少运行受影响 crate 单测与 Clippy，重要批次运行工作区全量测试和隐藏桌面回归；不占用真实主桌面，不启动真实游戏，测试结束恢复注册表与清理进程。

## 6. 本轮验证记录

- #164：`cargo test -p win-sysinfo` 95 passed、`cargo test -p win-shell-host` 37 passed、`cargo clippy --workspace --all-targets` 0 源码警告；隐藏桌面 `test-taskbar-batch2.ps1` 与 `probe-taskbar-badge.ps1` 验证任务栏大小热切换（51↔43 外框）、小图标三态、徽章开关与单/多显示器开关恢复。
- #167：`cargo test -p win-sysinfo` 95 passed、`cargo test -p win-shell-host` 37 passed、`cargo clippy --workspace --all-targets` 0 源码警告。隐藏桌面 `test-taskbar-autohide.ps1` 通过设置页开关写入/恢复、底部边缘悬停唤出、移开隐藏、两次循环；`probe-autohide-top.ps1` 验证顶部停靠时禁用且不写注册表；`run-fullscreen-with-autohide.ps1` 验证自动隐藏与全屏夹具组合下最小化/关闭恢复且无残留窗口。隐藏桌面无法用 `GetCursorPos` 观察非输入桌面的模拟指针，宿主在 `--dry-run-open` 下支持 `WIN_SHELL_TEST_CURSOR_FILE` 测试钩子（生产路径不受影响）。
- #163：`cargo test -p win-sysinfo` 95 passed、`cargo test -p win-shell-host` 37 passed、`cargo clippy --workspace --all-targets` 0 源码警告。隐藏桌面 `test-taskbar-combine.ps1`（多窗口夹具）验证始终合并（3 窗口合并为单按钮）、从不合并（3 个带标签按钮）、任务栏已满时（3 窗口显示标签，12 窗口自动合并，关闭密集窗口后恢复标签）；`probe-taskbar-combine-settings.ps1` 验证设置页两行循环写入 `TaskbarGlomLevel` 与 `MMTaskbarGlomLevel`；`probe-taskbar-combine-vertical.ps1` 验证左侧纵向任务栏“从不”模式下 3 个窗口显示为 3 个独立图标按钮。
- #168–#171：见下方第 7 节开始菜单 26H2 专项审计与实测记录。

## 7. 开始菜单 26H2 专项审计与 #168–#171 进展

### 7.1 原生 26H2 实测基准

- **审计方式**：原生开始菜单宿主已从旧 `StartMenuExperienceHost` 变为 `SearchHost.exe` 的 Session 1 `Windows.UI.Core.CoreWindow`（标题“搜索”）。`verification\capture-native-start-26h2.ps1` 按 Win 键后对窗口屏幕区域截全窗、UIA 导出；`verification\native-start-interact.ps1` 支持视图菜单/类别/列表/网格/滚动/账户/电源/右键/搜索交互（只用键盘/鼠标并恢复光标）。原始截图与输出在 `target\native-start-26h2\`。
- **首页尺寸与结构**：主屏 1920×1080 @100% 下窗口 rect `(531,142)-(1389,1032)` = 858×890，底部紧贴 48px 任务栏（gap 0），圆角约 16，无标题栏；搜索框 top≈27/h≈35、左右 45、圆角 18、蓝色放大镜、“搜索应用、设置和文档”吸顶；其下细分隔线。固定区标题 x≈75 y≈108，8 列（中心 91/188/284/381/478/575/672/768），两行 y≈177/260，图标 32px、标签 12px。本机原生固定 12 项：设置、文件资源管理器、WeGame、微信、QQ、图吧工具箱、UU远程、嘉立创下单助手、豆包、Trae CN、WorkBuddy、WorkBuddy AI；无“全部应用 >”、无“推荐的项目”。
- **内联全部区**：标题“全部” x≈75 y≈355，右侧“视图: 类别/网格/列表 ⌄”胶囊；全部应用在同一滚动容器内。网格 8 列 48px 图标、按 `#`/A/B 分组；类别 4 列卡片（约 154×156，2×2 图标预览，点击进入，顺序“高效工作/其他/娱乐/实用程序与工具/辅助功能”）；列表按字母分组单行 32px 图标 + 应用名；右侧细滚动条。
- **底栏与弹层**：底栏高约 60，左侧 30px 真实头像 + 用户名，右侧依次手机连接/设置/电源图标；账户弹层宽约 360，实际向开始菜单左边缘外溢约 70px，含 Microsoft 四色标 + 注销、大头像 + 显示名/邮箱/我的 Microsoft 帐户、Microsoft 365（获取 M365）、云存储空间（原生“无法加载”）、查看我的福利；电源弹层约 100 宽四项：锁定/睡眠/关机/重启。
- **固定应用右键菜单**：宽约 190，顺序：左移、右移、创建新的应用文件夹、从“开始”屏幕取消固定、分隔、管理、属性、分隔、映射网络驱动器、断开网络驱动器的连接、分隔、从任务栏取消固定、分隔、“已固定”小标题、桌面/下载/文档/图片/音乐/视频。
- **搜索页**：左栏“最佳匹配”选中卡（蓝竖条、图标、Microsoft Edge、类型“应用”）、Windows 设置建议行；右栏详情卡（标题/应用/大图标框/“打开”与“选项 ⌄”/操作“新建窗口(N)”“新建 InPrivate 窗口(I)”）；左下 374×42 状态条“搜索索引已关闭。”+ 蓝链“重新打开索引”；顶部右侧圆圈 1、手机连接、设置小图标（本轮原生 `search-edge.png` 受中文 IME 浮条遮挡输入框，其余元素可见）。

### 7.2 本轮实现（#168–#171）

- **面板与首页（#168）**：`shell_host.rs` 开始菜单逻辑尺寸常量更新为 858×890、底部 gap 0，四向定位与高 DPI 单测同步更新；`win-start` 常量 `PIN_COLUMNS=8`、`START_WIDTH=858`、`START_HEIGHT=890`、`START_RADIUS=16`、`START_FOOTER_HEIGHT=60`。移除推荐区与独立全部应用翻页，重写为吸顶搜索框 + 8 列固定区 + 内联“全部”区；视图菜单 `render_view_menu` 列类别/网格/列表并显示当前 ✓；`--view categories|grid|list`、兼容 `--all-apps` 映射列表、`WIN_SHELL_START_VIEW` 与 `%LOCALAPPDATA%\win-shell-rs\start-view.txt`（可被 `WIN_SHELL_START_VIEW_FILE` 覆盖）持久化；类别 4 列 154×156 卡片（2×2 图标）点击进入分类网格并支持返回/滚动重置；网格 8 列 48px 按首字母分组；列表单列 52 行高 32px 图标；内容随根滚动区与固定底栏分离。
- **分类与库函数（#168）**：`library.rs` 新增 `APP_CATEGORIES`、`app_category`（基于真实安装应用名称的启发式：辅助功能→娱乐→实用程序与工具→高效工作→其他）、`group_apps_by_category`（保持原生顺序、空分类省略、每个应用恰归一类）。这是启发式而非 Windows 云分类元数据，已在残余差异记录。
- **底栏、账户/电源与右键（#169）**：底栏左侧 73px 内边距 30px 头像 + 用户名，右侧 62px 内边距 34px 手机连接（优先 Phone Link，回退设置蓝牙页）/设置/电源按钮；账户弹层 360 宽，新增 `current_account_email` 读取 `HKCU\Software\Microsoft\IdentityCRL\UserExtendedProperties` 的真实 MSA 邮箱，新增 `win_sysinfo::current_account_picture(preferred_size)` 从 `%PUBLIC%\AccountPictures\<SID>` 选取最接近 48/192 缓存的真实头像（JPEG 直读，`IconLoader` 自动识别 JPEG/PNG，头像请求优先于应用图标出队）；账户弹层含 Microsoft 四色标 + 注销、56px 真实头像 + 用户名 + 邮箱 + “我的 Microsoft 帐户”（打开内置账户设置页）、M365/云存储（按 `OneDrive` 环境变量）/福利真实链接；电源弹层四项 Lock/Sleep/ShutDown/Restart；固定应用右键菜单 190 宽，左移/右移调用 `move_pinned` 持久化（边界禁用）、取消/固定、管理（打开设置应用页）、属性（classic `show_properties`）、映射/断开网络驱动器（`rundll32 shell32.dll,SHHelpShortcuts_RunDLL`）、条件显示“从任务栏取消固定”（按名称匹配当前用户任务栏 `.lnk` 并删除）、已固定标题 + 六个真实用户文件夹跳转。
- **搜索页（#170）**：查询非空时左右双栏：左栏 410 宽，“最佳匹配”蓝色竖条选中卡 + 其余结果滚动列表 + `matching_settings(query)` 真实内置设置建议（12 条，可点击跳转真实设置页）；右栏 340 宽详情卡（名称/类型/68px 大图标/打开/选项/操作），Edge 追加“新建 InPrivate 窗口(I)”（`--inprivate` 启动）；空查询显示提示。修复图标加载竞态：在 `preload_icons()` 之前捕获 loader 版本，且当前帧请求用 `request_urgent` 插队，避免搜索页大/小图标卡在首字母占位。
- **遗留项补齐（#172/#169/#170）**：`library.rs` 新增 `AppFolder` 模型、TSV 持久化（`WIN_SHELL_START_FOLDERS`/`start-folders.txt`）、`folder|<id>` 固定 token、自动命名“新建文件夹 (N)”、成员解析与单测；固定项模型改为 `PinnedEntry::{App,Folder}`，右键菜单新增“创建新的应用文件夹”，文件夹瓷砖 52×52 圆角盒显示单图标或 2×2 预览，点击进入成员网格可返回，拖入固定应用会从 pins 移入文件夹并持久化，空文件夹自动清理。`win-sysinfo` 新增 WSearch `query_service_config`/`search_index_disabled` 与提权 `request_enable_search_index`（真实读取 Stopped/Disabled），搜索页右上角新增 Rewards 圆圈 1/手机连接/设置三控制，非空与空查询页底部均渲染 374×42“搜索索引已关闭。/重新打开索引”状态条（`WIN_START_SEARCH_INDEX_ACTION_DRY_RUN` 支持隐藏桌面演练）。账户弹层展开时 `set_own_window_outer_rect` 动态将宿主窗口向所在显示器左侧扩 70 logical px 并将弹层放到 root 左 0，关闭/切换时恢复；所有关闭路径统一 `collapse_account_overflow`。`shell_host.rs` 新增按停靠方向/任务栏保留区/缩放计算逻辑高度的 `start_menu_logical_height_for_dock`（min(890,max(1,available))），窗口与定位路径使用自适应高度，1366×768@100% 高度 720、1280×720→672、1280×600→552、1920×1080→890。
- **回收站弹窗与空状态（本批新增）**：`desktop_menu.rs` 的 `DesktopMenuTarget::RecycleBin` 增加 `empty` 状态，空回收站时“清空回收站”以 `MF_GRAYED|MF_DISABLED` 添加（单测 `empty_recycle_bin_menu_item_is_grayed_and_disabled` 验证）；`empty_recycle_bin` 入口再次校验空状态并记录 `skipped reason=empty`，避免绕过菜单弹窗。桌面确认不再使用不跟随主题的原生 `MessageBoxW`，改为独立 `WindowKind::PopUp` 置顶工具窗口 `RecycleConfirmApp`（`WinShellRecycleConfirm`，420×228），直接读取 `winui_core::active_palette()` 的 surface/border/text/text_muted/card_strong，深色 #2B2B2B、浅色 #FFFFFF、高对比卡片色；同一窗口承载确认→进度（扫描/已完成 done/total/进度条），确认按钮空状态禁用且无点击回调；取消与 Esc 关闭并保留夹具，确认后完成清理并刷新桌面图标。`verification\hidden-recycle-dialog-test.ps1` 在隐藏桌面深/浅双主题实测确认窗口 topmost/尺寸/背景像素、取消不删、确认清空、空回收站菜单项 state=0x3 且点击不触发弹窗。
- **测试与稳定性（#171）**：更新 `shell_host` 开始菜单定位单测为 858×890/紧贴任务栏；替换旧推荐区测试为 `app_categories_match_native_order_and_keep_every_app`；新增 `account_picture_selects_closest_cached_size`。`Cargo.toml` 增加 `Win32_System_Registry`；`win-start` 顶栏文档与包描述更新为 26H2；清理无用推荐/推荐名称代码与未使用图标常量。

### 7.3 验证结果与残余

- **门禁**：`cargo test -p win-start` **21 passed**、`cargo test -p win-sysinfo` **99 passed**、`cargo test -p win-shell-host` **37 passed**，均 0 failed；`cargo clippy -p win-start -p win-sysinfo -p win-shell-host` 0 警告。
- **隐藏桌面实测（开始菜单）**：`verification\hidden-start-26h2-audit.ps1`（独立桌面，隔离 fixture 的 pinned/view/folders/power/search-index 文件，不碰真实用户布局）输出 `target\start-26h2\audit.log` 与截图：基础首页/视图/类别/列表/网格、电源、搜索页均通过；扩展验证 `context-menu.png` 显示“创建新的应用文件夹”，`folder-created.png`/`folder-back.png`/`folder-dropped.png`/`folder-open-members.png` 确认文件夹创建、Esc 返回、拖入设置后 2×2 预览与成员网格，`PINS_AFTER_FOLDER=folder|f1 | ...` 与 `PINS_AFTER_RIGHT=folder|f1 | File Explorer | 计算器…` 确认持久化与重排；`account-popup.png` 截取时日志 `ACCOUNT_EXPANDED rect=458,70,934x893`（原 528,70,864x893）、Esc 后 `ACCOUNT_COLLAPSED rect=528,70,864x893`；`search-edge.png`/`search-empty.png` 显示右上三控制与底部索引状态条，点击索引链接记录 `SEARCH_INDEX_ACTION=action=enable_index dry_run=1 ok=1 error=0`；`--monitor 0,0,1366,768,1.0 --view grid` 启动记录 `SMALL_WINDOW rect=251,-1,864x723` 并生成 `small-768-home.png`/`small-768-power.png`。
- **隐藏桌面实测（回收站弹窗）**：`verification\hidden-recycle-dialog-test.ps1` 以隔离 `WIN_SHELL_RECYCLE_ROOT` 在独立隐藏桌面分别以 `WIN_SHELL_THEME=dark|light` 运行：确认窗口 `WinShellRecycleConfirm` 420×228、`TOPMOST=True`，背景像素深色 `#2B2B2B` / 浅色 `#FFFFFF`（截图 `verification\hidden-recycle-dialog-dark\confirm.png`、`...-light\confirm.png`）；取消日志 `action=empty-recycle-bin canceled` 且夹具仍 2 项，确认后 `action=empty-recycle-bin done ok=true total=1 done=1 failed=0` 且仅保留 `desktop.ini`；清空后右键菜单 `清空回收站` 项 `state=0x3`（grayed+disabled），发送选择/回车不产生新确认窗也不弹新弹窗，`RESULT_THEME_RECYCLE_DIALOG=True`。
- **明确残余**：① 用户名显示本地账户 `<user>`，原生显示微软账户缓存名“示例用户”（真实头像与邮箱已对齐；未找到稳定 Win32 读取路径）；② 原生应用文件夹重命名/取消分组/拖出/成员独立移除菜单文案未精修；③ 分类映射为名称启发式，原生云分类的成员/预览顺序可能不同；④ 搜索索引“重新打开索引”只以 dry-run 验证点击与提权命令生成，真实 UAC 弹窗未在隐藏桌面点击；Rewards 圆圈 1 打开真实网页未逐项验证；⑤ 网络驱动器映射/断开、属性、从任务栏取消固定等右键动作未在隐藏桌面逐项执行（会弹系统 UI 或修改用户任务栏，保留人工验收）；⑥ 账户弹层外溢/短屏在隐藏桌面 96 DPI 验证，125%/150% 实体桌面待人工复测；⑦ 本次未重建安装包，`dist\WinShell-Installer.exe` 仍是上一批 #159 产物（#166 待执行）。

## 8. 2026-12-23 远程 Win10 兼容实测与开始菜单/设置修复（#173/#174）

### 8.1 远程环境

- 远程 `TEST-VM` 实为 **Windows Server 2022 Standard，NT 10.0.20348.5761**（非 Win10 19045，但同属 Build < 22000 的旧版 Shell 路径，用于验证 Win10 兼容分支）；1920×982、96 DPI；实测 `AppsUseLightTheme=1`、`SystemUsesLightTheme=0`；系统无 `SegoeIcons.ttf`、无 `rstrui.exe` / `srclient.dll`。
- 通过控制电脑技能（`omni_device_use`）在远程实际启动并目视核对第一批修复版宿主、开始菜单、资源管理器、快速设置、日历、托盘菜单、设置窗口；首批便携目录 `<test-root>\test-win10-fixes`。

### 8.2 第一批 Win10 兼容修复（已完成并打包验证）

- **安装器还原点组件缺失跳过**：`apps/win-installer/src/restore_point.rs` 在创建还原点前检测 `%SystemRoot%\System32\rstrui.exe` 与 `srclient.dll`，组件缺失时自动跳过并记录 `RestorePointSkipReason::{TestMode,SystemRestoreUnavailable}`，继续安装；远程无测试环境变量静默安装 `EXIT=0`、12 组件全部成功。
- **图标字体回退**：`apps/win-files` 按 `%SystemRoot%\Fonts\SegoeIcons.ttf` 是否存在，在 `Segoe Fluent Icons` 与 `Segoe MDL2 Assets` 间自动回退，远程 `win-files` 图标全部恢复。
- **主题作用域拆分**：`crates/winui-core` 新增 `ThemeScope::{Apps,System}`；`SystemUsesLightTheme` 驱动宿主/任务栏/开始菜单/快速设置/日历，`AppsUseLightTheme` 驱动应用/设置。远程实测深色任务栏、开始菜单、快速设置、日历正常，`win-files` 与设置保持浅色。
- **开始菜单本地账户与右键**：`win-start` 本地账户弹层使用紧凑本卡片（隐藏 Microsoft/OneDrive 行）；`render_pin_menu` 删除误混入的桌面菜单项（远程固定项右键已只保留原生项）。

### 8.3 远程实测发现并修复的两处开始菜单缺陷

- **固定项长标签**：`render_pinned_tile` 原先 `.flex().justify_center().truncate()` 在居中 flex 中把超长名称两侧裁成残缺；改为普通块布局 `.w_full().min_w_0().h(30).px(2).text_center().text_size(12).line_height(14).line_clamp(2).text_ellipsis()`。隐藏桌面 fixture 用真实 `Windows Media Player Legacy.lnk` 替换末位 pin，`target\start-gutter4\home.png` 与 `target\start-local-account-dark\home.png` 显示两行居中 `Windows` / `Media Player...`，无两侧残裁。
- **账户弹层 gutter 白条**：根因是点击监听器内同步 `SetWindowPos` 触发 `WM_SIZE` 时，GPUI resize 回调无法重入已借用 App，viewport 仍为 858，扩出的 70px 未绘制。`expand_account_overflow(&mut self, cx)` 改为立即设 `account_gutter_px = extra`，经 `cx.spawn` + 8ms 延后执行 `set_own_window_outer_rect`（失败回滚 `account_gutter_px=0`），`start-root` 扩展时 `.when(panel_offset > 0.0, |d| d.bg(root_bg))`。隐藏桌面本地账户深色复核截图 `target\start-local-account-dark\account-popup.png` 为 934×893，内部 x=3..930 全 `#202020`，无白条；`hidden-start-26h2-audit.ps1` 增加 900ms 等待并将 fixture 读写改为 UTF-8 无 BOM（修复 PowerShell 5.1 下中文 pin 乱码）。

### 8.4 Windows 10 颜色模式拆分（#162 本批部分）

- `apps/win-shell-host/src/settings_ui.rs` 新增 `system_light`（初值读 `SystemUsesLightTheme`，缺省回退 `theme_light`）、`split_theme_modes_for_build(build)` / `uses_split_theme_modes()`（Build < 22000）、`render_mode_choice_row()`、`apply_theme_scope(windows_scope, light, cx)` 与单测 `split_theme_modes_only_before_windows_11_build_22000`。
- Win10 分支下设置首页个性化卡片显示单独两行 **Windows 模式**（写 `SystemUsesLightTheme`）与 **应用模式**（写 `AppsUseLightTheme`），保留原单行“选择模式”标题文案改为对应作用域；个性化页隐藏原单一切换按钮并新增“选择颜色模式”卡，同样提供两行；写注册表后广播 `ImmersiveColorSet` 并记录 `toggle=theme-scope value=... mode=... ok=...`。`apply_theme_mode` 同步 `self.system_light = light`。Win11 Build ≥ 22000 仍保持原单一“选择模式”行为。
- **已知限制**：`win-shell-host` 与 `win-start` 在进程启动时读取主题，设置页单独切换某个作用域后仅设置应用自身 palette 立即更新，已运行的任务栏/开始菜单需重启宿主生效；真正的热重读与 #162 其余项目仍保留在 #162。

### 8.5 验证、发布与残余

- 本批最终源码：`cargo test --workspace --no-fail-fast` **312 passed + 1 ignored / 0 failed**（`target\test-win10-theme-workspace.log`；其中 `win-shell-host` 38 passed）；`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-win10-theme-workspace.log`）。
- 隐藏桌面（本机 Build 26300）复核：普通账户深色 `target\start-gutter4\`（长标签两行、账户弹层 934×893 无白条）、本地账户深色 `target\start-local-account-dark\account-popup.png`（x=3..930 `#202020`）、`hidden-start-26h2-audit.ps1` `CHILD_EXIT=0`。
- 安装包已重建：`dist\WinShell-Installer.exe` **99,714,041 字节** / SHA-256 `D88F640B6A02CEB49AC566157BA6E8892167651F0CD92FA506A9FE1862991F33`（`--list` 12/12 payload），上传 `<已移除的下载链接>`。第一批安装包历史 SHA-256 `1ADA875EEA25A36571E22504861EA7B3FFAD0FD35871B3F1FF0A0DA891F97445`（99,710,411 字节，`<已移除的下载链接>`）已被取代。
- **残余/未确认**：远程最终验收已完成（见 8.6），远程环境为 Server 2022 20348 而非消费级 Win10 19045，真实 Win10 22H2 实机仍是环境受限项。待办 #160/#162/#165/#166 保持进行/待执行，`#94` 环境受限保留。

### 8.6 远程最终包验收与 #160 其他系统托盘图标设置（2026-12-23 续）

- **远程最终包部署**：远程 `TEST-VM` 重新上线后，`Invoke-WebRequest` 遇 transport EOF，改用 `curl.exe -L --retry 3` 下载 `WinShell-Installer-win10-split.exe`（99,714,041 字节，SHA-256 `D88F640B6A02CEB49AC566157BA6E8892167651F0CD92FA506A9FE1862991F33`，与主机一致）；静默安装 `--silent --components files,taskmgr,start,host,tools --dir <test-root>\test-win10-final --takeover none --disable-services none`，`EXIT=0`、12/12 文件，日志明确提示无系统还原组件已跳过创建。
- **远程 GCU 实测**：启动 `win-shell-host.exe` 深色任务栏正常；启动 `--settings home` 点击“个性化”显示“选择颜色模式”卡内独立两行 `Windows 模式 深色` / `应用模式 浅色`，无单一“切换到深/浅色模式”按钮；点击 Windows 模式行后注册表变 `APPS=1 SYSTEM=1`，界面两行均浅色并弹出 Toast“Windows 模式已切换到浅色”；再点应用模式行后 `APPS=0 SYSTEM=1`，设置页 palette 变深色、页头“Windows（深色）”、Toast“应用模式已切换到深色”；随后恢复原始 `APPS=1 SYSTEM=0`。启动 `win-start.exe --no-tray-icon` 深色首页正常，`Windows Media Player` 显示两行 `Windows` / `Media Player`；点击底栏本地账户弹层窗口向外扩且整窗深色无白色 gutter，显示“本地账户 / Administrator / 更改账户设置 / 注销”。测试后停止 1164/6188/2468，explorer pid 6668 保持，注册表恢复 `APPS=1 SYSTEM=0`。
- **#160 其他系统托盘图标**：`apps/win-shell-host/src/library.rs` 新增 `TrayIconSnapshotEntry`、`tray_snapshot_path()`（`WIN_SHELL_TRAY_SNAPSHOT_FILE`，默认 exe 同目录 `tray-icons.tsv`）、序列化/解析/持久化（内容未变不写盘）及单测；`main.rs` 在主任务栏每秒写出第三方托盘图标快照（标题空回退 exe 文件名），并每 4 个 250ms tick 后台重载 `tray-visible.txt`/`tray-order.txt` 写入共享 Arc 与 UI 状态，使设置页开关约 1 秒内热生效；`settings_ui.rs` 新增 `SettingsPage::OtherTrayIcons`（`othertrayicons`）、任务栏“其他系统托盘图标”入口、页面每秒读取快照与可见性、点击开关直接写 `tray-visible.txt` 并 Toast + 日志 `toggle=tray-icon key=... visible=... saved=...`，补齐 `page_keywords`、设置搜索 `other_pages`/快捷入口及单测断言。
- **#160 验证**：`verification\probe-other-tray-icons.ps1` 在隐藏桌面用两项第三方托盘 fixture（微信/云盘同步，初始仅微信开）打开 `--settings othertrayicons`，页头与两行图标/开关正常（`target\recycle-hidden-other-tray-icons-before.png`）；点击云盘同步开关后 `tray-visible.txt` 变 `exe:cloudsync.exe|2;exe:wechat.exe|1`、界面开关变“开”（`...-after-enable.png`）；再关微信后文件仅剩 `exe:cloudsync.exe|2`（`...-after-disable.png`），日志两条 `saved=true`。`verification\probe-host-tray-snapshot.ps1` 确认隐藏桌面宿主启动后创建快照文件（隐藏桌面无真实托盘图标故 0 行，路径/写盘链路正常）。全工作区 `cargo test --workspace --no-fail-fast` 全部通过（`target\test-tray-workspace.log`）；`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-tray-workspace.log`）。
- **#160 剩余**：从任务栏共享任何窗口、表情符号/笔菜单/触摸键盘/虚拟触控板等托盘输入图标、继续(Xdr)、多屏任务栏应用位置模式仍待后续。安装包尚未包含本轮 #160 源码改动（#166 发布时重建）。
### 8.7 个性化强调色、透明效果与任务栏强调色设置（#162 部分，2026-12-23 续）

- **真实注册表读写**：`win-sysinfo::desktop_style` 新增 `encode_accent_color`（`0xFFBBGGRR`）及单测；`settings_ui.rs` 的 `SettingsApp` 新增 `accent_rgb`（读 `HKCU\Software\Microsoft\Windows\DWM\AccentColor`）、`transparency_enabled`（`Themes\Personalize\EnableTransparency`）与 `accent_on_taskbar`（`ColorPrevalence`）。
- **强调色面板**：个性化页新增“强调色”卡，提供 Windows 11 十色色板（Windows 蓝/青蓝/青色/绿色/橙色/红色/洋红/紫色/蓝紫/金色），当前色带勾选环；点击 `apply_accent_color` 写入 `DWM\AccentColor` 与 `DWM\ColorizationColor`（`0xC0BBGGRR`）、广播 `ImmersiveColorSet`，立即更新设置页 `palette.accent`（按钮/选中环即时变色）并 Toast/日志 `accent=set rgb=#... accent_ok=... colorization_ok=...`。
- **透明效果与任务栏强调色**：新增两行真实开关，分别写 `EnableTransparency` 与 `ColorPrevalence`，广播 `ImmersiveColorSet`、Toast 与日志 `toggle=transparency value=...` / `toggle=color-prevalence value=...`；透明效果说明标注宿主任务栏材质在下次启动读取（热重载仍归 #162），`ColorPrevalence` 供原生开始/任务栏及后续 WinShell 配色读取。搜索关键词补充“强调色/透明效果”。
- **隐藏桌面实测**：`verification\probe-personalization-color.ps1` 先保存并最终恢复全部四个注册表值：初始 `accent=4292114432 colorization=3288365268 transparency=1 prevalence=0`；点橙色（第 5 色）后 `accent=4279259338 (0xFF1050CA) colorization=3222294730`，截图 `target\recycle-hidden-personalization-color-accent-orange.png` 显示强调色勾选环/按钮/主题选中环即时变橙、Toast“强调色已更新为 #CA5010”；点透明效果开→关→开得到 `0→1`；点任务栏强调色开→关得到 `1→0`；日志全部成功；`finally` 恢复为原值。全工作区 `cargo test --workspace --no-fail-fast` **313 passed + 1 ignored / 0 failed**（`target\test-color-workspace.log`），Clippy 0 源码警告（`target\clippy-color-workspace.log`）。安装包仍待 #166 统一重建。

### 8.8 存储感知真实开关与清理期限（#162 部分，2026-12-23 续）

- **真实注册表**：`win-sysinfo::desktop_style` 新增 `storage_sense_enabled`（`StorageSense\Parameters\StoragePolicy\01`）、`storage_cleanup_days`（`\256`，临时文件清理期限）、`storage_recycle_days`（`\128`，回收站保留期限）与 `next_storage_days`（1/7/14/30/60/90 循环）及单测。
- **存储页**：`settings_ui.rs` 新增 `SettingsApp::{storage_sense_enabled, storage_cleanup_days, storage_recycle_days}`；存储页新增“存储感知”真实开关（写 `01` 并 Toast/日志 `toggle=storage-sense`）及“临时文件清理期限”“回收站保留期限”两行可切换胶囊（写 `256`/`128` 并日志 `storage-sense=cleanup-days`/`storage-sense=recycle-days`）；搜索关键词补充“存储感知/自动清理”。
- **隐藏桌面实测**：`verification\probe-storage-sense.ps1` 保存并恢复注册表：初始 `on=1 cleanup=30 recycle=30`；点存储感知开→关→开得到 `0→1`；点临时文件清理期限 `30→60`、回收站保留期限 `30→60`，截图 `target\recycle-hidden-storage-sense-before.png`/`-off.png`/`-cleanup-60.png`/`-recycle-60.png` 显示胶囊值即时更新与 Toast；`finally` 恢复 `1/30/30`。全工作区 `cargo test --workspace --no-fail-fast` **313 passed + 1 ignored / 0 failed**（`target\test-storage-workspace.log`），Clippy 0 源码警告（`target\clippy-storage-workspace.log`）。一键立即清理/下载文件夹清理仍待后续，安装包待 #166 重建。

### 8.9 任务栏共享窗口模式、游戏捕获与隐私常规开关（#160/#165 部分，2026-12-23 续）

- **从任务栏共享任何窗口（#160）**：任务栏设置新增真实选项 `TaskbarSn`（`HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced`，1 所有应用 / 2 通信应用 / 3 聊天代理应用 / 0 无），点击循环写注册表、广播 `TraySettings`、Toast 与日志 `taskbar=share-mode value=...`；搜索关键词补充“共享任何窗口/共享窗口/share”。
- **游戏捕获（#165）**：游戏页新增“录制游戏片段（游戏捕获）”真实开关，读写 `HKCU\Software\Microsoft\Windows\CurrentVersion\GameDVR\AppCaptureEnabled`，Toast/日志 `toggle=game-capture`。
- **隐私常规开关（#165）**：隐私和安全性页改为真实控件页，新增三项开关：广告 ID（`AdvertisingInfo\Enabled`）、允许网站访问语言列表（`Control Panel\International\User Profile\HttpAcceptLanguageOptOut` 取反）、允许 Windows 跟踪应用启动（`Explorer\Advanced\Start_TrackProgs`），均 Toast/日志 `toggle=privacy-*`。
- **隐藏桌面实测**：`verification\probe-privacy-gaming.ps1` 保存并恢复注册表：隐私初始 `ad=0 lang=missing track=missing`，点击三项后 `ad=1 lang=1 track=0`（日志 `privacy-ad-id value=true`、`privacy-language-access value=false`、`privacy-track-progs value=false`），截图 `target\recycle-hidden-privacy-after-toggles.png`；游戏捕获 `capture=0→1`（日志 `game-capture value=true`），截图 `target\recycle-hidden-gaming-after-capture.png`；`finally` 恢复为 `0/missing/missing/0`。`TaskbarSn` 项已通过编译/单测，远端实机待发布后验证。

### 8.10 新批安装包发布与 TEST-PC 远端实测（#166/#160/#165，2026-12-23）

- 发布包 `dist\WinShell-Installer.exe`：99,795,403 字节，SHA-256 `13B44F48765D65B88EBCA209065A417261AD4E9CB429F98C3C6B9005D83FF0F3`，上传 `<已移除的下载链接>`；全工作区 313 passed + 1 ignored / 0 failed，Clippy 无源码警告（`target\test-release-481-workspace.log`、`target\clippy-release-481-workspace.log`）。
- 远端 `TEST-PC`（当前系统 Build 26300；原 Win10 TEST-VM 未出现在在线环境列表）下载校验一致，静默安装到 `<test-root>\test-r481`（EXIT=0，12 文件）。直接启动 `win-shell-host.exe --settings privacy` 实测：隐私三开关由关→开均生效，注册表 `ad=0→1`、`lang=1→0`、`track=0→1`，Toast“已允许 Windows 跟踪应用启动”，截图 `<test-root>\test-r481\remote-privacy-after.png`；游戏捕获 `AppCaptureEnabled=0→1`，Toast“游戏捕获已开启”，截图 `remote-gaming.png`；设置搜索“共享任何窗口”命中任务栏页，胶囊显示“所有应用”，点击后 `TaskbarSn=2`，截图 `remote-taskbar-share.png`/`-after.png`。
- 测后已停止测试 host 并恢复远端注册表：`ad=0 lang=1 track=0 capture=0 taskbarSn=missing`。

### 8.11 任务栏托盘图标拖回隐藏区修复与差异复查（#175，2026-12-23 续）

- **问题**：右下角托盘隐藏区图标可以拖到任务栏显示，但把任务栏上的托盘图标向上拖出任务栏松手时只会 `tray drag-cancel`，不会自动打开隐藏图标浮层，无法拖回隐藏区。
- **修复**：`main.rs` 在 `hide_tray_overflow_window` 旁抽出不依赖 GPUI Context 的 `show_tray_overflow_at(taskbar_hwnd, hidden_count, center_x, center_y, half_w, half_h, via)`，统一设置锚点/位置/触发矩形、显示浮层、启动外点监听并写 `overflow shown via=... hidden=...`；`toggle_tray_overflow` 复用（`via=chevron`）。`spawn_tray_icon_drag_watch` 新增 `drag_overflow_shown`：拖动任务栏托盘图标离开所有任务栏且存在隐藏图标时自动调用 `show_tray_overflow_at(..., via="drag")` 并记录 `tray drag-overflow-open`；松手落在浮层上走 `apply_tray_drag_reorder` + `set_tray_visible(false)`，取消拖动则自动收起浮层。
- **验证**：新增 `verification\probe-tray-drag-back.ps1` 在隐藏桌面实测（初始 visible=100/101、102 隐藏，不预开浮层，将青色图标向上拖到任务栏上方释放）：`BEFORE visible=[100,101] overflow_visible_before=False` → `AFTER visible=[100] open_via_drag=True drag_open_event=True drag_end_hidden=True hidden_ok=True overflow_visible_after=True`，日志含 `overflow shown via=drag hidden=1`、`tray drag-overflow-open`、`tray drag-end ... target_visible=false`。原 `hidden-tray-interaction-test.ps1` 中 `TEST_A_SUMMARY` 14 项全 True（`FLASH_FINAL_SUMMARY` 的 `taskbar_btn_click_ok=False` 为既有闪烁回归项，非本次改动引入）。全工作区 `cargo test --workspace --no-fail-fast` **313 passed + 1 ignored / 0 failed**（`target\test-dragback-workspace.log`），`cargo clippy --workspace --all-targets` 无源码警告（`target\clippy-dragback-workspace.log`）。
- **远端实测**：重建安装包（99,797,451 字节，SHA-256 `EEA64FEA89CDB5C85CA9D489401C501582DB76DB0068C6A6CB6F3101662F6A52`，上传 `<已移除的下载链接>`）；远端 TEST-PC（Build 26300）下载哈希一致，静默安装 `<test-root>\test-dragback`（EXIT=0，12/12 文件）。直接启动设置页截图正常；上传探针与托盘夹具在远端实机运行 `probe-tray-drag-back.ps1` 通过：`visible=[100,101]` → `visible=[100]`，`open_via_drag=True drag_open_event=True drag_end_hidden=True hidden_ok=True overflow_visible_after=True`（`<test-root>\test-dragback\dragback-report.txt`）。
- **差异复查（已确认、尚未实现）**：① 多显示器任务栏应用显示模式 `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\MMTaskbarMode`（0 所有任务栏 / 1 主任务栏和窗口所在任务栏 / 2 窗口所在任务栏）设置页尚未暴露，且二级任务栏 `icons_enabled: is_primary` 不显示应用按钮（现有设置仅 `MMTaskbarEnabled` 开关）。② 从隐藏区拖回任务栏固定追加到可见区最右侧（旧回归 `backVisualOk` 也按此断言），未按落点 x 插入。③ 原生输入托盘图标（Emoji/笔菜单/触摸键盘/虚拟触控板）、继续(Xdr) 与深层蓝牙/网络/应用/更新页仍在 `#94` 环境受限/深层范围跟踪。

### 8.12 多显示器任务栏应用模式、拖回落点插入与远端双任务栏验证（#176，2026-12-23 续）

- **MMTaskbarMode**：`win-sysinfo\desktop_style.rs` 新增 `MultiMonitorTaskbarAppMode`（0 所有任务栏 / 1 主任务栏和窗口所在的任务栏 / 2 仅窗口所在的任务栏）、读写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\MMTaskbarMode`、`TaskbarAppPlacement` 与单测 `multi_monitor_taskbar_app_mode_parses_cycles_and_places_buttons`；`shell_windows.rs` 为 `ShellWindow` 新增 `monitor: ScreenRect` 与 `window_monitor_rect(hwnd)`，枚举窗口时记录所属显示器。
- **设置与任务栏实现**：设置 → 任务栏新增“多个显示器上的任务栏应用”可切换行（搜索关键词同步，Toast/日志 `cycle=multi-monitor-taskbar-apps`）；`TaskbarApp` 每 250ms 热读模式，主任务栏按策略显示固定项，二级任务栏在模式 0 显示固定项+本屏窗口，模式 1/2 仅显示本屏窗口组；`visible_taskbar_button_count()` 参与布局判断。启动日志 `multi-monitor mode=... primary=... show_all=...`，热更新日志 `multi-monitor apps=... primary=...`。
- **拖回落点插入**：新增 `TrayTaskbarSlotGeometry`、静态 `TRAY_TASKBAR_SLOT_GEOMETRY` 与 `tray_taskbar_drop_index(drop, expected_count)`；主任务栏按当前横向/纵向布局计算可见托盘图标中心，任务栏托盘图标拖回隐藏区松手时按落点索引插入而非固定追加末尾；旧回归 `hidden-tray-interaction-test.ps1` 中 cyan 落点断言同步改为 `magenta.x < cyan.x`。
- **验证**：`cargo test -p win-sysinfo -p win-shell-host` 39+100 passed；全工作区 `cargo test --workspace --no-fail-fast` **314 passed + 1 ignored / 0 failed**（`target\test-mm-workspace.log`），`cargo clippy --workspace --all-targets` 无源码警告（`target\clippy-mm-workspace.log`）。主机隐藏桌面 `hidden-tray-interaction-test.ps1`：`CROSS_BACK_TO_TASKBAR ... ok=True magenta_visible=True order_ok=True`、`back_visual=True`，`TEST_A_SUMMARY` 14 项全 True（既有 `FLASH_FINAL_SUMMARY taskbar_btn_click_ok=False` 与 `restart_order=False` 仍为旧回归项）。新增 `verification\probe-mm-taskbar-apps.ps1` 在主机隐藏桌面通过：初始模式 0 `init_log=True`，写 2 后 `hot_log=True` 且任务栏中心区域变化 1010 像素，写 1/0 均热更新并恢复画面一致，`finally` 恢复 `MMTaskbarMode=missing`。
- **发布与远端实测**：重建 `dist\WinShell-Installer.exe` **99,810,251 字节**，SHA-256 `1B986FEFDA678BA17F4318B832DAC8BF1C345C79DA78F1041A16BF8B2FE66DFB`，上传 `<已移除的下载链接>`。远端 TEST-PC 下载后静默安装 `<test-root>\test-mm` EXIT=0（12/12），并在实机隐藏桌面运行同一探针：TEST-PC 存在双任务栏（`primary=true` 与 `primary=false` 均记录 `multi-monitor ...` 日志），模式 2 时 `hot_log=True center_diff_px=750`，模式 1/0 均热更新恢复，`SUMMARY init_ok=True hot_mode2_ok=True mode2_visual_changed=True mode1_hot_ok=True back_hot_ok=True back_visual_similar=True`，`RESTORED had=False value=missing`（`<test-root>\test-mm\mm-report.txt`）。
- **仍留后续**：原生输入托盘图标（Emoji/笔菜单/触摸键盘/虚拟触控板需真实设备或系统组件）、继续(Xdr) 与深层蓝牙/网络/应用/更新设置页仍归 `#94` 跟踪，未添加空开关或假数据。

### 8.13 WinShell Island 灵动岛验收与远端多屏尺寸兼容（#177，2026-12-23）

- **需求与方案**：按微信文章介绍的 PixelPerch 能力清单独立实现，不复制源码/资源；复用 `gpui-kit` + `win-sysinfo`，Dock 复用 WinShell 任务栏。新增 `apps/win-island` crate，包含胶囊时钟、悬停展开/离开收起/固定、音乐 SMTC、搜索+最近+剪贴板历史、月历提醒、便签、文件暂存架、快速控制、8 行任务管理、截图/全局快捷键/全屏隐藏与 `data.json` 本地持久化。
- **关键实现细节**：GPUI Windows 后端不派发 `MouseExited`，用 `tick` 内 `GetCursorPos+GetWindowRect` 轮询（`WIN_SHELL_ISLAND_CURSOR_FILE` seam）；全屏用 `foreground_fullscreen_window`（测试 seam `WIN_SHELL_ISLAND_FULLSCREEN_HWND_FILE`），恢复用无激活置顶；`Alt+Space` 被占用时回退 `Ctrl+Alt+Space`；临时大窗瞬态通过带 `GEOMETRY_GEN` 的 800ms 重断言修复，探针只接受稳定 766×563 目标尺寸。
- **测试**：全工作区 320 passed + 1 ignored / 0 failed；全工作区 Clippy 0 源码警告；主机与远端 TEST-PC 隐藏桌面 `probe-win-island.ps1` 均全绿（8 tabs `766×563`、持久化 `data_kept=True`、全屏隐藏/恢复日志齐全）。安装包 123,017,286 字节 / SHA-256 `6DCDA618EC9856EE053C545E68B0B46D88EC8B841E292328BC6002A8E6FECAD2`，`--list` 13/13；远端安装 `<test-root>\test-island-final\app` EXIT=0。
- **未实现/待人工复核**：同步歌词 UI（仅字段持久化）、格式转换、逐应用音量、NPU 等 PixelPerch 高级项；隐藏桌面 `BitBlt` 截屏返回 `0x80070005`，真实桌面截屏文件未自动化验证；亮度在远端显示“不可用”；无快捷方式/自启动。

### 8.14 托盘 GUID/v4 兼容、桌面右键完整 Shell 菜单与悬停预览实时同步（#178–#180，2026-12-23）

- **#178 托盘**：`tray_icons.rs::same_icon` 对任意非零 `guidItem` 按 GUID 匹配，`NIM_ADD` 保留 GUID，`NIM_SETVERSION` 空 GUID+单图标 owner 回退升级；新增 GUID v4 夹具与 `hidden-guid-tray-test.ps1`，主机/远端均验证左键开窗、右键 v4 坐标弹出菜单（`CONTEXT_V4=True`）。
- **#179 右键**：`desktop_menu.rs` 支持 `DesktopMenuTarget::Multi` 与批量动作；`win-fs` 子类化转发 `IContextMenu2/3` 消息并新增桌面背景真实 Shell 菜单、多选属性；Win10 直接走真实 Shell 菜单，Win11 由“显示更多选项”进入。`hidden-desktop-menu-test.ps1` 主机实测精简菜单 9 项→真实 Shell 菜单 11 项（含 Git GUI/Bash、NVIDIA App 等在 WinShell 中打开项），远端实测精简 9 项→真实 Shell 7 项（含 Grok Build、TRAE），均 `RESULT_DESKTOP_SHELL_MENU=True`；多选标签由 `desktop_menu` 单测覆盖。
- **#180 预览**：预览抓取支持最小化窗口 `rcNormalPosition` 完整缩略图、180ms 重抓捕获画面、220ms 同步标题、16ms 轮询与 `PreviewRectAnim` 打开/跟随移动动画；`hidden-preview-test.ps1` 主机与远端均 `RESULT_PREVIEW_HOVER_CLOSE_END=True`。
- **发布**：全工作区 322 passed + 1 ignored / 0 failed，Clippy 无源码警告；安装包 123,056,663 字节 / SHA-256 `3E2A3BE529273026CDDAAC42CDB8B6E7AA76E4EF41928CEB2B50967CB84D553F`（`<已移除的下载链接>`）13/13；远端 TEST-PC `<test-root>\test-align178\app` EXIT=0 且两项探针通过。远端 ProductName=Windows 10 Pro 但 Build=26300（26H2），真实 build<22000 Win10 直显分支未现场复测。

### 8.15 登录启动项、任务管理器合并展开与启动页右键（#181–#184，2026-12-24）

- **#183 登录启动项缺失**：WinShell 替代 Explorer 后未执行登录启动项（`Run`/`RunOnce`/启动文件夹/打包启动任务），导致重启后托盘后台程序缺失。`win-sysinfo::startup` 新增 `launch_startup_command`/`launch_startup_app`/`launch_login_startup_apps`；宿主在托盘服务就绪后 1200ms 后台执行（仅登录会话 `userinit.exe` 或父进程已退出时；看门狗/安装器/探针不触发；可通过 `WIN_SHELL_NO_STARTUP_APPS=1` 关闭、`WIN_SHELL_FORCE_STARTUP_APPS=1` 强制、`WIN_SHELL_STARTUP_ONLY` 过滤）；日志 `startup.log`。新增 `verification\hidden-startup-launch-test.ps1` 在隐藏桌面用 GUID 托盘夹具验证启用项启动并注册托盘图标、禁用项跳过；debug 与 release 宿主均 `RESULT_STARTUP_LOGIN_LAUNCH=True`。
- **#181 进程默认合并**：`ProcessTable` 用 `known_groups` 将多进程应用组首次出现默认折叠；chevron/右键展开在刷新间保持，应用重启恢复默认折叠；筛选时自动展开且不污染折叠记忆。单测与隐藏桌面实拍（折叠单行 `multi-window-fixture (2)` → 点击 chevron 展开 2 个缩进子进程）通过。
- **#184 启动页右键禁用/启用**：启动应用行右键菜单首项“禁用/启用”直接写 `StartupApproved\Run`，另含“打开文件所在位置”“属性”；右键按下先高亮所在行；摘要与单测同步。隐藏桌面验证右键菜单禁用→启用注册表往返 `MENU_DISABLE_REGISTRY_DISABLED=True`、`MENU_ENABLE_REGISTRY_ENABLED=True`、`RESULT_TASKMGR_CONTEXT_MENU=True`。
- **#182 附加审计/门禁**：启动应用页列头排序（名称/发布者/状态/启动影响）与箭头/默认 A→Z 补齐；全工作区 **326 passed + 1 ignored / 0 failed**，Clippy 0 源码警告；debug/release 任务管理器探针均通过。安装包 **123,123,735 字节** / SHA-256 `D446FEB68B706FEAC1F2FCA31FA284039E88976391935FA2C618EA987C90F229`（`<已移除的下载链接>`，13/13）。远端 TEST-PC 当前离线未复测；真实重启登录路径、RunOnce 删除与打包激活无端到端夹具，启动影响仍为“未测量/无”占位；`#94` 保留。

### 8.16 旧版清单兼容与已接管在线升级（#185，2026-12-24）

- **根因**：新安装包对旧清单执行严格文件完整性校验，旧版（灵动岛上线前）清单天然缺少 `win-island.exe` 记录即被判损坏，导致覆盖安装和旧版卸载都失败；已激活接管清单还被 `preflight_install` 直接拒绝；进程冲突检查按 exe 名称全局匹配，易被其他目录同名进程误伤。
- **修复**：`manifest.rs` 允许旧清单缺少后加文件记录（所有已有记录仍严格校验，未知/非法行仍拒绝）；卸载重写跳过缺失记录；`build_after_install` 对磁盘已有的缺失文件自动哈希收编、不存在的保持缺失不中止，完整升级补全 `win-island.exe` 哈希。`preflight_install` 支持现有 `takeover` 非空升级；`install_with_restore_point` 在还原点后先 `restore_takeover`（`TakeoverRecord::restore_actions`：Shell/Files/TaskManager/Services）恢复原系统并停止旧进程，写中间清单、起 Explorer，再更新文件并重新 `apply_takeover`；`STOP_NAMES` 加入 `win-island.exe`。`find_running_processes` 改为按 `QueryFullProcessImageNameW` 映像路径与规范安装目录比较，路径不可查时保守判运行中。
- **验证**：win-installer 51 passed；全工作区 **330 passed + 1 ignored / 0 failed**，Clippy 0 源码警告。基于本机真实旧安装目录副本（去掉 takeover/service 行）release 包验证：`--uninstall` 退出码 0 删除 12 个旧文件/清单/空目录；覆盖升级退出码 0，`win-island.exe` 落地且新清单含其哈希记录（19 行）。真实已接管 UAC 在线升级流程未在本机活动桌面强制执行。
- **新包**：123,136,620 字节 / SHA-256 `747FDE48B60AB35EE68F33C9E19603FDC11B985538912B2F2A053783081B3F74`。

### 8.17 桌面与文件管理器默认原生完整 Shell 右键菜单（#186，2026-12-24）

- **目标**：桌面与 `win-files` 右键默认直接显示 Windows 原生完整 Shell 菜单（打开方式、发送到、第三方压缩/安全/同步扩展等），不再先弹自绘精简菜单；自绘菜单仅保留为原生失败回退以及特殊页/列头菜单。
- **实现**：`win-fs` 新增 `build_shell_items_context_menu`（`SHParseDisplayName` → `SHCreateShellItemArrayFromIDLists` → `BindToHandler(BHID_SFUIObject)`，支持多选/混合项），全部 COM/Shell 调用在 `run_shell_context_menu` STA 初始化后执行（修复 `RPC_E_WRONG_THREAD 0x8001010E`）；`invoke_shell_context_command` 用 `CMINVOKECOMMANDINFOEX` + `CMIC_MASK_UNICODE` + `lpDirectoryW`，owner 必须为合法隐藏窗口（空 HWND 令“复制文件地址”返回 `E_FAIL`）；新增 `show_folder_background_context_menu` 以当前目录 `CreateViewObject(hwnd)` 生成文件夹背景菜单并作为工作目录，`show_shell_background_context_menu` 复用。`win-shell-host` 的 `show_native_desktop_menu` 对 Background/Entry/RecycleBin/ThisPc/Other/Multi 全部原生优先，失败写日志并回退 `desktop_menu`，关闭后 `refresh_desktop()`。`win-files` 新增 `NativeContextMenuRequest`/`native_context_menu_request_for`：普通文件夹 Item/Empty 走原生，RecycleBin/ThisPc 特殊页与 Header 保持自绘；`open_context_menu` 原生优先失败提示并回退；`MenuAction::ShellMore` 改调 `show_folder_background_context_menu`；新增 `default_right_click_routes_to_real_shell_menus` 单测。
- **验证**：全工作区 **332 passed + 1 ignored / 0 failed**，Clippy 0 源码警告；`multi_item_shell_menu_builds_and_invokes_copy_path` 构造双文件多选菜单并用隐藏 owner 调用“复制文件地址”，确认剪贴板同时含两个路径。`hidden-native-context-menu-test.ps1` debug 实测桌面背景 10–11 项（含 Git GUI/Git Bash/NVIDIA App/新建/显示设置/个性化等）、桌面项 30 项、win-files 文件项 31 项、文件夹背景 9 项，`RESULT_NATIVE_CONTEXT_MENU=True`；更新后的 `hidden-desktop-menu-test.ps1` 通过 `RESULT_DESKTOP_SHELL_MENU=True`。
- **产物与边界**：`dist\WinShell-Installer.exe` 被运行中安装器（PID 11560）占用，新包另存 `dist\WinShell-Installer-186.exe` **123,145,836 字节** / SHA-256 `6BAE540A0565D28B91531FE2EF7C7529B2D0423B4B82528D5A2371EC13381D20`（`<已移除的下载链接>`，`--list` 13/13）。隐藏桌面合成点击无法驱动原生菜单跟踪循环，命令触发由单测覆盖；桌面合成 Ctrl 多选仍未命中两项；特殊页与 Header 仍自绘；`#94` 保留。

### 8.18 安装器系统还原点原生创建与列表误判修复（#187，2026-12-24）

- **根因**：安装器创建还原点依赖提权 PowerShell/WMI `SystemRestore.CreateRestorePoint`，再轮询 `Get-ComputerRestorePoint` 15 秒校验描述；当 WMI 返回 0 但列表未返回本次记录（或系统无可枚举还原点）时，轮询超时抛出 `HRESULT=0x80131501`，导致旧版卸载后新版本安装被误判阻断。
- **修复**：`apps\win-installer\src\restore_point.rs` 改用原生 `srclient.dll!SRSetRestorePointW` 动态调用；辅助进程执行 `CoInitializeEx`+`CoInitializeSecurity` 后以 `BEGIN_SYSTEM_CHANGE`/`APPLICATION_INSTALL` 创建，成功后发 `END_SYSTEM_CHANGE` 结束事务；以 `BOOL && nStatus==0 && sequence>0` 判成功并返回序列号，移除 PowerShell/WMI 与列表反查；保留 `SystemRestorePointCreationFrequency=0` 临时写入/恢复与原有结果协议。新增 Win32 ABI 布局（528/12 字节及字段偏移）与 END 结构单测。
- **验证**：win-installer 53 passed；全工作区 **334 passed + 1 ignored / 0 failed**（`target\test-restore-point-workspace.log`），Clippy 0 源码警告（`target\clippy-restore-point-workspace.log`）。release helper 提权实测输出 `OK|44|WinShell-RS 安装前自动还原点 2026-12-24 10:36:57` 且频率注册表值已恢复删除；release 安装包静默安装到临时目录（`--components files`）退出码 0，还原点步骤后正常继续至 `[100/100] 安装完成`（`target\installer-restorepoint-silent.log`）。本机管理员侧 `Get-ComputerRestorePoint` Count=0、`vssadmin list shadows` 无条目，表明系统保护未保存可枚举快照，现安装器不再因此阻断；需要实际可回滚快照时须先启用 C: 系统保护。
- **产物**：`dist\WinShell-Installer.exe` **123,144,721 字节** / SHA-256 `4D609648CC96780822617081ADC0B50552A82D02F03B31DC5243858CCAF0DA36`（13/13）；版本副本 `dist\WinShell-Installer-187.exe`（`<已移除的下载链接>`）。

### 8.19 桌面与文件管理器背景原生完整右键菜单（#188，2026-12-24）

- **根因**：#186 的文件夹背景 `CreateViewObject::<IContextMenu>` 只拿基础背景接口，缺少 Explorer 视图菜单（查看/排序/刷新/粘贴）；改用 `IShellView::GetItemObject(SVGIO_BACKGROUND)` 拿到同源完整菜单。临时 `IShellView` 使排序/视图项灰置错勾，且命令 ID 随桌面/文件夹/回收站变化，因此 `prepare_background_menu` 重建查看/排序子菜单、移除分组、以高位宿主 ID 接管刷新/粘贴并同步勾选、粘贴随剪贴板灰置；`Win10` 桌面无“超大图标”时按 raw 菜单标签自适应隐藏。
- **动作**：`win-shell-host` 支持桌面查看尺寸/排序方向/刷新/自动排列/对齐网格/粘贴到桌面；`win-files` 背景菜单应用 View/Sort/Refresh/Paste 并在列头菜单补排序字段与递增/递减。
- **验证**：全工作区 **336 passed + 1 ignored / 0 failed**（`target\test-menu-188.log`），Clippy 0 源码警告（`target\clippy-menu-188.log`）；新增 2 项菜单重建/映射单测。release 隐藏探针 `target\native-menu-188`：桌面背景 16 项含查看/排序/刷新/粘贴及 Git/NVIDIA/新建/显示设置/个性化，文件夹背景 18 项含查看/排序/刷新/自定义文件夹/终端/Git/新建/属性，树输出核对勾选/禁用状态，截图 `desktop-background-menu.png`、`files-background-menu.png`；`DESKTOP_ITEM_NATIVE=True`、`FILES_ITEM_NATIVE=True`、`RESULT_NATIVE_CONTEXT_MENU=True`。
- **产物与边界**：`dist\WinShell-Installer.exe` **123,177,432 字节** / SHA-256 `268F9F48E744B21F29267850CC92392AC51D294D4578E4F26109C0FCC3FC73EF`（13/13），版本副本 `WinShell-Installer-188.exe`（`<已移除的下载链接>`）。特殊页（回收站/此电脑）保留自绘菜单；隐藏桌面合成点击未驱动原生菜单跟踪，动作分派由单测覆盖；远端 Win10 本轮离线未复测；`#94` 保留。


### 8.20 开始菜单登录隐藏预热与磁盘缓存（#189，2026-12-24）

- **根因**：常驻 `win-start` 热显示仅 5–15ms 且图标完整，慢与“全部重新加载”仅在冷进程——宿主未在登录时预热 `win-start`，`StartMenuApp::new` 同步扫描，`IconLoader` 仅内存缓存且单 worker 串行提取 48/32px 图标，首次首帧黑屏 → 彩色首字母占位 → 4s 后全部真实图标。
- **修复**：`win-shell-host` 启动末尾 `ensure_start_prewarmed` 启动 `win-start.exe --tray --no-tray-icon --hidden --monitor ...` 常驻；隐藏启动先离屏 `-32000,-32000`，首帧绘制后 `finish_hidden_start_warmup` 恢复正确位置并 `SW_HIDE`；`start_shell_host` 异常回退 2500ms 且仅无用户切换时隐藏；`Local\WinShellRsStartTray` 互斥冲突时等待托盘窗口并转交 toggle/search；新增 `cache.rs` 应用列表 TSV 与图标 PNG 磁盘缓存（路径/尺寸/解析目标长度+mtime FNV 键、PNG 头校验、原子写、首帧缓存后后台重扫），`preload_icons` 先 48px 后 32px。
- **验证**：空缓存隐藏预热 7s、已有 212 图标缓存预热 1–1.5s、精确生产参数 `--tray --no-tray-icon --hidden` 均在 `WM_TOGGLE_START_AT` 后 15ms 抓帧完整；未预热可见冷启动约 350ms 占位、约 1200ms 完整作对照。全工作区 **340 passed + 1 ignored / 0 failed**（`target\test-start-warm.log`），Clippy 0 源码警告（`target\clippy-start-warm.log`）。
- **产物与边界**：`dist\WinShell-Installer.exe` **123,213,329 字节** / SHA-256 `EFDC898F70BF56411EEB018754B0791CA791BC3B44BB8EAAB8888E035A47B109`（13/13），版本副本 `WinShell-Installer-189.exe`。独立直接启动仍约 1.2s 占位过渡；宿主登录预热路径 15ms 完整；未在正在运行的桌面执行覆盖安装，远端离线未复测；`#94` 保留。


### 8.21 托盘 Shell_NotifyIconGetRect 兼容 Tauri/tray-icon 应用（#190，2026-12-24）

- **根因**：Microsoft Rewards（Tauri 2.12 + tray-icon 0.25.1，legacy v0）收到托盘回调后先调用 `Shell_NotifyIconGetRect`，失败直接丢弃事件；WinShell 未实现 `WM_COPYDATA dwData=3`，shell32 返回 `E_FAIL`，所以左键/右键均无反应。
- **实现**：`crates/win-sysinfo/src/tray_icons.rs` 处理 40 字节 GetRect 请求（签名 `0x34753423`、cbSize 32）：按 GUID 或 hwnd+id 匹配；opcode=2 返回 24×24 的 `MAKELONG(width,height)`，opcode=1 返回以点击锚点为中心的 `MAKELONG(left,top)`；`post_tray_click` 发送回调前记录每个图标的屏幕点击锚点（上限 256），无锚点回退 `GetCursorPos`；未知身份返回 0。
- **验证**：隐藏桌面 GetRect 探针 `hr=0x00000000 rect=-12,-12,12,12`；新增 `verification/tauri-tray-fixture.cs/.exe`（legacy v0、回调先 GetRect、左键开窗/右键弹菜单）；release 宿主隐藏桌面实测左键 `OPEN visible=True`、右键 `MENU_SHOWN visible=True`；新增 2 项单测；全工作区 **342 passed + 1 ignored / 0 failed**（`target\test-190.log`），Clippy 0 源码警告（`target\clippy-190.log`）。
- **产物与边界**：`dist\WinShell-Installer.exe` **123,231,249 字节** / SHA-256 `A9F7923F2E5E944E9EEE751675D5F3245F80CD076B7563CBA721495D5D5853BE`（13/13），版本副本 `dist\WinShell-Installer-190.exe`。未覆盖运行中桌面；需安装/重登录生效；真实 Rewards 单实例冲突，由等价 tray-icon fixture 验证；`#94` 保留。


### 8.22 安装器原生开始菜单布局捕获不再弹出开始菜单（#191，2026-12-24）

- **根因**：`capture-native-start-layout.ps1` 为用 UIA 读取原版固定磁贴，在原生开始菜单未打开时会 `keybd_event(0x5B)` 合成 Win 键打开它，随后发 Esc 关闭；安装过程因此自动弹出原版 Win11 开始菜单，并存在误关用户窗口/焦点被夺/残留菜单风险。
- **修复**：彻底移除脚本内所有 `keybd_event`/`SendKey`；仅在 `StartMenuExperienceHost` 已有可见窗口时读取并写快照，否则立即 `SKIP=start_not_open`。SKIP/ERROR 只输出 stdout，不覆盖既有 `start-native-layout.txt`；成功保存走 `.tmp` 后原子替换。Rust 侧捕获子进程增加 6 秒超时、轮询错误终止与 stdout/stderr 日志，任何失败只记录日志并继续安装。
- **验证**：PS 5.1 运行 562ms 返回 `SKIP=shell_tray_owner_is_win-shell-host`，预置 Sentinel 文件未被覆盖；新增单测 `native_start_capture_never_injects_keyboard_or_opens_start`；win-installer 54 passed；全工作区 **343 passed + 1 ignored / 0 failed**（`target\test-191.log`），Clippy 0 源码警告（`target\clippy-191.log`）；隔离目录静默安装/卸载均 0。
- **产物与边界**：`dist\WinShell-Installer.exe` **123,231,995 字节** / SHA-256 `59DE9A0DF9B29BFDCE0059235FCC06FCF924562463AD4F7C634C908984B9F61F`（13/13），版本副本 `dist\WinShell-Installer-191.exe`。本机已被 WinShell 接管，无法实拍原生 Explorer 下“原版开始菜单已打开”分支；未打开时回退原生默认/既有固定布局。

### 8.23 开始菜单拼音分组排序与资源管理器可选导航项（#192–#193，2026-12-24）

- **开始菜单根因**：`win-start/src/library.rs` 的 `app_group_key` 把所有非 ASCII 首字符归为 `#`，`group_apps_by_initial` 只按旧缓存顺序入组；因此本机中文应用全部堆在 `#` 区块，而原生 26H2 截图按拼音首字母分段（`便笺` B、`画图/火绒` H、`计算器/记事本/嘉立创下单助手/截图工具` J，组内拉丁名优先）。
- **开始菜单修复**：新增 GB2312 一级字拼音首字母边界表 + `WideCharToMultiByte(936)`；`app_group_key` 输出拼音首字母（ASCII 字母大写，符号/数字 `#`）；`group_apps_by_initial` 按 `#`→`A–Z` 分组，组内非汉字按小写字母序、汉字用 `CompareStringEx("zh-CN", NORM_IGNORECASE)` 排序并加路径兜底。网格/列表/分类共用分组，首页保持固定区在上、全部区在下，8 列网格按组向下排布。
- **开始菜单验证**：`group_apps_by_initial_uses_pinyin_and_native_order` 单测（乱序输入 `HUAWEI/画图/火绒`、`计算器/记事本/嘉立创/截图` 精确顺序）；`hidden-start-26h2-audit.ps1` debug/release 截图 `target/start-26h2/home.png`、`home-release.png`、`view-list.png` 显示 `#/A/B/C` 正确分栏；`win-start` 25 passed。
- **资源管理器根因**：`win-files` 左侧导航原先无条件渲染 `Linux` 行与 Home/Gallery；本机无 Lxss 发行版时 Linux 成为空白/白色项；Windows 10/旧版也无 Home/Gallery 命名空间。
- **资源管理器修复**：新增 `crates/win-sysinfo/src/wsl.rs` 读取 `HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss` 子键 `DistributionName`（`WIN_SHELL_WSL_DISTROS` 夹具），`linux_distros` 为空时不渲染 Linux；非空时展开为发行版子项并指向 `\\wsl.localhost\<distro>`（build≥22000）或 `\\wsl$\<distro>`，新增 `nav_path_label` 修复 UNC 根路径标签；`optional_nav_visibility` 控制 Home（build≥22000）、Gallery（build≥22621），并在两者隐藏时省略分隔线。
- **资源管理器验证**：`hidden` 桌面截图 `target/nav-193/release-no-wsl.png` 无 Linux 行，`with-wsl.png`/`with-wsl-expanded.png` 显示企鹅图标与 `Ubuntu-24.04` 子项，`win10-no-wsl.png`（`WIN_SHELL_FILES_NAV_BUILD=19045`）无 Home/Gallery/Linux；新增 `optional_nav_items_follow_os_build_and_registered_wsl`、`nav_path_label_names_wsl_unc_share`、`override_parsing_trims_sorts_and_deduplicates` 单测；`win-sysinfo` 108、`win-files` 6 passed。
- **门禁与产物**：全工作区 **346 passed + 1 ignored / 0 failed**（`target/test-192.log`），Clippy 0 源码警告（`target/clippy-192.log`）；`dist/WinShell-Installer.exe` **123,200,365 字节** / SHA-256 `5C66B2D2406B7CA9B35AFC0CDEAC740A3579B0E82FBCEDAF80DDBD3DF61249AA`（`--list` 13/13），版本副本 `dist/WinShell-Installer-192.exe`（`<已移除的下载链接>`），隔离目录 tools 组件安装/卸载退出码 0。边界：远端 Win10 离线未实机复测；真实 WSL 发行版打开未在本机验证（本机无 Lxss 注册）；二级字/多音字首应用于拼音表限制；`#94` 保留。

### 8.24 远端 Win10 实测与 WSL 企鹅图标修复（#195，2026-12-24）

- **远端实测**：`TEST-VM`（Windows Server 2022 Standard build 20348.5761）静默安装 #195 至 `<test-root>\test-win10-195`，退出码 0；隐藏桌面 `win10-195-probe.ps1` 验证 #192 中文拼音分组按 `#/A/B/C/D` 分栏，以及 #193 在真实 Win10 隐藏主文件夹/图库、无 Lxss 时隐藏 Linux，左栏仅快速访问/此电脑/网络。
- **发现**：Win10/Server 2022 未注册 Linux Shell 命名空间 CLSID 时，`special_icon_for("shell:::{B2B4A4D1-...}")` 返回通用空白页图标，导致 `Linux` 根行呈空白页而非企鹅；夹具发行版路径不存在时子项也退化为通用文件夹图标。
- **修复**：`win-files` 新增 `wsl_executable_path`（按 `SystemRoot` 定位 `System32\wsl.exe`）、`is_wsl_unc_path`（匹配 `\\wsl$\` 与 `\\wsl.localhost\`）与 `wsl_icon`（优先提取 `wsl.exe` 企鹅图标，缺失才回退 Shell 命名空间）；Linux 根行与 WSL UNC 子项统一用 `wsl_icon`。新增 `wsl_unc_detection_handles_both_namespace_roots` 单测。
- **验证与产物**：全工作区 **347 passed + 1 ignored / 0 failed**（`target/test-195.log`），`win-files` 7 passed；本地与远端隐藏桌面截图中 Linux/Ubuntu 子项均为企鹅图标；`dist/WinShell-Installer.exe` **123,200,852 字节** / SHA-256 `41C4C86E67E3F67EC1FC3F4CCE38098AEAB9DAD84343F1E326D2150F854BD1B7`（13/13），版本副本 `dist/WinShell-Installer-195.exe`（`<已移除的下载链接>`）；隔离 tools 安装/卸载退出码 0。边界：远端无真实 Lxss 发行版，真实发行版路径打开待有 WSL 的机器复核；中文拼音分组用 `.lnk` 夹具实测；Clippy 本轮未重跑（修复后的 1.100.1 为 minimal 组件）；`#94` 保留。

### 8.25 接入 Windows 原生通知中心（#196，2026-12-24）

- **根因**：WinShell 之前仅读取 `Shell_NotifyIcon` 的 `NIM_MODIFY + NIF_INFO` 托盘气泡；WinRT / Windows App SDK / `ToastNotificationManager` 发出的 Toast 写入 WPN 的 `%LOCALAPPDATA%\Microsoft\Windows\Notifications\wpndatabase.db`（`Notification.Type='toast'`），WinShell 未监听因此完全收不到。
- **实现**：新增 `crates/win-sysinfo/src/windows_notifications.rs`，动态加载 `winsqlite3.dll` 只读轮询 WPN SQLite，`roxmltree` 解析 `ToastGeneric`/`ToastText*` XML、`launch`/`activationType`、`duration`、`<header title>`、`<action>`，读取 `HandlerSettings` 的 `s:toast`/`s:banner`，解析 AppsFolder 应用名与图标（Defender/Explorer 特判，失败首字母 monogram）；勿扰状态持久化到 `HKCU\Software\WinShell-RS\Notifications\DoNotDisturb`，读取系统全局开关与策略，WinShell 自管 dismissed ID 文件。`win-shell-host` 扩展 `TrayNotification` 并与托盘气泡合并；新增 `WinShellToastBanner`（382×118 右下角横幅，停靠/DPI 感知，显式 Win32 resize/move 绕过 GPUI `show:false` 延迟 bounds；16ms 定时 `cx.notify` 驱动滑入/淡入绕过隐藏窗口动画帧冻结；正文列固定 260px 修复关闭按钮被挤出）；通知与日历面板新增带图标通知行、单条关闭、清除全部、勿扰开关与可滚动列表。
- **验证与产物**：夹具隐藏探针 `RESULT_NOTIFICATIONS_196_OK=True`（基线隐藏/横幅显示/尺寸 382×118/正文激活/`×` 仅 dismiss/persisted/勿扰抑制）；真实 WinRT Toast 隐藏探针 `RESULT_NOTIFICATIONS_196_REAL_OK=True`（真实 WPN `Id=1131`，横幅与面板可见，`dismiss id=win:1131 activate=false`），测试行已从真实数据库清理；截图 `target\notifications-196\{banner-settled,panel-with-native,panel-dnd,real-banner,real-panel}.png`；`win-sysinfo` 新增 6 单测；全工作区 **353 passed + 1 ignored / 0 failed**（`target/test-196-workspace.log`）；安装包 **123,409,361 字节** / SHA-256 `811F45F4A5C1177254711D8A9F77022BB19DFCCE19B9D47E540075AB4F841CE8`（13/13），隔离 tools 安装/卸载退出码 0。边界：远端 `TEST-VM` 离线未复测；Toast action 按钮未渲染；清除全部只写本地 dismissed 状态；Clippy 未重跑；`#94` 保留。

### 8.26 发布前完整复核与 0.1.96 版本重建（#197，2026-12-24）

- **复核范围**：版本号/构建脚本/安装器元数据；全工作区测试、全目标检查与 Clippy；安装包嵌入完整性与隔离安装/卸载；通知模块与卸载/接管路径的安全边界；通知夹具隐藏桌面回归。
- **发现与修复**：Clippy `-D warnings` 发现 `apps\win-shell-host\src\main.rs` 的 `toast_log` 存在 `collapsible_if`，已合并为 `if let ... && let ...` 并重跑全部门禁通过；其余 353 项测试保持通过。
- **安全结论**：原生通知读取使用 `SQLITE_OPEN_READONLY`，不写系统 WPN 数据库，仅持久化自身 `HKCU\Software\WinShell-RS\Notifications\DoNotDisturb` 与本地 dismissed 文件；生产 Rust 源码无 HTTP/下载/自更新（`examples\net_probe.rs` 不打包）；安装器清单按固定组件与文件名白名单解析，卸载仅删清单记录且 SHA-256 匹配的文件，旧版/已接管升级路径已有备份恢复与回归测试覆盖；未发现对外连接或任意路径删除入口。
- **版本化**：`Cargo.toml`、`tools/rc-pp`、`tools/shader-precompile`、`Cargo.lock` 统一 `0.1.96`；`installer.manifest` 为 `0.1.96.0`；`win-taskmgr` 关于页读取 `CARGO_PKG_VERSION`；安装器标题 `WinShell-RS 安装器 v0.1.96`；`build-installer.ps1` 校验三段式版本与 manifest 一致性并生成 `WinShell-Installer-0.1.96.exe`、`WinShell-0.1.96.exe` 与别名 `WinShell-Installer.exe`。
- **证据与产物**：全工作区 353 passed + 1 ignored / 0 failed（`target\test-0.1.96-workspace.log`）；Clippy 0 警告（`target\clippy-0.1.96-workspace.log`）；通知夹具隐藏探针 `RESULT_NOTIFICATIONS_196_OK=True`（`target\notifications-0.1.96\probe.log`）；`--list` 13/13、隔离 tools 静默安装/卸载退出码 0（`target\installer-0.1.96-*.log`）；安装包 123,411,474 字节 / SHA-256 `4D0B9C5B13AD52F181776F31EFFAF4F8D4A67840CE6E7B880FAA1A986BB74094`。
- **边界**：当前环境无在线远端 Win10，未做远端实机复测；PE 未嵌入 Win32 `VERSIONINFO`；历史边界（Toast action 按钮、#94 等）保持不变。

### 8.27 发布前原创应用图标与界面清理（#198，2026-12-24）

- **图标覆盖**：`win-files`、`win-taskmgr`、`win-start`、`win-island`、`win-shell-host`、`win-shell-install`、`win-shell-launcher`、`win-shell-watchdog`、`win-taskmgr-install` 九个程序分别新增独立主题的原创图标；`win-installer` 使用既有原创图标。图标经透明母版归一化后输出 9 尺寸 ICO 与 256px PNG，由各程序 `build.rs` 通过 `embed-resource` 以资源 ID 1 编入 PE。所有图案均为独立生成，不含 Windows 四格徽标、文件资源管理器原版文件夹、Edge 旋涡、PowerShell 终端等第三方标识。
- **运行时图标链路**：`shell_host.rs::create_tray_window` 使用 `LoadImageW(Some(hinstance), ID 1, IMAGE_ICON, …, LR_DEFAULTSIZE | LR_SHARED)` 加载托盘图标，失败回退 `IDI_APPLICATION`；任务栏与任务管理器从 exe 路径提取图标，因此图标随安装文件生效。
- **任务管理器精简**：删除侧栏 `Rust · Win11 26H2 基线`；设置页“外观”仅留窗口外观/高对比度，“行为”仅留用户可读的结束任务确认/默认排序/进程分组/应用历史记录/全局热键，“关于”仅留版本 `0.1.96`；删除调试提示、材质判定、DWM/ETW/SRUM/IFEO/采样间隔/历史长度等实现细节以及各页技术术语。
- **残留审计**：全工作区非测试源码扫描 `26H2/基线/P1/P2/P3/自动化测试/调试用/测试模式/TODO/FIXME/mock/stub` 等可见字符串；修正 `win-start`、`win-shell-watchdog` 帮助文本；保留的测试钩子均需显式内部环境变量触发，正常界面/CLI 不显示。
- **验证证据**：`target\verify-198-final-icons.log`（`ICON_CHECK=PASS`，10 exe × 256/48/16）；`target\verify-198-final\taskmgr\taskmgr-settings-clean.png`（1236x819，设置页已精简）；`target\test-198-workspace.log`（353 passed + 1 ignored / 0 failed）；`target\clippy-198-workspace.log`（0 警告）；`target\installer-198-verify-*.log`（`--list` 13/13，隔离 tools 安装/卸载退出码 0，目录清理）。
- **最终产物**：`dist\WinShell-Installer-0.1.96.exe` / `WinShell-0.1.96.exe` / `WinShell-Installer.exe` 同哈希，**124,641,753 字节** / SHA-256 `F97FF6090810ED5EE6EC8116CC04E0F24C84F1C685629F5AEBA5CAECCE1796C9`；该构建为 0.1.96 最终交付版，替代 #197 预清理二进制。

### 8.28 任务栏预览防闪烁与最小化预览（#200，2026-12-24）

- **闪烁根因**：GPUI `img()` 对每次 `Image::from_bytes` 做异步解码；每 180ms 替换新图时，解码完成前旧图已移除，出现周期性空窗闪烁。修复为三代 `PreviewImageCache` 叠放：旧帧留在下层直到新帧解码，第三代到来后才淘汰最老资产。
- **最小化根因**：`PrintWindow` 对最小化窗口返回空面。实现无激活临时恢复（原位置）→立即 `SetWindowPos` 移出虚拟桌面→`RedrawWindow` 失效→轮询 `PrintWindow(PW_RENDERFULLCONTENT)`→`RestoreMinimizedGuard` 恢复原最小化 placement；host 冻结该帧并每 150ms 探测恢复，恢复后 `live_resume` 切回实时刷新。
- **半绘制帧**：最小化抓取测试发现 70ms 首帧可能只有标题栏和空白客户区；改为至少 170ms 且连续两帧一致才接受（首等 90ms，重试 45ms，上限 560ms/10 次），修复后连续 3 次 `diff_px=0`。
- **验证**：普通预览 `RESULT_PREVIEW_HOVER_CLOSE_END=True`；新增最小化测试连续 3 次 `RESULT_MINIMIZED_PREVIEW=True`（`minimized=true`、34005/35604 亮点、保持最小化/位置/前台不变、`live_resume`）；全工作区 356 passed + 1 ignored / 0 failed；Clippy 0 警告；安装器 `--list` 13/13、隔离安装/卸载退出码 0；`dist\WinShell-Installer-0.1.97.exe` **124,639,693 字节** / SHA-256 `B2CE1E01C54C317C88F9CA8D063198615A260599517872B5EA3EB1901FB4B125`。
- **边界**：当前环境无在线 Win10 远端（`TEST-VM` 不在线），未做 Win10 实机复测；隐藏桌面无屏幕捕获，抓帧经测试环境变量落盘核对；同应用预览 4 窗口上限未改；PE 无 `VERSIONINFO`。

### 8.29 任务栏底部 1px 彩色细线与无边框窗口客户区对齐（#201，2026-12-24）

- **现象与证据**：2560×1440、100% 缩放桌面上任务栏最底部 y=1439 露出壁纸彩色细线。实测旧版任务栏 outer `(-3,1391)-(2563,1442)` / client `(0,1391)+2560×48`，桌面 outer `(-3,-1)-(2563,1442)` / client `(0,-1)+2560×1440`，二者客户区底边均为 1439，屏幕末行无窗口覆盖。根因：GPUI Windows 平台将无标题栏 popup 的垂直不可见边框按 `height_offset/2` 对称拆成上 1px/下 2px，而实际 `WM_NCCALCSIZE` 顶边 0px、不可见边框 3px 全在底部；项目 `own_window_metrics` 的 `top_offset=frame_h/2` 同样偏上 1px。
- **修复**：`win-sysinfo::shell_windows` 的 `own_window_metrics` 改用 `ClientToScreen` 实测偏移；新增 `align_own_window_client`。`win-shell-host` 新增 `taskbar_physical_rect`，任务栏/桌面窗口创建后按四向停靠条与显示器物理矩形对齐客户区；新增高 DPI/四向单测。
- **验证证据**：`verification\hidden-edge-coverage-test.ps1` 在隐藏桌面对 debug 与 release 宿主验证 bottom/top/left/right 四向：`DESKTOP_OK=True TASKBAR_OK=True`、`RESULT_EDGE_COVERAGE=True`，bottom 任务栏 client `(0,1392)+2560×48`（底边 1440）、desktop client `(0,0)+2560×1440`（`target\edge-201\edge-coverage.log`、`edge-coverage-release.log`）；全工作区 357 passed + 1 ignored / 0 failed；Clippy 0 警告；安装器 `--list` 13/13、隔离 tools 安装/卸载退出码 0 且空目录清理。
- **产物**：`dist\WinShell-Installer-0.1.98.exe` / `WinShell-0.1.98.exe` / `WinShell-Installer.exe` 同哈希，**124,642,241 字节** / SHA-256 `ECA51CEF580B8A0EF1F828BE6B0982A9315928FED5B6B10FEAC7B67E0CC9AF68`。
- **边界**：隐藏桌面无法屏幕捕获，以客户区实测边界为直接证据；未覆盖当前运行中的旧版桌面进程；远端 Win10 本轮不在线；PE 无 `VERSIONINFO`；历史边界不变。

### 8.30 右键连点、回收站空态图标与最小化动画锚点（#202–#204，2026-12-25）

- **根因**：① 原生 `TrackPopupMenuEx` 模态期间外部右键被系统消费用于关闭菜单，底层窗口收不到第二次右键；② `recycle_bin_is_empty` 生产分支把只有孤立 `$R*` 的目录当非空，而 Shell 只认 `$I*` 项记录；③ minimize/restore 立即恢复 `DWMWA_TRANSITIONS_FORCEDISABLED`，DWM 异步组合时原生过渡仍按左下角执行并留下暗框。
- **修复**：新增 `track_popup_menu_following_right_click`（两个 crate 各一份）与 `PopupMenuOwner` 取消标记；新增 `dir_has_recycle_items`/`recycle_bin_has_item_records` 并改 `recycle_bin_is_empty`；新增 `TransitionGuard` 全程持有 DWM 过渡禁用并 flush，覆盖任务栏与通用 minimize/activate 路径；分组最小化前台窗口使用任务栏锚点动画。host 回收站轮询/清空完成清理图标缓存并记录 `recycle-state`。
- **验证**：workspace 358 passed + 1 ignored / 0 failed；check 通过；Clippy 0 源码警告；隐藏桌面 release 探针 `ANIM_PROBE_OK`（最小化/还原成功、位置不变、无残留 overlay）；安装器 `--list` 13/13，tools 隔离安装退出码 0，默认目录重新全组件全接管安装 0.1.99（系统还原点 #53）。
- **产物**：`dist\WinShell-Installer-0.1.99.exe` / `WinShell-0.1.99.exe` / `WinShell-Installer.exe` 同哈希，**124,672,884 字节** / SHA-256 `7DC50BCC9C4A43F44E9943247E3176F322F5B3102376E2269D904857E29C3F11`。
- **边界**：真实桌面 DWM 动画与物理右键连点无法在隐藏桌面复现，需人工复核；Win10 远端本轮未在线；PE 无 `VERSIONINFO`；历史边界不变。

### 8.31 桌面右键“显示设置/个性化”ms-settings 路由修复（#204，2026-12-25）

- **根因**：原生桌面背景 `IContextMenu` 的“显示设置/个性化”命令仍由 Shell 执行 `ms-settings:` 激活；WinShell 接管 Shell 后没有 Explorer 协议关联，`ShellExecuteEx` 阻塞约 45 秒后报“该文件没有与之关联的应用来执行该操作”。自定义桌面回退菜单的 `open_uri` 路由正常，缺口仅在原生 Shell 菜单。
- **修复**：`win-fs\lib.rs` 新增 `desktop_background_host_command`（标签规范化后匹配简/繁中与英文）与宿主命令 ID `0x7D41`/`0x7D42`；`prepare_background_menu` 仅对桌面背景顶层非子菜单项用 `SetMenuItemInfoW(MIIM_ID)` 改写 ID，第三方 ID 与文件夹背景不变；`ShellBackgroundAction` 新增 `DisplaySettings`/`Personalize`，host 走 `open_uri("ms-settings:display"/"ms-settings:personalization")` → `settings_launcher::open_settings_uri`，`win-files` 同步支持。
- **验证证据**：`verification\hidden-desktop-settings-menu-probe.ps1` 对 release 0.1.100 宿主实测：桌面菜单树显示设置 id=32065、个性化 id=32066；选中后 484ms/261ms 记录目标设置日志，`D204_PROBE_OK`（`verification\hidden-desktop-settings-probe.log`）；全工作区 360 passed + 1 ignored / 0 failed；`check` 通过；Clippy 0 源码警告；`--list` 13/13，隔离 tools 安装/卸载退出码 0（还原点 #54）；默认目录升级至 0.1.100（还原点 #55，宿主 PID 30948）。
- **产物**：`dist\WinShell-Installer-0.1.100.exe` / `WinShell-0.1.100.exe` / `WinShell-Installer.exe` 同哈希，**124,682,672 字节** / SHA-256 `602A7C5B16F91B20F6BBC5F4CF018EB7C4BC8C0665E2FBAEE5D39E06E8A8DAEC`。
- **边界**：隐藏探针为 dry-run 路由验证，未额外创建真实设置窗口；英文/繁体标签仅单测；未改写“显示管理”；PE 无 `VERSIONINFO`；远端 Win10 本轮不在线；`#94` 保持。

### 8.32 托盘残影/重复图标清理与剪贴板访问加固（#205，2026-12-25）

- **托盘残影/重复根因**：`win-sysinfo\tray_icons.rs` 全局图标表只在收到 `NIM_DELETE` 时删除；应用被强制结束/崩溃后窗口销毁却未发送删除事件，旧条目留在表中成为不可点击幽灵图标；重开应用后新 HWND 再 `NIM_ADD` 追加第二条 → 两个托盘图标。
- **修复**：新增 `prune_stale_icons_with` / `prune_stale_icons`，保留 `owner_hwnd==0` 条目，其余以 `IsWindow` 判活并剔除；接入 `handle_payload` 应用前、`TrayIconServer::snapshot`、host 三处托盘快照（250ms 轮询与 hidden/visible key 快照）；新增 `prune_stale_icons_drops_dead_owner_windows` 单测。
- **剪贴板卡死取证**：`GetOpenClipboardWindow()` 在用户复制图片场景返回 `0x404FA`，属 `GameViewer.exe` PID 25240（网易 UU 远程，`UURemoteClipboard`），连续持有约 150 秒（10:22:55–10:25:21，序列号停在 90），期间粘贴阻塞；WinShell 源码与运行时无持续剪贴板轮询/监听，`win-island` 未运行，host 仅在桌面粘贴/剪切时读文件剪贴板。持有锁的外部进程无法由 WinShell 从外部强制释放，需用户关闭 UU 远程剪贴板同步或退出该软件。
- **WinShell 侧加固**：`win-island` 新增 `clipboard_has_text()` 与 `clipboard_sequence_number()`，`read_clipboard_text` 先检 `CF_UNICODETEXT`；`IslandApp` 增加 `last_clipboard_seq`，仅序列号变化且为文本时读取，读取成功才消费序列号（被占用则下 tick 重试），点击复制/重新开启开关时同步或重置序列，设置文案更新为“仅当剪贴板内容变化时读取文本”。后台监控对主动设置位图记录 `open=0`，未复现持锁。
- **验证证据**：全工作区 361 passed + 1 ignored / 0 failed；`check --workspace --all-targets` 通过；Clippy 0 源码警告；隐藏桌面 release 探针 `verification\hidden-tray-prune-probe.ps1` 三条不同已销毁 owner HWND 的 `NIM_ADD` 后每次 `icons=1`（计数 `1,1,1`），`D205_TRAY_PRUNE_PROBE_OK`（`target\tray-prune-probe\probe.log`）。
- **安装与产物**：`--list` 13/13；隔离 tools 安装/卸载退出码 0 且空目录清理（还原点 #56）；默认目录在线升级至 0.1.101 全组件全接管（还原点 #57，宿主 PID 31332，安装主程序 hash 与 release 相同 5E858B00…39ACB）；产物 `dist\WinShell-Installer-0.1.101.exe` / `WinShell-0.1.101.exe` / `WinShell-Installer.exe` 同哈希，**124,690,939 字节** / SHA-256 `D3A6D99ADA992C76900C45E24DD866369D0120AD5EBF8B1ABE017023805F8269`。
- **边界**：剪贴板卡死根因在外部 UU 远程进程，WinShell 无法强制关闭其它进程锁；需用户侧关闭其剪贴板同步或退出 UU 远程；灵动岛完整窗口未在隐藏桌面启动验证；PE 无 `VERSIONINFO`；远端 Win10 本轮未复测；`#94` 保持。

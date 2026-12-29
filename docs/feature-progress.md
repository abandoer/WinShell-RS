# WinShell-RS 功能进度与原生 Windows 11 对齐清单

> 审计日期：2026-12-22（Asia/Shanghai）
> 工程：`<repo>`
> 方法：`computer-operator`（GCU 隔离桌面）逐项实测 + 隐藏桌面脚本截图 + `cargo test` / `cargo clippy` 回归。

状态说明：

- ✅ 已实现并确认：已有实测截图/日志或单元测试覆盖。
- 🟡 部分对齐：核心可用，但与原生 Windows 11 仍有可感知差距或仅有间接验证。
- ⚠️ 未完成/受限：受系统权限、硬件或尚未开发限制。

---

## 1. 总览进度

| 模块 | 状态 | 已确认能力 | 尚未完全对齐 / 风险 |
| --- | --- | --- | --- |
| 任务管理器 `win-taskmgr` | ✅ 主体完成 | 进程、性能、应用历史记录、启动应用、用户、详细信息、服务、设置 8 页；性能页 CPU/内存/磁盘/网络/GPU 真实数据（内存页含 SMBIOS 速度/插槽/外形规格/硬件保留内存，磁盘页含真实页面文件 是/否，网络页过滤 WAN Miniport 伪网卡）；本轮新增进程页 GPU 与 GPU 引擎两列（实时 PDH 数据、可排序、应用分组合并） | 进程页“网络”“电源使用情况/趋势”列与详细信息页 GPU 列已在后续批次补齐；GPU 页驱动版本/日期/DirectX 等原生附加规格尚未采集；真实网络逐进程统计需 ETW（非管理员显示 `—`） |
| 文件资源管理器 `win-files` | ✅ 主体完成 | “此电脑”、磁盘容量、详细信息视图、深色标题栏/标签页/命令栏/导航窗格、V8 像素对齐基线 | URL/页面打开问题已修复（#106）：`win-shell-launcher` 对 URL/文件/`shell:`/`::{CLSID}` 走 `ShellExecuteExW` 默认程序，`win-files` 不再弹空白窗口；UWP 计算器实测可拉起 |
| 开始菜单 `win-start` | 🟡 基本完成 | 首页固定区、全部应用字母分组、搜索、推荐项目、账户弹层（更改账户设置/锁定/注销）、电源菜单、原版固定布局读取与持久化；本轮修复推荐区快捷方式 `.lnk` 后缀泄露 | 推荐项仍按最近文件列表展示，未完全复刻原生“最近安装/最近打开”分区逻辑；全部应用切页性能仅脚本级验证，需真机主观流畅度复核 |
| 任务栏 / 壳宿主 `win-shell-host` | ✅ 主体完成 | 开始/搜索/任务视图、固定应用、未固定窗口按 exe 分组合并、悬停多窗口预览（可上移、结束应用、×）、单击最小化/还原、深色右键菜单、固定到任务栏、托盘图标与溢出区、多显示器、桌面图标/回收站空满同步、黑屏看门狗恢复、显示拓扑变化热交接重排、Progman/SetShellWindow | 原生 DWM 材质（Mica/Acrylic）目视一致性仅本地 solid 模式可自动验证；托盘通知数量与真实弹窗仍受系统限制；真实整壳登录下 `HSHELL_FLASH` 投递仍需实机复核 |
| 托盘面板（本轮拆分） | ✅ 已对齐关键结构 | 网络/音量/电池点击仅打开 `WinShellQuickPanel`（快速设置）；时钟/通知铃铛点击打开 `WinShellCalendarPanel`（通知 + 日历）；两面板互斥，自动锚定当前显示器任务栏上方 | 通知列表仅展示最近 4 条；日历暂无农历/日程事件（原生 Windows 也无日程订阅时只显示月历，但与完整 24H2 相比仍有细节差距） |
| 安装器 / 卸载 `win-installer` | ✅ 主体完成 | Fluent 2026 风格重绘、原创图标、可选组件、安装前创建还原点（失败保护）、强制结束占用再卸载、组件清单记录、安装位置选择与对齐修复；已实测创建还原点 #8、`--takeover files` 卸载恢复空注册表与原子回滚 | 火绒 HIPS 拦截 `HKCU\...\Policies\System\Shell` 写入时 `--shell-no-ifeo` 真实切换需放行后复测；本机无人值守 UAC 场景暂未再次接管 |
| 回收站 / 文件语义 | ✅ 已修复 | 清空确认弹窗置前、清空后桌面图标变空、有内容时变满、卸载后原生回收站清理无效问题已修复 | 大规模条目（数千项）冷加载耗时仍可能随磁盘状态波动 |
| 安装接管与清理 | ✅ 已修复 | 安装后不创建额外桌面/开始菜单快捷方式，不出现 WinShell 内部任务管理器条目；注册表接管原始 shell 服务 | 真实系统级接管后的重启稳定性需目标机复测 |

---

## 2. 本轮实测确认记录

### 2.1 GCU（操作电脑技能）确认

- **任务管理器**：release 窗口 1236×819，深色 Fluent；左侧 8 页完整；进程页顶部 CPU/内存/进程/线程真实数据；性能页确认 CPU、内存、磁盘 0/1、Wi-Fi/以太网、GPU0/GPU1 真实使用率。发现进程页缺少 GPU/GPU 引擎列（本轮已补齐，隐藏桌面复拍确认实时值如 `0.3% / 3D`、`25% / 3D`）。
- **文件资源管理器**：确认“此电脑”含 C/D/E 磁盘与可用容量，深色导航窗格/命令栏/标签页与原生基线一致；详细信息视图正常。
- **开始菜单**：确认 640×720 面板、固定磁贴、推荐区、账户/电源栏工作；发现推荐项显示 `UU远程.lnk` 等扩展名（本轮已修复为 `UU远程` 等友好名称）。

### 2.2 隐藏桌面脚本复核（2026-12-22 本批）

- `verification/hidden-calendar-panel-batch2.log`：Wi-Fi 点击 `WinShellQuickPanel` 可见（386×433）；时钟点击后 `WinShellQuickPanel` 隐藏、`WinShellCalendarPanel` 可见（386×623）且日志 `panel=hidden via=other-panel` / `calendar=shown via=taskbar`；再次点击时钟关闭；`RESULT_PANEL_SPLIT_OK=True`。
- `target\quick-settings-batch2.png`、`target\calendar-panel-batch2.png`：快速设置仅含 6 个开关、亮度/音量滑条与网络/电池摘要；通知日历面板为上方通知区、下方月历。
- `target\align-audit\taskmgr-gpu.png`：进程页 10 列完整显示（名称/PID/状态/CPU/内存/磁盘/GPU/GPU 引擎/线程/操作），实时 GPU 百分比与引擎标签正常。
- `verification/hidden-start-batch2.log` + `target\start-audit-home.png`：推荐区显示 `UU远程`、`豆包`、`WorkBuddy`、`OpenRevo`，无 `.lnk` 后缀；全部应用/账户弹层/注销演练仍通过。
- 命令：`cargo test -p win-sysinfo -p win-start -p win-taskmgr`（78 + 20 + 15 项全部通过，含新增 GPU 聚合、GPU 列排序/显示、推荐名称去扩展名单测）。

---

## 3. 本批新增功能与修复

1. **托盘面板拆分（对齐 Win11 24H2+ 行为）**
   - 新增 `WinShellCalendarPanel`，由任务栏时钟与通知铃铛触发；`WinShellQuickPanel` 仅由网络/音量/电池/托盘图标触发。
   - 两面板互斥显示，打开一侧自动隐藏另一侧；面板尺寸随屏幕高度自适应（快速设置 430 逻辑像素、通知日历 620 逻辑像素）。
   - 通知日历布局：通知区自动占满剩余高度，月历固定锚定底部；保留勿扰、清除全部、月份切换、今天与日期选择。
2. **任务管理器 GPU 遥测**
   - `win-sysinfo` 新增 `ProcessGpuSampler`：独立 PDH 查询 `\GPU Engine(*)\Utilization Percentage`，解析实例名 PID，汇总每进程总利用率（上限 100%）并记录最繁忙引擎。
   - `ProcessSample` 新增 `gpu_percent` / `gpu_engine`；`ProcRow` 分组聚合时累加 GPU、继承最繁忙成员的引擎。
   - 进程页新增“GPU”“GPU 引擎”两列并支持整表头排序，列宽压缩后 1236 宽窗口全部可见。
3. **开始菜单推荐区名称修正**
   - 新增 `library::recent_display_name`，仅对 `.lnk` / `.url` 快捷方式去扩展名（并处理 “ - 快捷方式 / - Shortcut”），普通文件保留真实文件名与扩展名。

---

## 4. 仍待推进任务

| 编号 | 任务 | 状态 | 说明 |
| --- | --- | --- | --- |
| #120 | 电脑技能核对并输出进度清单 | 本轮完成 | 本文档即输出 |
| #121 | 拆分快速设置与通知中心/日历面板 | 本轮完成 | 隐藏桌面已验证并截图 |
| #122 | 任务管理器 GPU/GPU 引擎列 + 推荐名称对齐 | 本轮完成 | 单测与隐藏桌面截图通过 |
| #123 | 回归、安装包重建与文档同步 | 已完成 | 全量测试、clippy、release 构建与安装包重建已完成 |
| #124 | 任务栏空白处右键菜单（任务管理器 / 任务栏设置） | 本轮完成 | 深色原生菜单，后台线程弹出；隐藏桌面 dry-run 验证通过 |
| #125 | 远端 TEST-PC 测试最新安装包与界面 | 本轮完成 | `--takeover none` 便携安装；隐藏桌面菜单/详细信息 GPU 截图复核通过 |
| #126 | 推进剩余对齐项并完成本批复核发布 | 本轮完成 | 详细信息 GPU 列 + 采样解耦 + 全量回归/文档/安装包 |
| #127 | 远端 TEST-PC 测试网络/电源列并发布复核 | 本轮完成 | `test-batch4` 便携安装 `INSTALL_EXIT=0`，隐藏桌面截图复核通过 |
| #128 | 实现逐进程网络遥测与电源使用情况/趋势列 | 本轮完成 | ETW 会话 + 13 列表头/滚动条 + 启发式电源/趋势；提权成功路径待管理员实测 |
| #129 | 排查修复设置页与键盘/卡住问题并全量复核 | 已完成 | 内置设置窗口 + `ms-settings:` 非阻塞路由 + 键盘钩子异步派发 + GPUI 线程去阻塞；Win10 底座实测 Wi-Fi 右键菜单拉起内置设置窗口 |
| #130 | 对齐右下角托盘/溢出浮层与系统图标右键菜单 | 已完成 | 32×40 托盘按钮/68px 时钟/208×48（两行 88）浮层/5 列网格/锚点居中/系统图标右键/6px 显示桌面热区；修复溢出客户区 DPI 误算（221×51→208×48） |
| #131 | 在新 Win10 底座测试新安装包与托盘/设置修复 | 已完成 | TEST-VM（Server 2022 20348）batch6 便携安装与设置/托盘/溢出交互实测通过，发现并修复溢出定位缺陷；最终包在 TEST-PC 隐藏桌面复核通过（Win10 底座随后离线未复测最终包） |
| #94 | 提权/在线/真实设备风险项目 | 进行中（保留） | 真实 UAC 还原点成功路径需用户交互确认 |
| #100 | 安装前自动创建 Windows 系统还原点 | 进行中（保留） | 代码与回退路径已完成；真实 UAC 成功创建快照待实机确认 |
| #101 | 验证卸载与还原点，双机测试并部署 | 进行中（保留） | 当前仅在 TEST-PC 以 `--takeover none` 做便携安装与界面测试，尚未真实接管 Shell |
| #106 | 排查浏览器无法加载/页面打不开 | 已完成（见 5.7） | `win-shell-launcher` URL 协议/已知文件/shell 命名空间统一走 `ShellExecuteExW` 默认程序，`win-files` 非目录 `--path` 委托外部打开不再弹空白窗口 |
| 新增缺口 A | 任务管理器进程页“网络”列 | 已完成（本批） | `win-sysinfo::net` 实时 ETW 按 PID 统计；非管理员显示 `—` 并提供提权重启按钮；提权成功路径待管理员实测 |
| 新增缺口 B | 任务管理器进程页“电源使用情况/趋势”列 | 已完成（本批） | 透明资源启发式 + EMA 历史平滑，分五档并支持排序，不冒充实测瓦数 |
| 新增缺口 C | 详细信息页 GPU 列 | 已完成 | `DetailsTable` 扩为 10 列，新增右对齐 GPU 列并支持排序；远端 TEST-PC 截图显示实时值 |
| #132 | 任务管理器性能页内存速度与同类缺失指标 | 已完成 | SMBIOS 真实速度/插槽/外形规格/硬件保留内存；磁盘页面文件读注册表 `PagingFiles`；过滤 WAN Miniport 等伪网卡；`format_mhz(0)` 改 `—`；本机探针 + TEST-PC 隐藏桌面目视复核 + 全量 272 passed（`target\perf-memory-workspace-test-final.log`） |
| #133 | 审计右下角托盘点击/拖动/闪烁现状 | 已完成 | 对照 Win11 原生行为定位：拖动重排缺失、点击非箭头误弹浮层、消息闪烁缺失 |
| #135 | 修复托盘图标拖动、消息闪烁与点击热区 | 已完成 | 托盘/溢出区真实拖动重排与跨区移动持久化；`HSHELL_FLASH` + 图标帧/`NIF_INFO` 注意力 450ms 橙色闪烁；仅 chevron 打开隐藏图标浮层；点击/前台清除闪烁；TEST-PC 隐藏桌面 debug 与 release 全通过（14/14 + inject/click clear） |
| #134 | 测试、远端隐藏桌面验证与打包交付 | 已完成 | `cargo test --workspace` 278 passed +1 ignored、clippy 0 源码警告；release installer 99,178,835 字节 / `76F1443D…F0D`，已上传交付 |
| #209 | 修复文件管理器子进程继承父进程工作目录 | 已完成（0.3.2） | `win-files` 启动时先把相对 `--path`/`--open-with` 解析为绝对路径，再显式 `set_current_dir` 到 `%SystemRoot%\System32`，不再持有调用方（如 `D:\Doubao\app`）工作目录句柄；新增 `absolutize_path_args` 单测与隐藏桌面探针 `verification\hidden-files-cwd-detach-test.ps1` 实测从锁定目录启动后仍可重命名该目录（`RENAME_OK=True`） |
| #210 | 开机接管：Winlogon\Shell 直接替换 + 自启去重 + 冷启动减负 | 已实现（0.3.3，待重启实机验证） | ① `win-shell-setup` 计划新增 `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon\Shell = "<exe_dir>\win-shell.exe"`（随备份/恢复/演练一起生效，登录时不再拉起 explorer.exe）；② `win-shell-host` 写出 `%LOCALAPPDATA%\win-shell-rs\startup-session.txt`（开机时刻+登录 LUID，`win-sysinfo::current_logon_id`），Winlogon 重启 Shell 后 userinit 拉起的替补宿主不再重放自启项，真正注销再登录（LUID 变化）仍正常重放；③ watchdog 延后到首帧后 1.2s 启动、隐藏开始菜单预热等待自启批次 `STARTUP_RUNNER_ACTIVE` 结束后再启动；④ `userinit.exe`/`winlogon.exe` 两种登录 Shell 父进程在“是否执行自启”与“重复宿主是否作为 Shell 占位常驻”两处判定保持一致（新增 `startup_marker_matches` 单测） |
| #211 | 回归修复：移除全机 Winlogon\Shell 写入 + 兼容 0.3.3 备份 + CLI 帮助输出去 panic | 已完成（0.3.4，待重启实机验证） | ① `win-shell-setup` 计划不再写 `HKLM\...\Winlogon\Shell`（0.3.3 唯一新增的全机项，指向安装者用户目录会导致其他 Windows 账户无法启动外壳；本机 QxcSandboxOnline* 等启用账户受影响），仅保留 `HKCU\...\Policies\System\Shell`（本账户登录时仍由 userinit 直接拉起 `win-shell.exe`，与 0.3.2/0.3.3 实际登录链路一致）与 explorer IFEO；计划项 11→10。② `is_planned_target` 继续接受旧版 `HKLM\...\Winlogon\Shell` 目标，0.3.3 的旧备份（含该 11 项）在升级/卸载时仍通过校验并按原值写回 `explorer.exe`（新增 `legacy_winlogon_shell_backup_entry_is_restored`、`winlogon_shell_is_no_longer_planned_but_legacy_backup_stays_restorable` 单测）。③ `win-shell.exe --help/--version` 改用 `Write::write_all` 并忽略写入错误：GUI 子系统经 PowerShell 管道捕获时 stdout 报 `ERROR_NO_DATA(232)`，原 `println!` 直接 panic（新增 `cli_output_ignores_closed_stdout_pipe` 单测）。④ 版本 0.3.4 并重建安装包 |
| #212 | 多账户安全：移除全机 explorer.exe IFEO，改为按用户 App Paths / CLSID 重定向 + 原生 explorer 守卫 | 已完成（0.3.5） | ① 0.3.4 仍保留全机 `HKLM\...\Image File Execution Options\explorer.exe\Debugger = <安装者用户目录>\win-shell-launcher.exe`，其他 Windows 账户启动 explorer.exe 会被重定向到安装者目录（无法访问/无法启动外壳）；0.3.5 `win-shell-setup` 计划改为 `HKCU\Software\Microsoft\Windows\CurrentVersion\App Paths\explorer.exe`（默认值 = `win-shell-launcher.exe`）并新增 `HKCU\Software\Classes\CLSID\{20D04FE0-…}\shell\open\command` / `{645FF040-…}\shell\open\command`（此电脑/回收站直接路由到 `win-shell files --this-pc/--recycle-bin`，避免 `ShellExecute("::{CLSID}")`/`shell:MyComputerFolder` 经 DCOM 拉起原生 explorer.exe），计划 12 项全部为 HKCU、零 HKLM 项。② `win-shell-host` 新增按会话原生 explorer 守卫（仅当当前用户 HKCU Shell 策略指向自身 exe 时启用，启动 8 秒后每 150ms 检查当前会话 `%SystemRoot%\explorer.exe`）：DCOM `/factory,... -Embedding`、未知 shell 命名空间直接终止；直接 `CreateProcess explorer.exe <文件夹>` / `/select,` 终止后按参数转交 `win-shell.exe files`；其他用户会话/测试启动不受影响。③ `is_planned_target` 保留对 0.3.3 `HKLM\...\Winlogon\Shell` 与 0.3.4 `HKLM\...\IFEO\explorer.exe\Debugger` 旧备份目标的兼容，升级/卸载时旧备份仍校验通过并清理（新增 `legacy_explorer_ifeo_backup_entry_is_restored_and_key_removed` 等单测，演练覆盖新增 CLSID 项还原）；`--shell-no-ifeo` 兼容参数改为跳过该按用户路由。④ 版本 0.3.5 并重建安装包 |
| #213 | 多账户安全：任务管理器改按用户 App Paths 重定向 + 会话守卫 + 全局热键入口，移除全机 IFEO | 已完成（0.3.7） | ① 安装器/独立工具不再写全机 `HKLM\...\IFEO\taskmgr.exe\Debugger`：改为 `HKCU\...\App Paths\taskmgr.exe` 默认值指向安装目录 `win-taskmgr-launcher.exe`（`win-shell-launcher.exe` 的副本，文件名路由到 `win-shell.exe taskmgr`）；Taskmgr 组件同时携带 `win-shell-launcher.exe`，独立工具同步支持并保留旧备份卸载兼容。② 任务管理器备份升级为 `WINSHELL_TASKMGR_BACKUP_V2`（`app_path_existed` / `app_path`），严格解析防止损坏备份误删第三方值；升级/卸载遇到旧两行 `debugger_existed` 备份按旧版 IFEO 原样恢复并清理 WinShell-owned 旧 `Debugger`（第三方调试器不动）。③ Host 会话守卫按当前会话检测 `%SystemRoot%\System32\taskmgr.exe`（0.3.7 修正此前误按 `%SystemRoot%\taskmgr.exe` 匹配导致真实 CreateProcess 未被拦截的问题，并新增路径拼装单测），仅当 HKCU App Paths 指向本安装目录 launcher 时终止并转交 `win-shell.exe taskmgr`（决策时实时复核注册表，恢复/卸载后立即解除；高权限无法终止时仅记录一次，避免重复拉起/日志风暴）；`win-start` 的全局键盘钩子仅在接管启用时拦截 `Ctrl+Shift+Esc` 并打开 WinShell 任务管理器，未启用时完全放行原生热键。④ `restore-taskmgr.ps1/.cmd` 与帮助/提示同步按用户 App Paths 生态。⑤ 全工作区测试 **435 passed / 2 ignored / 0 failed**（`target\taskmgr-037-test.log`），改动 crate clippy 0 源码警告（`target\taskmgr-037-clippy.log`）；0.3.7 管理员 UAC 升级安装成功；实机验证 `ShellExecuteExW("taskmgr.exe")` 经 App Paths -> launcher -> `win-shell.exe taskmgr`（无 Host 守卫日志）、直接 CreateProcess `System32\taskmgr.exe` 被 Host 守卫终止并转交（`taskmgr-guard.log` 记录 `KillAndOpenTaskmgr`）、合成 `Ctrl+Shift+Esc` 由 `win-start` 钩子直接拉起（父进程为 start，无守卫日志）；HKLM IFEO taskmgr 不存在、备份 V2 正确、start/status 正常。⑥ 版本 0.3.7 安装包 SHA-256 `AB5BD865275ECF8EB11287AF486AEA14C8EF765EC5B41FB81E7EE09FC9174CB4`（`dist\WinShell-Installer-0.3.7.exe`）。 |

---

## 5. 复核结论

- 本轮三个明确可复现的对齐问题（快速设置/通知中心混在一起、进程页缺 GPU 列、推荐区泄露 `.lnk` 后缀）已修复并由隐藏桌面截图与单测复核。
- 原有任务栏分组/预览/深色菜单、开始菜单账户与全部应用、安装器 Fluent 与卸载流程未被本轮修改破坏（回归结果见任务 #123 日志）。
- 剩余差距均属于需要新数据源（ETW/功耗模型）或真实外部环境确认的项目，未用假数据填充界面。

### 5.1 全量回归与发布复核（#123）

- `cargo test --workspace`：**260 passed + 1 ignored，0 failed**（`target\align-batch2-workspace-test.log`）。
- `cargo clippy -p win-sysinfo -p win-taskmgr -p win-start -p win-shell-host --all-targets`：0 警告（`target\align-batch2-clippy.log`）。
- 隐藏桌面 debug 回归：悬停预览/×/结束应用 `RESULT_PREVIEW_HOVER_CLOSE_END=True`；任务栏单击还原 `RESULT_TASKBAR_TOGGLE=True STATE_SEQUENCE=False,True,False`；回收站确认/Win+X/固定应用菜单 `RESULT_BLACKFIX_RECYCLE_CANCEL_CONFIRM=True WINX_TRUE=True PINNED_MENU=True`。
- release 整壳审计：`taskmgr-processes.png` / `files-details.png` / `host-taskbar.png` / `host-desktop.png` 重建通过（10 列 GPU 表头在 release 截图中完整）。
- 安装包：`dist\WinShell-Installer.exe` **99,000,751 字节** / SHA-256 `D07F8782EFD6AA8CC05A419BC6460DC3AA85831B7D442598BA8EAE7D267E2BFC`（12/12 payload）。

### 5.2 对齐批次三复核（#124–#126）

- **任务栏空白处右键菜单**：`TaskbarApp` 根节点右键弹出后台线程 `TrackPopupMenuEx` 深色菜单（任务管理器 / 分隔线 / 任务栏设置）；dry-run 日志 `taskbar-menu action=taskmanager ok=true dry_run=true` 与 `taskbar-menu action=taskbar-settings ok=true dry_run=true`，Esc 取消日志 `cancelled=true`。
- **详细信息页 GPU 列**：`DetailsTable` 10 列（名称/PID/状态/CPU/内存/提交大小/线程/句柄/GPU/路径），GPU 右对齐并支持排序；远端 TEST-PC 截图显示 240 个进程与实时 GPU 值（0.1%–2.9%）。
- **采样解耦**：`Sampler::without_process_gpu()` 跳过 `ProcessGpuSampler` 初始化；`win-taskmgr` 的进程、性能、GPU 采样拆为三个后台循环，UI 线程不再同步初始化 PDH；远端老机器首屏进程列表由超过 4.2 秒空白缩短到 2.5 秒内显示。
- **远端 TEST-PC 验证**：`verification\hidden-batch3-audit.ps1` 输出 `RESULT_TASKBAR_MENU_OPEN=True TASKMANAGER_ACTION=True TASKBAR_SETTINGS_ACTION=True DETAILS_CAPTURE=True`；截图经目视确认。便携安装使用 `--takeover none`，未修改远端 Shell 注册表与服务。
- **回归与产物**：`cargo test --workspace` **260 passed + 1 ignored / 0 failed**（`target\batch3-workspace-test.log`）；`cargo clippy --workspace --all-targets` 无源码警告（`target\batch3-clippy.log`）；安装包 **99,018,625 字节** / SHA-256 `23CBA28A3A42AF834633FB7DC6D5BC97FD5868C697B081A47F58ECFADEEE8662`（`target\batch3-release2.log`）。

### 5.3 对齐批次四复核（#127–#128）

- **逐进程网络列**：`win-sysinfo::net::NetworkSampler` 使用实时 ETW `WinShellNetMonitor` 会话订阅 `Microsoft-Windows-Kernel-Network` 事件 10–13，按 PID 累计收发字节并在快照中换算 bytes/sec；启用失败自动 `ControlTraceW` 清理并保持 `available=false`，无残留会话（`logman query -ets` 已确认）。
- **电源使用情况/趋势列**：`proc_table` 新增 `PowerUsage` 五档、透明启发式评分与 `PowerHistory` EMA；进程表扩为 13 列并支持排序，状态列“正在运行”完整显示；表体常显横向滚动条以访问右侧趋势/操作列。
- **界面验证**：本机 debug/release 与远端 TEST-PC 隐藏桌面截图（`target\batch4-out3\taskmgr-processes-columns.png`、`target\batch4-release-out\taskmgr-processes-columns.png`、`<test-root>\verification\batch4-out\taskmgr-processes-columns.png`）均显示网络 `—`（非管理员）、GPU/GPU 引擎、电源使用情况/趋势值及权限提示/按钮。
- **远端安装与回归**：TEST-PC 下载新包哈希吻合，`test-batch4` 便携安装 `INSTALL_EXIT=0`（`--takeover none`，12 文件齐全，未改远端 Shell/服务）；`cargo test --workspace --no-fail-fast` **263 passed + 1 ignored / 0 failed**（`target\batch4-workspace-test.log`）；`cargo clippy -p win-sysinfo -p win-taskmgr --all-targets` 0 警告（`target\batch4-clippy3.log`）；临时探针 `etw_net_probe.rs` 已删除；安装包 **98,974,639 字节** / SHA-256 `962192C43212183DFC11DD0EE75BF665A86FB08F6F93FA10AA5EBDBE00498AE7`。
- **未实测**：ETW 提权成功路径在两端均因当前会话非管理员而未实测（`EnableTraceEx2` 返回 5）；需管理员身份运行 `win-taskmgr.exe --page processes` 后核对网络列实时数值。

### 5.4 对齐批次六复核（#129–#131）

- **托盘几何与系统图标菜单**：按 TEST-PC 原生 Win11 26300 实测对齐托盘按钮 32×40/4px gap、时钟块 68px 右对齐、溢出浮层 208px 宽/5 列/32px 格/8px 间距与内边距/两行 88px、居中 chevron 与 12px 间距；Wi-Fi/音量/电池/时钟右键改后台线程深色原生菜单（首项对应设置页 + 任务栏设置）；最右新增 6px 显示桌面热区。
- **溢出 DPI 定位修正**：首版误用任务栏外框高度（51）计算 DPI scale 得到 1.0625，客户区变成 221×51；`place_tray_overflow` 改为使用任务栏客户区 48px 与弹窗 frame 偏移，实测外框 214×51 / 客户区 208×48 / gap 12，并补 100%、150% DPI 与顶部停靠单测。
- **Win10 底座实测**：TEST-VM（Server 2022 20348，`<test-root>\test-batch6`）非 dry-run 实测 Wi-Fi 右键菜单首项实际打开内置设置“网络和 Internet”页（`tray-network-settings.png`），时钟菜单开/ESC 关闭，隐藏图标浮层 5 列网格与探针右键回调正常；测试后已恢复 explorer 与 `AutoRestartShell=1`，设备随后在环境列表离线。
- **最终包 TEST-PC 复核**：隐藏桌面 `<test-root>\verification\batch7-hidden` 实测溢出外框 214×51 / 客户区 208×48 / gap 12、Wi-Fi 深色菜单 211×59 两项、ESC 关闭；`overflow-hidden.png` 与 `wifi-menu-hidden.png` 目视确认。
- **回归与发布**：`cargo test --workspace --no-fail-fast` **267 passed + 1 ignored / 0 failed**；`cargo clippy --workspace --all-targets` 0 源码警告；`dist\WinShell-Installer.exe` **99,059,585 字节** / SHA-256 `33BFA76FC2D4E3C4067B0EE4DD52631FD0E58858D956D345B07CE67F3B71773F`。

### 5.5 任务管理器性能页硬件指标修复复核（#132）

- **内存页**：`GetSystemFirmwareTable('RSMB')` 解析 SMBIOS Type 16/17，新增 `speed_mts/slots_used/slots_total/form_factor/hardware_reserved_bytes`；右侧规格改为原生 4 项；无数据保持 `—` 不伪造；`format_mhz(0)` 改 `—`。
- **磁盘/网络页**：磁盘“页面文件”读取注册表 `PagingFiles`（支持 `?:`）显示真实“是/否”；过滤 `WAN Miniport`/`ISATAP`/`Tunnel Adapter` 伪适配器。
- **验证**：本机探针 `5600 MT/s / 2/2 / SODIMM / 844 MB`，C: page_file=true、E: false，仅真实 Wi-Fi；TEST-PC 隐藏桌面内存页 `2133 MT/s / 2/2 / DIMM / 85 MB`，磁盘 0(C:) 否、磁盘 1(D:) 是，网络侧栏仅 Wi-Fi；全工作区 **272 passed + 1 ignored / 0 failed**，clippy 0 警告；`dist\WinShell-Installer.exe` **99,073,455 字节** / SHA-256 `686C1CAE14FAD53639694535A03547F3D7AA4F363E68AFB9552A5B5ACA2643F6`。

### 5.6 托盘拖动重排、消息闪烁与点击热区复核（#133–#135）

- **拖动重排与持久化**：任务栏托盘与溢出浮层图标均支持真实鼠标左键拖动：同区换位、任务栏↔溢出区跨区移动、溢出区内部重排，松手后写入 `tray-order.txt` 与 `tray-visible.txt`；拖动中及结束后 450ms 抑制托盘点击回调。空顺序首次拖动会先物化当前可见顺序，避免索引错位。
- **闪烁**：`TrayIconServer` 注册 `RegisterShellHookWindow` 捕获 `HSHELL_FLASH(0x8006)`；`NIM_MODIFY` 图标帧变化与非空 `NIF_INFO` 也产生 6 秒注意力窗口。任务栏运行窗口按钮、固定应用按钮、托盘图标、溢出区图标按 450ms 周期显示橙色背景（RRGGBBAA `0xff8a00cc`）+ 橙色边框/下划线（`0xffb340`）；点击按钮/托盘图标或对应应用到前台清除闪烁。修复了上一版把 ARGB 当 RRGGBBAA 导致背景全透明的问题。
- **点击热区**：只有 `^` chevron 打开/关闭隐藏图标浮层；点击托盘图标只执行应用回调，点击空白关闭浮层，不再误弹。
- **验证**：TEST-PC 独立隐藏桌面（1920×1080）debug 与 release host 均通过 `TEST_A` 全部 14 项及 `TEST_B` 注入/点击清除（`max_orange_tray=1012`、`max_orange_taskbar=1205`、点击后 `orange_taskbar=0` 且 `flash clear=True`）；全工作区 **278 passed + 1 ignored / 0 failed**、clippy 0 源码警告；`dist\WinShell-Installer.exe` **99,178,835 字节** / SHA-256 `76F1443DE550365CFFF394EBE6240FFC40F29024228AA608F7F6B45A8AAF5F0D`。
- **限制**：独立桌面无 Explorer shell，系统 `FlashWindowEx` 不向隐藏桌面派发 `HSHELL_FLASH`，测试以同参数 `SHELLHOOK/0x8006` 消息注入验证宿主处理链；真实整壳登录级（无 Explorer）投递需后续在 Progman/SetShellWindow 支持后单独复核。

### 5.7 浏览器路由、安装器与 Progman 收尾复核（#100/#101/#106/#136）

- **浏览器/URL/UWP 路由**：`win-shell-launcher` 将 URL 协议/已知文件/shell 命名空间统一走 `ShellExecuteExW` 默认程序，`shell:RecycleBinFolder`/`shell:MyComputerFolder` 等映射为 `win-files --recycle-bin/--this-pc`，其余 `shell:`/`::{CLSID}` 透传；`win-files` 对非目录 `--path` 委托 `win_sysinfo::open_shell_target` 且全部为外部目标时不弹空窗口；COM 激活参数忽略并新增 `parse_cli_args` 修正 `--exe-dir` 泄漏。实测 launcher 启动 Edge 加载 `Example Domain`（约 3 秒），本机启动 UWP 计算器 `CalculatorApp` 成功。
- **安装前还原点与卸载**：TEST-PC 新安装器创建 `#8 WinShell-RS 安装前自动还原点 2026-12-23 00:22:48`（`Get-ComputerRestorePoint` 7→8）；`--takeover files` 安装后 `--uninstall --silent` 退出码 0，`Directory\shell`/`Folder\shell` 恢复空并删除安装目录；新增 `--shell-no-ifeo` 全链路（plan/engine/helper/CLI），火绒 HIPS 下带 IFEO 的 `--takeover shell` 原子回滚（退出码 1、注册表无残留、explorer 仍运行）；火绒拦截提权写 `HKCU\...\Policies\System\Shell`（Win32 5），免 IFEO 模式切换需火绒放行后复测。
- **ETW 管理员路径**：`win-sysinfo\examples\net_probe.rs` 在 TEST-PC 管理员令牌实测 `AVAILABLE=true SNAP_AVAILABLE=true TOTAL_PIDS=4 SELF_ETW_BYTES=Some(3936) HTTP_READ_BYTES=5569`，普通权限保持 `UNAVAILABLE=true`。
- **Progman/SetShellWindow**：`tray_icons.rs` 在 `GetShellWindow()==0` 时创建隐藏 `Program Manager`（类 `Progman`）并 `SetShellWindow`；隐藏桌面实测启动前 `GetShellWindow=0x0`，启动后 `hwnd=0xE0750 class=Progman title=Program Manager` 且属主为 host。

### 5.8 显示拓扑变化任务栏/开始菜单丢失修复复核（#138）

- **根因**：`win-shell-host` 仅在启动时枚举一次显示器并据此创建任务栏/桌面/弹层；登录后远程虚拟显示器（GameViewer 1920×1080）接管主屏，而启动时按 AMD 面板 2560×1600 布局，任务栏窗口排在 `y=1551..1602` 屏幕外，Win 键切换的开始菜单同样在屏幕外，表现为重启后无任务栏、Win 键无效、界面“加载不出”。
- **修复**：`main.rs` 新增 `monitor_topology_signature`（device/display_id/primary/rect/dpi，不含 rcWork）+ 700ms 轮询稳定 1.5s 后热交接：以原参数/环境拉起新 `win-shell-host.exe`（`WIN_SHELL_RELAYOUT_HANDOFF=1` 等待宿主互斥量），终止旧看门狗并由新宿主创建绑定新 PID 的看门狗，新宿主按新拓扑重建全部窗口/AppBar/弹层；`relayout.log` 记录 `display-topology-changed`。附带单测 `topology_signature_tracks_resolution_dpi_and_monitor_set`。
- **实测**：`verification\hidden-relayout-test.ps1` 在隐藏桌面真实切换 1920×1080→1600×900→1920×1080，每次均产生新 host PID 且任务栏/桌面窗口按新分辨率布局（`-3,1031,1926,51` → `-3,851,1606,51` → `-3,1031,1926,51`），期间看门狗始终只有 1 个且 `--pid` 跟随新宿主；结束后显示模式已还原 `1920x1080`，无残留进程。
- **回归与发布**：`cargo test --workspace --no-fail-fast` **284 passed + 1 ignored / 0 failed**（`target\relayout-workspace-test.log`）；`cargo clippy --workspace --all-targets` 0 源码警告（`target\relayout-workspace-clippy.log`）；`dist\WinShell-Installer.exe` **99,277,718 字节** / SHA-256 `C49D1AE79771174F066AC4F781401F420678A426795DC6CC9A2D57D264BBA838`（12/12 payload）。
- **状态更新**：#100/#101/#106/#136/#138 已完成；#94 仅保留实体设备/离线环境/CI 受限项（真实关机/睡眠、离线 Win10 底座、GitHub Actions、Hyper-V、火绒放行后 `--shell-no-ifeo` 真实切换复测）。
### 5.9 内置设置窗口对齐原生 Windows 11 设置复核（#139–#141）

- **路线确认**：Win11 Pro 无 Explorer 接管环境无法激活原生设置 UWP（`0x80040900` / ~45s 超时；Shell Launcher v2 仅 Enterprise/Edu/IoT），保留内置 GPUI 设置窗口 + 真实 Win32/WinRT API + 原版控制面板 applet 承接深层页面；原生基线 `target\settings-audit\native-*.png` / `native-*-uia.txt`。
- **设置重写**：`settings_ui.rs` 1244×960（最小 1000×640）原生风格布局——顶栏返回/“设置”/500px 左对齐搜索框、300px 侧栏账户卡（读取 `IdentityCRL` 邮箱 + 首字母头像）、12 顶级导航、可点面包屑与历史栈、右下角 Toast；主页真实壁纸/设备信息/推荐设置/6 主题/蓝牙开关；系统与系统信息页后台 `PerfSampler` 展示真实 CPU 频率/核心/线程、RAM 5600 MT/s/插槽、双 GPU、存储；屏幕真实显示器画布/缩放%/亮度滑条（窗口宽度自适应坐标）；声音真实主音量/静音；个性化真实壁纸预览/浅深色切换；网络/蓝牙真实无线电开关；任务栏显示秒与游戏模式真实注册表开关；时间和语言 `GetLocalTime` 本地时间；其余页面路由原版控制面板/安全中心/任务管理器。搜索归一大小写/连字符/空格并支持中英文别名（`wifi`→网络页/Wi-Fi 开关），失败场景修复为可命中并跳转。
- **URI 路由**：`settings_launcher::settings_page_for_uri` 扩展 `system`、`timelanguage`、`dateandtime`、`region`、`keyboard`、`gaming`、`privacy`、`windowsdefender*`、`devices`、`defaultapps` 等映射，调用仍为非阻塞 spawn。
- **验证**：`cargo test --workspace --no-fail-fast` **289 passed + 1 ignored / 0 failed**（`target\test-workspace-settings.log`）；`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-settings.log`）；隐藏桌面 15 页全部正常打开截图（`target\settings-audit\win-*.png`、`win-late-*.png`），空闲 3s CPU 0.078s、`WM_CLOSE` 后进程退出、导航/返回/面包屑/搜索跳转日志命中、任务栏显示秒与游戏模式开关两次切换并还原（`1→0→1`、`0→1→0`）。
- **残余差异**：账户显示名原生“示例用户”源自微软账户缓存，当前回退用户名 `<user>` + 邮箱，头像首字母；更新真实下载、通知、Night light/HDR、语言包等深层 UWP 功能仍由原版 applet/系统服务承接；安装包已重建 `dist\WinShell-Installer.exe` 99,411,350 字节 / SHA-256 `B1D894B9B8F2279A1FED92EB33835960CFC6FFD6D535827E9C85F4E297A22287`。

### 5.10 原生菜单置顶、托盘溢出外点缩回与设置内容补齐复核（#142–#146）

- **任务栏重复右键**：`popup_owner.rs` 改用注册顶层透明 topmost owner + 全局活动 owner 串行取消（`WM_CANCELMODE` 超 70ms 补 `WM_CLOSE`）；隐藏桌面菜单探针 `menu_probe` 在隐藏桌面连续 6 次打开桌面背景/文件条目/回收站原生菜单均出现 `#32768` 且 Z 序在 `WinShellNativeMenuOwner` 之前（6/6），取消均返回 None。
- **桌面右键菜单**：新增 `desktop_menu.rs` 原生顶层菜单（排序子菜单/刷新/新建子菜单/显示设置/个性化/显示更多选项，条目/回收站/此电脑/其他项完整），脱离置底桌面窗口；`main.rs` 旧窗口内菜单移除并加 `context_menu_gen` 防代际竞态。
- **托盘溢出外点缩回**：15ms 轮询 `GetAsyncKeyState` 按下沿，光标不在溢出窗/chevron 触发矩形即隐藏且不吞点击；代际 token + 统一 `hide_tray_overflow_window()`；纯判定函数单测通过。
- **设置补齐**：内置存储页（真实磁盘容量/进度条，修复 `(C:) (C:)` 重复）、网络页真实适配器/IP/链路速率卡片、真实系统主题卡片 7 项（修复 `aero.theme` ANSI 字节导致缺失，`SHLoadIndirectString` 本地化名称）、时间页真实时区“中国标准时间（UTC+08:00）”与 1 秒实时时钟。隐藏桌面截图 `target\settings-audit\win-batch-storagesense.png`、`win-batch-network-status.png`、`win-batch-personalization.png`、`win-batch-dateandtime.png` 目视确认。
- **门禁与产物**：全工作区 **294 passed + 1 ignored / 0 failed**（`target\test-batch-fixes.log`）；clippy 0 源码警告（`target\clippy-batch-fixes.log`）；`dist\WinShell-Installer.exe` **99,433,412 字节** / SHA-256 `725BE459FF1602C1FD445618057459E6817D1DD9F80602EEEF4AFF3C79B1DDDF`（`target\build-installer-batch.log`）。
- **未实测项**：真实物理鼠标点击溢出层外侧（本机用户正在使用，未注入全局鼠标；几何判定单测已覆盖）；真实实体桌面中“应用窗口最大化时右键桌面菜单浮于其上”的视觉确认（隐藏桌面探针已确认 `#32768` 位于 Z 序首）。

### 5.11 托盘箭头方向、内部托盘图标过滤与无黑框启动复核（#147–#150）

- **chevron 方向**：`TaskbarApp.tray_overflow_open` + 80ms 可见性跟踪任务；收起显示 `IC_CHEVRON_UP`，点击展开立即切 `IC_CHEVRON_DOWN`，再次点击或任何外部关闭后恢复上箭头；隐藏桌面 debug/release 截图 `target\recycle-hidden-tray-{1-closed,2-open,3-reclosed}.png` 上/下/上通过。
- **溢出层内部图标过滤**：根因是宿主拉起 `win-start --tray` 时注册了“win-start 开始菜单”通知区图标；`win-start` 新增 `--no-tray-icon`（保留隐藏 IPC 消息窗口与 Win 键钩子，仅跳过 `Shell_NotifyIconW(NIM_ADD/NIM_DELETE)`），宿主启动开始菜单/搜索均传入；`library.rs` 增加 `is_internal_shell_tray_entry` 对 `win-start.exe`/`win-shell-host.exe`/`win-shell-launcher.exe`/`win-shell-watchdog.exe` 做列表级兜底过滤并新增单测。隐藏桌面启动第三方托盘图标并点击开始后，`tray.log` 仅 1 个第三方图标，溢出层截图 `target\recycle-hidden-tray-overflow-with-start.png` 无开始菜单后台图标。
- **无黑框启动**：`win-shell-launcher.exe` 与 `win-shell-watchdog.exe` 改为 GUI 子系统（PE subsystem=2），消除 IFEO 分流/看门狗启动时的控制台黑框；launcher 通过 `AttachConsole` + `CONOUT$` 保留控制台 `--dry-run` 输出（重定向验证通过）；`win-shell-host`、`win-sysinfo`、`settings_launcher`、`settings_ui`、`shell_host`、`win-files`、watchdog、installer 还原点辅助进程所有内部 `Command` 路径统一 `CREATE_NO_WINDOW`（新增 `launch_background_task`），Win+X 的 shutdown/rundll32/管理工具与设置内置命令不再弹黑框，终端入口仍保持可见。
- **门禁与产物**：全工作区 **295 passed + 1 ignored / 0 failed**（`target\test-batch-current.log`）；clippy 0 源码警告（`target\clippy-batch-current.log`）；`dist\WinShell-Installer.exe` **99,497,412 字节** / SHA-256 `8842250402D2D6C6582CAB1E7E4D7D9CE45C3B2F9F24E0DFC423F733AC692A06`（`target\build-installer-batch.log`），上传 `<已移除的下载链接>`。
- **环境说明**：`omni_device_use` 仍因 `CU_PREPARATION_FAILED` 不可用，全部界面复核改用隔离隐藏桌面；既有实体设备/离线环境受限项（#94）继续保留。

### 5.12 任务栏设置页补齐对齐方式、搜索与任务视图（#151–#153）

- **原生对照审计**：`target\settings-audit\native-taskbar.png` 显示原生任务栏页包含“任务栏项（搜索下拉、任务视图开关）”与“任务栏行为（任务栏对齐方式等）”；此前内置任务栏页只有显示秒开关与相关设置入口。
- **实现**：`desktop_style.rs` 新增三项任务栏设置读取（`TaskbarAl` 0=左对齐、`ShowTaskViewButton` 默认开、搜索优先读取 WinShell 自有 `Software\WinShell-RS\Taskbar\SearchVisible` 并回退原生 `SearchboxTaskbarMode`）及默认值单测；`TaskbarApp` 1 秒刷新并实时应用居中/左对齐布局及搜索、任务视图按钮显隐；`settings_ui.rs` 按“任务栏项 / 任务栏行为 / 相关设置”分组，新增搜索与对齐胶囊行、任务视图开关，保留显示秒开关，并补充搜索索引与单测。
- **隐藏桌面实测**：`target\style-audit\test-taskbar-settings.ps1` 在独立互斥体隐藏桌面真实点击设置页：三行点击后注册表变 `0/0/0`（隐藏搜索、关闭任务视图、左对齐），截图 `target\recycle-hidden-taskbar-settings-3-left-hidden-buttons-release.png` 图标左对齐且两枚按钮消失；再次点击恢复 `1/1/1`，截图 `target\recycle-hidden-taskbar-settings-5-center-restored-release.png` 回到居中并恢复两枚按钮；设置日志、任务栏样式日志逐项命中，debug/release 双版本通过，测试后注册表还原（均缺省）且无残留进程。
- **门禁与产物**：全工作区 **296 passed + 1 ignored / 0 failed**（`target\test-batch-current.log`）；clippy 0 源码警告（`target\clippy-batch-current.log`）；`dist\WinShell-Installer.exe` **99,509,188 字节** / SHA-256 `FB30E9D976933F9B0E5A4E56F5555BD2B8CD5D4038B9996D4FD6E70EB18CC11E`（`target\build-installer-batch.log`），上传 `<已移除的下载链接>`。
- **限制说明**：当前环境无 `computer_use_tool(plane="bu")` / `omni_device_use` 不可用，沿用隔离隐藏桌面操作验证；任务栏自动隐藏、边缘停靠与更多原生任务栏行为继续保留为后续对齐项。

### 5.13 任务栏四向停靠与行为开关补齐（#154–#156）

- **原生对照**：控制电脑技能恢复后用 `omni_device_use` 复核 Win11 26H2 任务栏设置页，确认“任务栏位置”四卡与“显示任务栏应用上的闪烁”“单击任务栏右下角以显示桌面”复选框；本轮补齐对应读写与四向停靠。
- **四向停靠**：`desktop_style.rs` 读取 `HKCU\Software\WinShell-RS\Taskbar\Position`（`bottom/top/left/right`，缺省/未知为底部）；`TaskbarApp` 与宿主按 `--dock`/注册表布局任务栏、桌面开始锚点和溢出浮层，`start_display_relayout_watcher` 在停靠边或显示拓扑变化时 handoff 新宿主；垂直任务栏运行指示条贴停靠侧、时钟 48px 容器内单行显示，顶部停靠时指示条/底边框翻转；开始菜单四向锚定且不覆盖任务栏。设置页新增四张位置预览卡、“显示任务栏应用上的闪烁”和“单击任务栏右下角以显示桌面”开关行，并补充搜索索引；相关设置的显示设置说明改为通用文本。
- **隐藏桌面实测**：`target\style-audit\test-taskbar-dock.ps1` 在 debug 与 release 均通过：位置 `top → left → right → bottom` 对应外框 `-3,-1 1926×51`、`-3,-1 54×1083`、`1869,-1 54×1083`、`-3,1031 1926×51`，每步新宿主 PID 且日志 `display-topology-or-dock-changed … action=handoff`；开始菜单锚定 `637,55` / `53,351` / `1221,351`（646×723）；两开关 `TaskbarFlashing`/`TaskbarSd` 均 `1→0→1` 并输出 `toggle=taskbar-flashing/taskbar-show-desktop`；退出后 `restored Position= Flashing=1 TaskbarSd=1 leftover_windows=0`，release 截图 `target\recycle-hidden-taskbar-dock-*-release.png` 目视确认。
- **门禁与产物**：全工作区 **299 passed + 1 ignored / 0 failed**（`target\test-batch-current.log`）；clippy 0 源码警告（`target\clippy-batch-current.log`）；`dist\WinShell-Installer.exe` **99,529,156 字节** / SHA-256 `5C001E0272AF1DF71B77B9B00FC99292B32DDA1B0F1ED5669930795CBC8B2A8C`（12/12 payload，`target\build-installer-batch.log`），上传 `<已移除的下载链接>`。
- **剩余**：任务栏大小、自动隐藏、徽章、所有显示器上显示任务栏、共享窗口、合并任务栏按钮、小图标、更多系统托盘图标等仍为后续对齐项；本批隐藏桌面为 96 DPI，垂直布局高缩放视觉未单独复测；#94 环境受限项保留。

### 5.14 全屏游戏时任务栏自动隐藏（#157–#159）

- **查询与根因**：英雄联盟 `game.cfg` 为 `WindowMode=2`、`2560×1440`，昨晚 `r3dlog` 记录 `PresentMode: Borderless`；WinShell 自定义任务栏此前没有任何全屏检测逻辑，始终作为顶层窗口显示。原生 Explorer 会在前台窗口客户端区域覆盖显示器时自动隐藏任务栏，本批补齐该行为。
- **判定与显隐**：`win-sysinfo::shell_windows` 新增 `FullscreenWindowInfo`、`foreground_fullscreen_window()` 与 `fullscreen_window_info(hwnd)`：基于前台窗口可见/非最小化/非 cloaked/非本进程、客户端矩形覆盖所在显示器（2px 容差）、排除普通最大化/分层/透明/工具窗/NoActivate/shell 管道并尊重 `NonRudeHWND`；`TaskbarApp` 每 250ms 评估一次，按显示器匹配后隐藏任务栏并收起预览/溢出，记录 `fullscreen hidden`；最小化、Alt+Tab、退出后通过 `SW_SHOWNOACTIVATE + HWND_TOPMOST` 恢复且不抢焦点，记录 `fullscreen restored`；新增纯函数单测覆盖几何与样式分类。
- **验证与发布**：隐藏桌面 `target\style-audit\test-taskbar-fullscreen.ps1`（`fullscreen-fixture.ps1` 生成普通最大化/窗口/无边框全屏夹具，`--dry-run-open` 下以 `WIN_SHELL_TEST_FULLSCREEN_HWND_FILE` 注入夹具 HWND，因隐藏桌面 `GetForegroundWindow()` 为 0）在 debug/release 均通过：最大化与窗口夹具不隐藏；`1920×1080` 无边框“League of Legends (TM) Client”夹具触发一次隐藏与日志；最小化恢复、重新激活再次隐藏、关闭再次恢复，`leftover_windows=0`（`target\fullscreen-test-release.log`）。全工作区 **301 passed + 1 ignored / 0 failed**（`target\test-fullscreen-workspace.log`），clippy 0 源码警告（`target\clippy-fullscreen-workspace.log`）；`dist\WinShell-Installer.exe` **99,554,244 字节** / SHA-256 `8891D62CCBF14B802192AC405CF67B95245AADD7EFEC380E64BE93A76CFA144D`（12/12 payload，`target\build-installer-fullscreen.log`），上传 `<已移除的下载链接>`。
- **限制与剩余**：隐藏桌面为 96 DPI，未在高缩放实体桌面复测；未实际启动 LoL 对局，按游戏日志/配置与同几何无边框夹具验证；常驻自动隐藏任务栏设置与边缘悬停唤出仍为后续项；#94 环境受限项保留。

### 5.15 Windows 11 26H2 开始菜单主体重做与遗留项补齐（#168–#172，2026-12-23）

- **原生审计**：开始菜单宿主现为 `SearchHost.exe` 的“搜索”窗口；`verification\capture-native-start-26h2.ps1` 与 `native-start-interact.ps1` 采集 858×890 面板、8 列固定区、内联全部区（类别/网格/列表）、视图菜单、类别卡、账户/电源弹层、固定应用右键与 Edge 搜索页到 `target\native-start-26h2\`，详见 `docs\alignment-audit-2026-12-23.md` 第 7 节。
- **首页与全部应用（#168 完成）**：`shell_host.rs` 常量改为 858×890、底部 gap 0 并更新四向/DPI 定位单测；`win-start` 重写为吸顶搜索框 + 8 列固定区 + 内联“全部”区，移除推荐区与独立全部应用翻页。新增 `AllAppsView::{Categories,Grid,List}` 与视图菜单（当前项 ✓）；支持 `--view`、`--all-apps` 兼容映射列表、`WIN_SHELL_START_VIEW` 与 `%LOCALAPPDATA%\win-shell-rs\start-view.txt` 持久化。类别视图 4 列 154×156 卡片（2×2 图标，顺序 高效工作/其他/娱乐/实用程序与工具/辅助功能）可进入分类网格并返回；网格 8 列 48px 按首字母分组；列表单列 52 行高 32px 图标。`library.rs` 新增真实已安装应用的名称启发式分类与分组（每个应用恰归一类，不丢应用）。
- **底栏、账户/电源与右键（#169 完成）**：底栏左侧 30px 真实头像 + 用户名，右侧 34px 手机连接（优先 Phone Link，回退设置蓝牙页）/设置/电源；账户弹层 360 宽，读取 `IdentityCRL\UserExtendedProperties` 的真实 MSA 邮箱，新增 `win_sysinfo::current_account_picture(preferred_size)` 从 `%PUBLIC%\AccountPictures\<SID>` 按 48/192 选择最接近缓存并直读 JPEG（`IconLoader` 支持 JPEG 魔数、`request_urgent` 需求插队、版本号在预加载前捕获以消除图标竞态）；弹层含 Microsoft 四色标/注销、真实头像与邮箱、我的 Microsoft 帐户、M365/OneDrive/福利链接；电源弹层四项锁定/睡眠/关机/重启；固定应用右键菜单 190 宽含左移/右移（真实持久化）、取消/固定、创建新的应用文件夹、管理、属性、映射/断开网络驱动器、条件显示从任务栏取消固定、六个真实用户文件夹。
- **双栏搜索（#170 完成）**：非空查询左栏 410 宽“最佳匹配”蓝色竖条卡 + 其余应用 + `matching_settings` 真实内置设置建议（12 条可跳转）；右栏 340 宽详情卡（名称/应用/68px 图标/打开/选项/操作），Edge 显示“新建窗口(N)”与“新建 InPrivate 窗口(I)”（`--inprivate` 启动）；右上角 Rewards 圆圈 1（打开真实 Rewards 账户页）/手机连接/设置三控制；非空与空查询页底部均渲染 374×42“搜索索引已关闭。/重新打开索引”状态条，由 `win_sysinfo::query_service_config("WSearch")` 真实读取本机 Stopped/Disabled，点击链接走提权 PowerShell 重新启用（支持 dry-run 验证夹具）。
- **遗留项补齐（#172 完成）**：`AppFolder` 模型 + `start-folders.txt`/`WIN_SHELL_START_FOLDERS` TSV 持久化 + `folder|<id>` pin token；右键“创建新的应用文件夹”迁移固定应用并打开文件夹视图，52×52 瓷砖单图标/2×2 预览，点击进入成员网格（Esc 返回），拖入固定应用会移入文件夹并持久化，空文件夹自动清理。账户弹层展开时动态将宿主窗口向显示器左侧扩 70 logical px（`set_own_window_outer_rect`），弹层渲染于 root 左 0，关闭/切换/启动等路径统一折叠恢复。`shell_host.rs` 新增 `start_menu_logical_height_for_dock` 按停靠/任务栏保留区/缩放计算 min(890, available)，短屏窗口与定位使用自适应高度（1366×768@100%→720、1280×720→672、1280×600→552、1920×1080→890）。
- **回收站清空弹窗与空状态（本批新增）**：桌面原生菜单 `DesktopMenuTarget::RecycleBin` 增加 `empty`，空回收站时“清空回收站”使用 `MF_GRAYED|MF_DISABLED`（单测覆盖 `state=0x3` 语义）；`empty_recycle_bin` 入口再次校验空状态防绕过。桌面确认由不随主题的原生 `MessageBoxW` 改为 420×228 置顶工具窗口 `RecycleConfirmApp`（`WinShellRecycleConfirm`），按 `ShellPalette` 使用深色 #2B2B2B/浅色 #FFFFFF surface、palette 文字与边框、危险红按钮，同一窗口显示确认→扫描/进度 done/total→关闭；空状态确认按钮禁用且无点击回调。
- **门禁与隐藏桌面实测**：`cargo test -p win-start` **21 passed**、`cargo test -p win-sysinfo` **99 passed**、`cargo test -p win-shell-host` **37 passed**，均 0 failed；`cargo clippy -p win-start -p win-sysinfo -p win-shell-host` 0 警告。`verification\hidden-start-26h2-audit.ps1` 在独立隐藏桌面以隔离 fixture 验证首页/视图/类别/列表/网格、文件夹创建/拖入/成员打开/重排、右键菜单、搜索页索引条与 dry-run 点击、账户弹窗窗口外扩 70px（`ACCOUNT_EXPANDED rect=458,70,934x893`/`ACCOUNT_COLLAPSED rect=528,70,864x893`）及 1366×768 短屏（`SMALL_WINDOW rect=251,-1,864x723`），输出 `target\start-26h2\*.png` 与 `audit.log`。新增 `verification\hidden-recycle-dialog-test.ps1` 在隐藏桌面深/浅主题双测：确认窗 `420×228`、`TOPMOST=True`、背景像素 `#2B2B2B`/`#FFFFFF`；取消保留夹具、确认清空且保留 `desktop.ini`；清空后菜单项 `state=0x3` 且点击/回车不弹窗，`RESULT_THEME_RECYCLE_DIALOG=True`。
- **明确剩余**：用户名仍为本地 `<user>`（原生显示 MSA 缓存名“示例用户”）；应用文件夹重命名/取消分组/拖出等增强未做；分类为名称启发式；搜索索引真实 UAC 与 Rewards 外部网页未在隐藏桌面逐项点验；映射/断开网络驱动器、属性、从任务栏取消固定等系统交互待人工验收；账户左溢/短屏在 96 DPI 隐藏桌面验证，高缩放实体桌面待复测；本轮未重建安装包（#166 待执行）。

### 5.16 远程 Win10 兼容实测、开始菜单修复与颜色模式拆分（#173/#174，2026-12-23）

- **远程环境**：`TEST-VM` 实为 Windows Server 2022 Standard Build 20348.5761（1920×982、96 DPI，`AppsUseLightTheme=1`、`SystemUsesLightTheme=0`，无 `SegoeIcons.ttf`、无 `rstrui.exe`/`srclient.dll`）；通过控制电脑技能实际启动核对宿主、开始菜单、资源管理器、快速设置、日历、托盘菜单和设置窗口。
- **第一批 Win10 修复（已完成）**：① `win-installer` 检测 `rstrui.exe`/`srclient.dll`，缺失自动跳过还原点（`RestorePointSkipReason::{TestMode,SystemRestoreUnavailable}`），远程无测试变量静默安装 `EXIT=0`、12 组件成功；② `win-files` 按 `SegoeIcons.ttf` 存在与否在 `Segoe Fluent Icons` / `Segoe MDL2 Assets` 间回退，远程图标恢复；③ `winui-core` 新增 `ThemeScope::{Apps,System}`，`SystemUsesLightTheme` 驱动宿主/任务栏/开始/快速设置/日历，`AppsUseLightTheme` 驱动应用/设置，远程实测深色任务栏/开始/快速设置/日历、浅色 `win-files` 与设置；④ `win-start` 本地账户弹层走紧凑本卡片（无 Microsoft/OneDrive 行）；⑤ `render_pin_menu` 删除误混入的桌面菜单项。首批安装包 SHA-256 `1ADA875E…`，远程 `<test-root>\test-win10-fixes` 已验证。
- **开始菜单远程缺陷修复**：① 固定项长标签 `render_pinned_tile` 由居中 flex+truncate 改为普通块 `.w_full().min_w_0().h(30).px(2).text_center().text_size(12).line_height(14).line_clamp(2).text_ellipsis()`，`Windows Media Player Legacy` 夹具显示两行居中省略无残裁（`target\start-gutter4\home.png`）；② 账户弹层展开的 gutter 白条根因是点击监听器内同步 `SetWindowPos` 触发 `WM_SIZE` 时 GPUI resize 回调无法重入已借用 App，viewport 仍为 858；`expand_account_overflow(&mut self, cx)` 改为立即设 `account_gutter_px=extra` 并经 `cx.spawn` + 8ms 延后 `set_own_window_outer_rect`（失败回滚），`start-root` 扩展时使用 `root_bg`。隐藏桌面本地账户深色复核 `target\start-local-account-dark\account-popup.png` 934×893、x=3..930 全 `#202020`；`hidden-start-26h2-audit.ps1` 加 900ms 等待并改 UTF-8 无 BOM fixture 读写。
- **Win10 颜色模式拆分（#162 部分）**：`settings_ui.rs` 新增 `system_light`、`split_theme_modes_for_build`/`uses_split_theme_modes()`（Build < 22000）、`render_mode_choice_row`、`apply_theme_scope` 及单测；Win10 设置首页个性化卡片与个性化页显示独立“Windows 模式”（写 `SystemUsesLightTheme`）与“应用模式”（写 `AppsUseLightTheme`）两行，不再同时写两个值并只显示单一“选择模式”；广播 `ImmersiveColorSet`，`apply_theme_mode` 同步两个字段。已知限制：宿主/开始菜单仍只在启动时读取主题，单独切换作用域后已运行的任务栏/开始菜单需重启宿主刷新；#162 其余项与热重读仍待办。
- **回归与发布**：`cargo test --workspace --no-fail-fast` **312 passed + 1 ignored / 0 failed**（`target\test-win10-theme-workspace.log`；`win-shell-host` 38 passed）；`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-win10-theme-workspace.log`）；隐藏桌面本地账户审计 `CHILD_EXIT=0`。重建 `dist\WinShell-Installer.exe` **99,714,041 字节** / SHA-256 `D88F640B6A02CEB49AC566157BA6E8892167651F0CD92FA506A9FE1862991F33`（12/12 payload，`target\build-installer-win10-split.log`），上传 `<已移除的下载链接>`。
- **远程最终验收（已完成）**：#174 标记完成。远程重新上线后用 `curl.exe -L --retry 3` 下载最终包到 `<test-root>\WinShell-Installer-win10-split.exe`（SHA-256 `D88F640B…` 与主机一致），静默安装到 `<test-root>\test-win10-final`（`EXIT=0`、12/12、无还原组件已跳过）。GCU 实机核对：深色任务栏正常；设置个性化页两行独立 `Windows 模式`/`应用模式`，点击分别只写 `SystemUsesLightTheme`/`AppsUseLightTheme` 并 Toast、界面与 palette 即时刷新；开始菜单深色首页 `Windows Media Player` 两行标签；本地账户弹层外扩整窗深色无白条；测试后进程清理、注册表恢复 `APPS=1 SYSTEM=0`。远程环境仍为 Server 2022 20348 而非消费级 Win10 22H2（#94 保留）。
- **剩余**：#160 其他系统托盘图标已落地（见 5.17），共享任何窗口/输入图标等仍待办；#162 其余项与实时热重读、#165、#166 继续推进，`#94` 环境受限保留。

### 5.17 其他系统托盘图标真实设置页与托盘热重载（#160 部分，2026-12-23）

- **快照与热重载**：`library.rs` 新增 `TrayIconSnapshotEntry`、`tray_snapshot_path()`（`WIN_SHELL_TRAY_SNAPSHOT_FILE`，默认同目录 `tray-icons.tsv`）、`serialize_tray_snapshot`/`parse_tray_snapshot`/`load_tray_snapshot`/`save_tray_snapshot`（内容未变不写盘）与单测；`main.rs` 主任务栏每秒写出第三方托盘图标（标题为空回退 exe 文件名，排除内部 Shell 项），每 4 个 250ms tick 重载 `tray-visible.txt`/`tray-order.txt` 到共享 Arc 并同步 UI 状态，约 1 秒内热生效。
- **设置页**：`settings_ui.rs` 新增 `SettingsPage::OtherTrayIcons`（`othertrayicons`，面包屑 个性化 › 任务栏 › 其他系统托盘图标）、任务栏页“其他系统托盘图标”入口、搜索关键词与快捷入口；页面每秒读取快照与可见性，逐项显示标题/owner/开/关胶囊，点击直接读写 `tray-visible.txt`、弹 Toast 并记录 `toggle=tray-icon key=... visible=... saved=...`；空状态显示提示。
- **验证**：`verification\probe-other-tray-icons.ps1` 在隐藏桌面以微信/云盘同步双项 fixture 测试：初始仅微信开；点云盘同步后 `tray-visible.txt` 变 `exe:cloudsync.exe|2;exe:wechat.exe|1`、界面变“开”（`target\recycle-hidden-other-tray-icons-after-enable.png`）；关微信后仅剩云盘同步（`...-after-disable.png`），日志 `saved=true`。`verification\probe-host-tray-snapshot.ps1` 确认宿主创建快照文件。`cargo test --workspace --no-fail-fast` 全部通过，`cargo clippy --workspace --all-targets` 0 源码警告。安装包尚未含本轮改动，#166 发布时重建。
- **剩余**：从任务栏共享任何窗口、表情符号/笔菜单/触摸键盘/虚拟触控板、继续(Xdr)、多屏任务栏应用位置模式。
### 5.18 个性化强调色、透明效果与任务栏强调色设置（#162 部分，2026-12-23 续）

- **实现**：`win-sysinfo::desktop_style::encode_accent_color`（`0xFFBBGGRR`）及单测；`settings_ui.rs` 新增 `accent_rgb`/`transparency_enabled`/`accent_on_taskbar` 字段与初始化；个性化页新增十色“强调色”卡（Windows 蓝/青蓝/青色/绿色/橙色/红色/洋红/紫色/蓝紫/金色，当前色带勾选环），点击写 `DWM\AccentColor` 与 `DWM\ColorizationColor`、广播 `ImmersiveColorSet`、更新 `palette.accent` 与 Toast/日志；新增“透明效果”（`EnableTransparency`）与“在“开始”和任务栏上显示强调色”（`ColorPrevalence`）两行真实开关，均广播并记录日志；搜索关键词补充“强调色/透明效果”。
- **验证**：`verification\probe-personalization-color.ps1` 隐藏桌面实测（保存并恢复注册表）：初始 `accent=0xFFD47800 colorization=0xC4007800 transparency=1 prevalence=0`；点橙色后 `AccentColor=0xFF1050CA`、`ColorizationColor=0xC01050CA`，截图 `target\recycle-hidden-personalization-color-accent-orange.png` 显示按钮/选中环/勾选环即时变橙、Toast“强调色已更新为 #CA5010”；透明效果 1→0→1、任务栏强调色 0→1→0，日志全部成功；`finally` 恢复原值。全工作区 **313 passed + 1 ignored / 0 failed**（`target\test-color-workspace.log`），Clippy 0 源码警告（`target\clippy-color-workspace.log`）。
- **剩余**：宿主/开始菜单实时热重读材质与强调色、锁屏/文本输入/开始菜单布局；时间语言、显示声音存储其余项与 #165、安装包重建（#166）继续推进。

### 5.19 存储感知真实开关与清理期限（#162 部分，2026-12-23 续）

- **实现**：`win-sysinfo::desktop_style` 新增 `storage_sense_enabled`/`storage_cleanup_days`/`storage_recycle_days`/`next_storage_days` 与单测（读写 `StoragePolicy\01`、`\256`、`\128`，期限选项 1/7/14/30/60/90 天循环）；`settings_ui.rs` 存储页新增“存储感知”真实开关、“临时文件清理期限”和“回收站保留期限”可切换胶囊（写入注册表并 Toast/日志），搜索关键词补充“存储感知/自动清理”。
- **验证**：`verification\probe-storage-sense.ps1` 隐藏桌面实测并恢复注册表：初始 `on=1 cleanup=30 recycle=30`，开关 `1→0→1`，两项期限 `30→60`（日志 `toggle=storage-sense`、`storage-sense=cleanup-days value=60`、`storage-sense=recycle-days value=60`），截图 `target\recycle-hidden-storage-sense-before.png`/`-off.png`/`-cleanup-60.png`/`-recycle-60.png`；`finally` 恢复原值。全工作区 **313 passed + 1 ignored / 0 failed**（`target\test-storage-workspace.log`），Clippy 0 源码警告（`target\clippy-storage-workspace.log`）。一键立即清理/下载文件夹清理与其余 #162 项仍待办。

### 5.20 任务栏共享窗口模式、游戏捕获与隐私常规开关（#160/#165 部分，2026-12-23 续）

- **实现**：任务栏页新增“从任务栏共享任何窗口”胶囊（`Explorer\Advanced\TaskbarSn` 1/2/3/0 循环，Toast/日志 `taskbar=share-mode`）；游戏页新增“录制游戏片段（游戏捕获）”开关（`GameDVR\AppCaptureEnabled`）；隐私页新增广告 ID（`AdvertisingInfo\Enabled`）、网站语言列表访问（`HttpAcceptLanguageOptOut`）、应用启动跟踪（`Start_TrackProgs`）三项真实开关；搜索关键词补充“共享任何窗口/共享窗口/share”。
- **验证**：`verification\probe-privacy-gaming.ps1` 隐藏桌面实测并恢复注册表：隐私 `ad=0→1`、`lang=missing→1`、`track=missing→0`；游戏捕获 `capture=0→1`；日志与截图 `target\recycle-hidden-privacy-after-toggles.png`/`gaming-after-capture.png` 正常；测后注册表恢复原值。
- **剩余**：任务栏原生共享按钮/输入托盘图标/继续(Xdr)、蓝牙设备/网络列表/应用列表/更新状态等深层设置及安装包发布（#166）继续推进。

### 5.21 新批安装包发布与 TEST-PC 远端实测（#166，2026-12-23）

- 全工作区回归 313 passed + 1 ignored / 0 failed、Clippy 无源码警告；重建 `dist\WinShell-Installer.exe`（99,795,403 字节，SHA-256 `13B44F48…FF0F3`）。
- TEST-PC 远端静默安装至 `<test-root>\test-r481`（12/12 文件），实测隐私三开关、游戏捕获开关与任务栏“从任务栏共享任何窗口”胶囊均真实写注册表并刷新 UI；测后恢复原注册表并清理测试进程。

### 5.22 任务栏托盘图标拖回隐藏区修复（#175，2026-12-23 续）

- 修复托盘图标只能从隐藏区拖到任务栏、不能从任务栏拖回隐藏区的问题：拖动离开任务栏时通过 `show_tray_overflow_at(..., via="drag")` 自动打开隐藏图标浮层，松手落在浮层即隐藏并保存偏好，取消拖动自动收起浮层；`toggle_tray_overflow` 复用同一显示函数。
- 新增 `verification\probe-tray-drag-back.ps1` 隐藏桌面通过，原托盘交互回归 `TEST_A_SUMMARY` 14 项全 True（`FLASH_FINAL_SUMMARY` 的 `taskbar_btn_click_ok=False` 为既有项）；全工作区 313 passed + 1 ignored / 0 failed，Clippy 无源码警告；重建安装包并已在远端 TEST-PC（Build 26300）安装且实机探针通过（`open_via_drag=True drag_open_event=True drag_end_hidden=True hidden_ok=True`）。
- 差异复查确认仍待后续：`MMTaskbarMode` 多显示器任务栏应用显示模式/二级任务栏应用按钮；隐藏区拖回任务栏按落点插入；输入托盘图标/继续(Xdr) 与深层设置项（`#94`）。

### 5.23 多显示器任务栏应用模式与拖回落点插入（#176，2026-12-23 续）

- 新增 `MMTaskbarMode`（0/1/2）解析、读写与 `TaskbarAppPlacement` 单测；`ShellWindow` 记录 `monitor: ScreenRect`，支持按窗口所在显示器过滤。设置 → 任务栏新增“多个显示器上的任务栏应用”循环项并写入注册表、广播与 Toast；任务栏按策略显示固定项/本屏窗口组，二级任务栏不再被 `is_primary` 一刀切禁用应用按钮。
- 托盘隐藏区图标拖回任务栏按落点索引插入：`tray_taskbar_slot_geometry` 计算横/纵任务栏可见托盘图标中心，`tray_taskbar_drop_index` 决定插入位，旧回归断言同步更新。
- 验证：全工作区 **314 passed + 1 ignored / 0 failed**，Clippy 无源码警告；主机隐藏桌面 `probe-mm-taskbar-apps.ps1` 通过（模式 0→2 热更新并产生 1010 像素差异，恢复一致），托盘交互回归 `order_ok=True back_visual=True`；远端 TEST-PC 安装新包 `<test-root>\test-mm` 后同探针显示双任务栏均热更新（`center_diff_px=750`、`primary=true/false` 日志齐全）。新包 99,810,251 字节 / SHA-256 `1B986FEF…E66DFB`（`<已移除的下载链接>`）。
- 剩余：输入托盘原生图标、继续(Xdr)、深层设置页保留 `#94`；旧完整托盘回归 `FLASH_FINAL_SUMMARY taskbar_btn_click_ok=False` / `restart_order=False` 属既有项。

### 5.24 WinShell Island 顶部灵动岛与安装包交付（#177，2026-12-23）

- **来源与独立实现**：参考微信文章及 PixelPerch 的开源思路（不复制其源码/资源），基于现有 `gpui-kit`、`win-sysinfo` 和纯 Rust 逻辑模块新增独立 crate `apps/win-island`（`win-island.exe`）。毛玻璃 Dock 能力复用 WinShell 任务栏既有实现，未再引入第二套接管式 Dock。
- **窗口与交互**：顶部居中无边框胶囊时钟（`326×51` 外框），悬停展开为 `766×563` 八标签卡片，离开 3 个轮询周期自动收起，支持“已固定/收起”；探测发现 GPUI Windows 后端不派发 `MouseExited`，改为 500ms 轮询真实光标位置，并用 `WIN_SHELL_ISLAND_CURSOR_FILE` seam 做隐藏桌面确定性测试。`--tab music|search|calendar|notes|shelf|controls|tasks|tools` 可直接打开对应页。
- **八项面板**：音乐（SMTC 当前曲目/播放状态/上下一曲/播放暂停/刷新）；搜索（开始菜单快捷方式+内置入口、最近打开与剪贴板历史、关键词评分）；日历（本地月历、中文/英文自然提醒解析如“明天 9:30 开会”“in 15 min 喝水”“6pm 打电话”）；便签（编辑即时写盘、清空按钮同步输入框）；暂存架（多选文件 `GetOpenFileNameW`、`CF_HDROP` 拖入、导出复制/移动）；快速控制（主音量/静音/亮度/Wi‑Fi/蓝牙真实状态与按钮）；任务（CPU/内存排序截断 8 行、每 1s 刷新）；工具（截屏、快捷键说明、全屏自动隐藏开关）。
- **系统能力**：后台线程注册全局快捷键 `Alt+Space` 打开搜索（系统占用时回退 `Ctrl+Alt+Space`）和 `Ctrl+PrintScreen` 截图，截图 GDI BitBlt 保存为 `<data_dir>\screenshots\shot-<ms>.png`；全屏前台窗口检测到后 `SW_HIDE` 隐藏灵动岛，退出全屏以 `show_own_window_no_activate_topmost` 无焦点恢复；数据落盘 `data.json`（默认 `%LOCALAPPDATA%\WinShell-RS\island`，支持 `WIN_SHELL_ISLAND_DIR`），坏文件改名 `data.json.bad` 并回退默认值。
- **验证中修复**：① 主题仅改 `tokens` 导致便签文字不可见，改为使用 `Theme::global_mut` 同时设置 `background`/`foreground`/`muted_foreground`；② 任务管理器 8 行排版避免底部裁切；③ 远端多显示器隐藏桌面与主机偶发短暂出现 GPUI 默认大窗（`1440×765`/`1920×1023`）后恢复，`apply_geometry` 改为带 `GEOMETRY_GEN` 代次取消的 800ms 重断言线程，探针 `Wait-IslandOpened` 仅接受稳定 `700–800×≤600` 窗口并同步防超大断言；④ 安装器 `build.rs` 的 `PAYLOAD_FILES` 同步加入 `win-island.exe`，`--list` 由 12/12 修正为 **13/13**。
- **本机/全量门禁**：`cargo test --workspace --no-fail-fast` **320 passed + 1 ignored / 0 failed**（`target\test-island-final-workspace.log`）；`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-island-final-workspace.log`）。`verification\probe-win-island.ps1` 主机隐藏桌面全部通过：`COLLAPSED 326×51`、`HOVER_EXPAND 766×563 opened=True`、`HOVER_COLLAPSE 326×51 collapsed=True`、8 个 TAB 均 `766×563 opened=True boot_log=True`、`NOTES_SEEDED opened=True data_kept=True`、`FULLSCREEN hidden=True hidden_log=True restored=True restored_log=True`。
- **安装包与远端验证**：重建 `dist\WinShell-Installer.exe` **123,017,286 字节** / SHA-256 `6DCDA618EC9856EE053C545E68B0B46D88EC8B841E292328BC6002A8E6FECAD2`（`<已移除的下载链接>`）。远端 TEST-PC（Build 26300，双屏 1920×1080 + 3840×1080 虚拟桌面）下载哈希一致，静默安装 `<test-root>\test-island-final\app` EXIT=0，安装日志 13/13 且含 `win-island.exe`；远端隐藏桌面探针同样全绿（8 个 TAB 均 `766×563`，`FULLSCREEN hidden=True hidden_log=True restored=True restored_log=True`，`LOG_LINES=38`），日志位于 `<test-root>\test-island-final\island-probe.log`。
- **范围说明**：PixelPerch 的同步歌词（仅持久化 `lyrics_enabled` 字段，无歌词 UI）、本地格式转换、逐应用音量、NPU 加速等高级项未实现；截图按钮点击路径已在隐藏桌面验证会进入 `take_screenshot` 并记录尝试，但隐藏桌面 `BitBlt` 被系统返回 `0x80070005`，真实桌面截图产物待人工在活动桌面复核；远端快速控制“屏幕亮度”显示“不可用”属显示器/DDC 能力回退，不是伪造值；按 #117 约定未创建快捷方式或自动启动，需从安装目录运行 `win-island.exe`。

### 5.25 托盘 GUID/v4 兼容、桌面右键完整菜单与悬停预览实时同步（#178–#180，2026-12-23）

- **#178 托盘左键/右键无响应**：根因是 Tauri/Electron/WinUI 等程序注册 GUID 托盘图标后，`NIM_SETVERSION` 常携带 `guidItem` 但 `uFlags=0`；旧 `same_icon` 仅在 `NIF_GUID` 位置位时按 GUID 匹配，导致版本未升级、后续仍按 v0 协议发送 `wParam=id,lParam=message` 被 v4 程序忽略。`win-sysinfo/src/tray_icons.rs` 改为任意非零 `guidItem` 优先按 GUID 匹配，`NIM_ADD` 保留 GUID，`NIM_SETVERSION` 支持空 GUID + 单图标 owner 回退升级，并新增 `guid_icon_setversion_without_nif_guid_flag_upgrades_callback_to_v4` 单测。新增 `verification/guid-tray-fixture.cs/.exe` 与 `hidden-guid-tray-test.ps1`：GUID 注册、`NIM_SETVERSION` 不带 `NIF_GUID`，隐藏桌面实测左键 `OPEN mainForm visible=True`、右键 `CONTEXT_MENU_SHOWN visible=True` 且回调为 v4 坐标（`CONTEXT_V4=True`）；主机与远端 TEST-PC 均通过。
- **#179 桌面/应用右键多选与 Win10 风格完整菜单**：`desktop_menu.rs` 新增 `DesktopMenuTarget::Multi` 与批量打开/删除/属性/显示更多选项动作；桌面 Ctrl 多选后右键按多选集构造目标，批量删除走确认弹窗与回收站。`win-fs` 为 `IContextMenu2/3` 增加消息转发宿主并新增 `show_shell_background_context_menu`、`show_multi_properties`；“显示更多选项”在 Win11 调用真实 Shell 菜单，Win10（build<22000，`uses_classic_desktop_context_menu`）直接显示完整 Shell 菜单并在失败时回退静态经典菜单；`win-files` 多选“打开”批量打开、空白右键支持“显示更多选项”。`verification/hidden-desktop-menu-test.ps1` 隐藏桌面实测：空白右键先弹 Win11 精简菜单（9 项），末项“显示更多选项”打开真实 Shell 菜单并包含第三方注册项（主机 `Open Git &GUI here`/`Open Git Ba&sh here`/`NVIDIA App`/`在 WinShell 中打开`；远端 `通过 G&rok Build 打开`/`通过 TRAE 打开`），`show-shell menu paths=0 ok=true`、`RESULT_DESKTOP_SHELL_MENU=True`；多选菜单标签由 `desktop_menu` 单测覆盖（隐藏桌面无法注入真实 Ctrl 键态，探针仅记录 `MULTI_MENU_DETECTED`）。
- **#180 悬停预览完整缩略图与实时同步**：`window_thumb.rs` 对最小化窗口使用 `GetWindowPlacement().rcNormalPosition` 抓取完整窗口而非小条；`shell_windows::live_window_title` 提供实时标题；`win-shell-host` 预览轮询改为 16ms，每 180ms 重抓缩略图（PNG 变化才刷新）、每 220ms 同步目标与最多 4 个同组窗口标题；新增 `PreviewRectAnim` ease-out 打开/移动动画（150ms/130ms），窗口随目标矩形平滑移动；`hidden-preview-test.ps1` 调整动画稳定等待后主机与远端 TEST-PC 均通过：`hover hwnd=...`、`capture ... ok=true w=280 h=133`、`shown target=...`、`move target=...`、`action=close`/`action=end_task`、`RESULT_PREVIEW_HOVER_CLOSE_END=True`。
- **门禁与发布**：全工作区 `cargo test --workspace --no-fail-fast` **322 passed + 1 ignored / 0 failed**（`target/test-batch178.log`），`cargo clippy --workspace --all-targets` 无源码警告（`target/clippy-batch178.log`）；重建 `dist/WinShell-Installer.exe` **123,056,663 字节** / SHA-256 `3E2A3BE529273026CDDAAC42CDB8B6E7AA76E4EF41928CEB2B50967CB84D553F`（`<已移除的下载链接>`，`--list` 13/13）。远端 TEST-PC 下载哈希一致，静默安装 `<test-root>\test-align178\app` EXIT=0（13/13），实机运行 GUID 托盘探针与桌面 Shell 菜单探针均通过。远端注册表 `ProductName=Windows 10 Pro` 但 `CurrentBuildNumber=26300`（26H2），本轮未在真实 build<22000 系统上复测 Win10 直显分支；`#94` 环境受限项继续保留。

### 5.26 登录启动项执行、任务管理器进程合并与启动页右键（#181–#184，2026-12-24）

- **#183 重启后托盘后台程序大量缺失**：根因是 WinShell 接管 Shell 后替代了原生 Explorer，而登录时执行 `HKCU/HKLM Run`、`RunOnce`、启动文件夹与打包启动任务原本由 Explorer 负责，WinShell 宿主没有执行。`win-sysinfo::startup` 新增 `launch_startup_command`（`CreateProcessW` + `ShellExecuteExW` 回退）、`launch_startup_app`（注册表命令、启动文件夹 `open_shell_target`、打包任务 `IApplicationActivationManager::ActivateApplication(AUMID)` 失败回退）与 `launch_login_startup_apps(filter)`（按 `StartupApproved` 跳过禁用项；另收集并执行 HKCU/HKLM/WOW6432Node `RunOnce`，成功后 `RegDeleteValueW` 删除）；`StartupSource::Folder` 记录路径、`Packaged` 记录 AUMID、manifest 解析 `Application Id`。宿主新增登录启动判定与后台执行器：延迟 1200ms 待 `Shell_TrayWnd`/托盘 store 就绪；`WIN_SHELL_NO_STARTUP_APPS=1` 关闭、`WIN_SHELL_FORCE_STARTUP_APPS=1` 强制、`WIN_SHELL_STARTUP_ONLY` 仅测试过滤；仅在父进程为 `userinit.exe` 或父进程已退出时执行，避免看门狗重启/安装器接管/隐藏探针重复启动。日志写 `%LOCALAPPDATA%\win-shell-rs\startup.log`（可由 `WIN_SHELL_STARTUP_LOG` 覆盖）。
- **#183 验证**：新增 `verification\hidden-startup-launch-test.ps1`，在隐藏桌面临时写启用/禁用两项 Run 值并以 GUID 托盘夹具为命令，debug 与 release 宿主均通过：`ENABLED_LAUNCHED=True`、`DISABLED_SKIPPED=True`、`FIXTURE_STARTED=True`、`FIXTURE_TRAY_REGISTERED=True`（夹具 `NIM_ADD=True`）、`DISABLED_FIXTURE_NOT_LAUNCHED=True`、`RESULT_STARTUP_LOGIN_LAUNCH=True`；测试后清理临时注册表值。`startup::tests` 11 passed。真实重启登录路径（`userinit.exe`）以及 RunOnce 删除/打包应用激活尚无端到端夹具，需重启或后续实机复核。
- **#181 任务管理器默认合并**：现有按窗口应用 exe 聚合的多进程分组改为默认折叠——`ProcessTable::rebuild` 用 `known_groups` 记录当前多成员组，新组首次出现即加入 `collapsed`；用户通过行尾 chevron/右键展开后状态跨 1.2s 刷新保持，应用全部退出后 `known_groups.retain` 清理，重新打开恢复默认折叠；搜索筛选时保持展开且不扰动记忆。更新单测 `groups_windowed_apps_with_children_and_toggles_collapse`（11 passed）。
- **#184 启动应用页右键菜单**：每行 `.context_menu` 首项按当前状态显示“禁用/启用”（写 `StartupApproved\Run` 真实状态），随后为“打开文件所在位置”“属性”（有 `icon_path` 时）；右键按下即高亮所在行；摘要改为“共 N 项 · 已启用 M 项 · 右键可快速启用/禁用”；新增 `startup_toggle_label` 单测。
- **#182 附加审计与门禁**：启动应用页四个列头补齐点击排序（名称/发布者/状态/启动影响，带 ▲/▼/⇅，默认名称 A→Z），与列表排序一致；右键预选与排序无回归。全工作区 `cargo test --workspace --no-fail-fast` **326 passed + 1 ignored / 0 failed**（`target\test-batch181.log`），`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-batch181.log`，并清理新增 `let_unit_value` 告警）。隐藏桌面任务管理器探针 `verification\hidden-taskmgr-ui-test.ps1` 在 debug 与 release 均通过：进程页“应用 (2)”下 `multi-window-fixture (2)` 单行折叠、点击 chevron 展开 2 个缩进子进程；启动页 `AAA WinShell Startup UI Probe` 右键菜单禁用/启用往返写注册表成功，`RESULT_TASKMGR_CONTEXT_MENU=True`（`target\taskmgr-ui-batch181`、`target\taskmgr-ui-batch181-release`）。
- **发布与边界**：重建 `dist\WinShell-Installer.exe` **123,123,735 字节** / SHA-256 `D446FEB68B706FEAC1F2FCA31FA284039E88976391935FA2C618EA987C90F229`（`<已移除的下载链接>`，`--list` 13/13）。本轮远端 TEST-PC 离线（环境列表仅 LOCAL-PC 与云主机），未做远端安装复测；本地用 release 宿主/任务管理器二进制直跑两项隐藏探针通过。启动影响列仍为“未测量/无”占位，`#94` 环境受限项保留。

### 5.27 旧版本覆盖升级与旧安装清单兼容（#185，2026-12-24）

- **问题现象**：在已安装旧版本的目录上运行新安装包，报“安装清单 `.winshell-install-manifest.tsv` 损坏或无法识别：缺少组件文件记录：win-island.exe”。旧版安装于灵动岛功能引入之前，真实清单 17 行、组件 `files/taskmgr/start/host/tools`、12 个文件记录均存在且哈希有效，仅缺后加的 `win-island.exe`；旧版卸载入口同样被严格完整性校验阻断。另有两处升级阻断：清单存在已激活接管时 `preflight_install` 直接拒绝重装；运行中进程检查按 exe 名称全局匹配，会把其他目录的同名进程也当成冲突。
- **清单向后兼容**：`manifest.rs::parse_manifest` 不再要求 `needed_files` 必须以记录形式全部出现——缺少的新增组件文件视为“未登记的旧版文件”；所有已记录行的文件名、组件归属、哈希格式、接管项/服务/快捷方式仍严格校验，未知或非法记录继续拒绝。`plan_uninstall` 重写剩余清单时跳过缺失记录；`build_after_install` 对待补记录的文件：若磁盘已存在则立即 `sha256_file` 收编登记，若不存在（旧版组件未选中且文件本就不存在）则保持未登记/缺失，不再中止升级；完整升级写入 `win-island.exe` 后新清单自动补全哈希。
- **已接管状态在线升级**：`preflight_install` 允许现有清单带非空 `takeover`（不再提示“请先卸载再重新安装”）；对已有激活项跳过对应备份残留冲突检查，并在升级时跳过运行中守卫（由提权恢复器负责停止旧进程）。`TakeoverRecord::restore_actions` 汇总恢复动作；`install_with_restore_point` 在系统还原点之后先调用 `restore_takeover` 恢复旧版 Shell/文件管理器/任务管理器接管与服务，消费旧备份并强制停止安装目录内全部 WinShell 进程，写入 `takeover=空` 的中间清单、启动原生 Explorer，再安装新文件并用所选接管项走常规 `apply_takeover` 重新接管；恢复失败/中断与中间清单写入失败均按卸载器同款标记机制可重入恢复。恢复器 `STOP_NAMES` 增补 `win-island.exe`，避免灵动岛运行中锁住文件。
- **运行中检查按目录隔离**：`install::find_running_processes(install_dir, file_names)` 通过 `QueryFullProcessImageNameW` 查询映像路径并与规范化安装目录比较，忽略其他目录同名进程；路径查询失败时保守视为运行中（fail closed）。安装、预检、卸载三处统一使用该函数。
- **验证**：`cargo test -p win-installer` 51 passed（新增旧清单加载/部分卸载/部分收编/完整升级、已接管预检、恢复动作覆盖、目录隔离运行守卫单测）；全工作区 **330 passed + 1 ignored / 0 failed**，Clippy 0 源码警告。复制本机真实旧安装目录（保留原文件与原清单，仅去掉 `takeover/service` 行避免触发真实接管）验证 release 安装包：`--uninstall` 退出码 0，正确移除 12 个旧文件并删除清单与空目录；`--silent --components all --takeover none` 覆盖升级退出码 0，安装 `win-island.exe`（73,454,669 字节），升级后清单 19 行且包含 `file=win-island.exe <sha256>`。真实已接管在线升级路径需 UAC 恢复/重接管，未在本机正在运行的旧桌面环境上强制执行，留待首次实际更新或远端回归确认。
- **产物**：最终安装包 `dist\WinShell-Installer.exe` **123,136,620 字节**，SHA-256 `747FDE48B60AB35EE68F33C9E19603FDC11B985538912B2F2A053783081B3F74`，`--list` 13/13。

### 5.28 桌面与文件管理器默认原生完整 Shell 右键菜单（#186，2026-12-24）

- **需求与调整**：桌面与 WinShell 文件管理器右键默认直接弹出 Windows 原生完整 Shell 菜单（含“打开方式/更多应用”、发送到、压缩/杀毒等第三方扩展），不再以自绘紧凑菜单作为第一层；原自绘菜单仅作为原生失败回退及特殊页/列头保留。
- **win-fs 原生菜单统一链路**：新增 `build_shell_items_context_menu`，`SHParseDisplayName` → `SHCreateShellItemArrayFromIDLists` → `BindToHandler(BHID_SFUIObject)` 生成支持多选/混合父目录/命名空间项的 `IContextMenu`；所有 Shell/COM 调用必须在 `run_shell_context_menu` 的 STA 初始化之后执行（修复此前在 `CoInitializeEx` 前解析 PIDL 导致桌面文件右键 `RPC_E_WRONG_THREAD 0x8001010E`）。新增 `invoke_shell_context_command` 以 `CMINVOKECOMMANDINFOEX` + `CMIC_MASK_UNICODE` 同时传命令偏移与 `lpDirectoryW` 工作目录；实测命令调用必须传合法隐藏 owner HWND（传空 HWND 时“复制文件地址”等 Shell 处理器返回 `E_FAIL 0x80004005`）。新增 `show_folder_background_context_menu`（`SHParseDisplayName`→`SHBindToParent`→`BindToObject`→`CreateViewObject(hwnd)` + 目录工作路径），`show_shell_background_context_menu` 复用同一助手。
- **桌面宿主**：`win-shell-host::show_native_desktop_menu` 改为所有目标默认原生优先：`Background` 走文件夹背景 Shell 菜单；`Entry`/`RecycleBin`/`ThisPc`/`Other` 走 `show_shell_context_menu([path])`；`Multi` 传全部选中路径；原生失败时记录桌面日志 `native desktop menu failed err=..., using custom fallback` 并回退旧 `desktop_menu`，原生关闭后调用 `refresh_desktop()`。
- **文件管理器**：`win-files` 新增 `NativeContextMenuRequest` 与 `native_context_menu_request_for`：`Header` 保持列头菜单；`Item` 在非回收站且选中非空时走 `Items(selected)`；`Empty` 仅在普通文件夹（`special.is_none()`）走 `FolderBackground(folder)`；回收站/此电脑等特殊页暂保留原自绘菜单。`open_context_menu` 改为原生优先，失败显示“无法打开系统右键菜单，已回退内置菜单：...”并回退；`MenuAction::ShellMore` 修正为普通目录调用 `show_folder_background_context_menu`；新增单测 `default_right_click_routes_to_real_shell_menus`。
- **验证**：全工作区 `cargo test --workspace --no-fail-fast` **332 passed + 1 ignored / 0 failed**（`target\test-shell-menu-workspace.log`），`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-shell-menu-workspace.log`）。`verification\hidden-native-context-menu-test.ps1` debug 隐藏桌面实测：桌面背景 10–11 项（含 Git GUI/Git Bash/在 WinShell 中打开/NVIDIA App/新建/显示设置/显示管理/个性化），桌面文件 30 项（打开方式/发送到/压缩/火绒等），win-files 文件行 31 项、文件夹空白 9 项；`RESULT_NATIVE_CONTEXT_MENU=True`。新增单测 `multi_item_shell_menu_builds_and_invokes_copy_path` 以两个文件构造多选 `IShellItemArray` 菜单，调用隐藏 owner 的 `CMINVOKECOMMANDINFOEX` “复制文件地址”，确认剪贴板同时写入两个路径（覆盖多选与真实命令触发）。旧 `verification\hidden-desktop-menu-test.ps1` 更新为默认即完整 Shell 菜单断言并通过（`RESULT_DESKTOP_SHELL_MENU=True`）。
- **产物与边界**：`dist\WinShell-Installer.exe` 被正在运行的安装器进程（PID 11560）占用无法覆盖，本次 release 安装包另存为 `dist\WinShell-Installer-186.exe` **123,145,836 字节**，SHA-256 `6BAE540A0565D28B91531FE2EF7C7529B2D0423B4B82528D5A2371EC13381D20`（`<已移除的下载链接>`，`--list` 13/13）。隐藏桌面合成 Ctrl 点击未能真正选中两个桌面图标，多选桌面菜单标签仅作参考；多选菜单构建/命令调用由单测覆盖。回收站/此电脑等特殊页与文件列表列头仍走自绘菜单；`#94` 保留。

### 5.29 安装器系统还原点原生创建与误判修复（#187，2026-12-24）

- **问题现象**：旧版卸载成功后安装新版本，安装器在“正在创建 Windows 系统还原点”阶段报错：`创建系统还原点失败：系统未在还原点列表中返回本次创建的记录（描述：WinShell-RS 安装前自动还原点 ...）；HRESULT=0x80131501`，导致安装中止。原实现由提权辅助进程运行 PowerShell/WMI `SystemRestore.CreateRestorePoint`，返回 0 后再轮询 `Get-ComputerRestorePoint` 15 秒精确匹配描述；在部分系统上 WMI 返回成功后列表不暴露新记录（或系统还原未产生可枚举条目），轮询超时即误判失败。
- **原生创建**：`apps\win-installer\src\restore_point.rs` 重写为直接调用 `srclient.dll!SRSetRestorePointW`（运行时 `LoadLibraryW` + `GetProcAddress`，不依赖 PowerShell/WMI）。提权辅助进程先 `CoInitializeEx(COINIT_MULTITHREADED)` + `CoInitializeSecurity(RPC_C_AUTHN_LEVEL_PKT_PRIVACY / RPC_C_IMP_LEVEL_IDENTIFY / EOAC_DISABLE_AAA|EOAC_NO_CUSTOM_MARSHAL)`，再以 `RESTOREPOINTINFOW { BEGIN_SYSTEM_CHANGE(100), APPLICATION_INSTALL(0), seq=0, 描述截断 255 UTF-16 单元 }` 调用；成功后按 API 示例以 `END_SYSTEM_CHANGE(101)` + 同一序列号结束事务（结束失败仅记 warning，不中止安装）。按 `BOOL != 0 && nStatus == 0 && llSequenceNumber > 0` 判定成功，直接返回序列号，移除列表轮询。`SystemRestorePointCreationFrequency=0` 临时写入与原值恢复逻辑保留；`STATEMGRSTATUS` 保持 `packed(1)`，`RESTOREPOINTINFOW` 用自然对齐 `repr(C)`（布局与 Win32 ABI 字节一致，单测断言尺寸/偏移 528/12 与字段偏移）。
- **验证**：`cargo test -p win-installer` 53 passed；全工作区 **334 passed + 1 ignored / 0 failed**（`target\test-restore-point-workspace.log`）；`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-restore-point-workspace.log`）。提权直测新 helper 返回 `OK|44|WinShell-RS 安装前自动还原点 2026-12-24 10:36:57`，测试后 `SystemRestorePointCreationFrequency` 已删除；release 包真实静默流程 `--silent --components files --dir target\installer-restorepoint-test` 退出码 0：输出“已创建系统还原点 #44…”，随后安装到 `[100/100] 安装完成`。本机原系统没有可枚举的 System Restore 历史记录（管理员 `Get-ComputerRestorePoint` Count=0、`vssadmin list shadows` 无项目），安装器现按 API 返回值继续，不再被列表反查阻断；如需可回滚快照，仍需在“系统属性 → 系统保护”为 C: 启用保护。
- **产物**：重建 `dist\WinShell-Installer.exe`（旧安装器窗口已关闭）**123,144,721 字节**，SHA-256 `4D609648CC96780822617081ADC0B50552A82D02F03B31DC5243858CCAF0DA36`，`--list` 13/13；另存版本包 `dist\WinShell-Installer-187.exe`（`<已移除的下载链接>`）。

### 5.30 桌面与文件管理器背景原生完整右键菜单（#188，2026-12-24）

- **问题现象**：`#186` 已让桌面/文件项菜单走原生 `IContextMenu`，但空白背景仍调用 `CreateViewObject::<IContextMenu>`，只返回 10–11 项（新建/终端/Git/属性等），缺少桌面与资源管理器同源的“查看（超大/大/中/小图标、列表/详细信息/平铺）”“排序方式（名称/大小/类型/修改日期、递增/递减）”“刷新”“粘贴”以及分组依据裁剪后的完整动作。
- **同源完整菜单**：`win-fs::build_view_background_context_menu` 改为 `IShellFolder::CreateViewObject::<IShellView>(hwnd)` → `IShellView::GetItemObject::<IContextMenu>(SVGIO_BACKGROUND)`，与 Explorer 文件夹视图同一来源；临时 `IShellView` 生命周期由 `ShellContextMenuBuild.keepalive` 保持。`QueryContextMenu` 对视图菜单可能返回非零错误码（`0x8000006C`/`0x7A` 等）但菜单已填充，改为仅以菜单项数为空判失败。
- **背景菜单重建**：探针发现临时视图让“查看/排序方式”子项全部灰置/错勾，且原生命令 ID 在桌面（31..25/21..18/16/15/3/2）、文件夹（32..26/22..19/17/16/4/2）与回收站（35..29 等）各不相同。`prepare_background_menu` 改为重建“查看/排序方式”子菜单（Windows 10 桌面无“超大图标”时按 raw 菜单标签自适应隐藏），删除“分组依据”，用高位宿主命令 ID（`0x7D01..0x7D32`）替换“刷新/粘贴”，避免与文件夹“自定义文件夹”原始 ID 3 或第三方扩展 ID 冲突；按桌面/文件夹不同的排序字段顺序生成“名称/大小/项目类型/修改日期”或“名称/修改日期/类型/大小”，按 `ShellBackgroundMenuState{view,sort_key,sort_ascending}` 同步勾选；空剪贴板时“粘贴”灰置不可点。`present_shell_context_menu` 命中宿主 ID 直接返回 `ShellBackgroundAction`，其余命令继续走 `IContextMenu::InvokeCommand`。
- **宿主与文件管理器动作**：`win-shell-host` 新增桌面图标四档尺寸及布局度量、排序递增/递减、`apply_shell_background_action`（刷新/查看/自动排列/对齐网格/排序/粘贴）与 `paste_into_desktop`（`CF_HDROP` 复制/剪切到用户桌面，冲突自动“副本”命名）；`win-files` 将当前 ViewMode/SortKey/递增方向传入背景菜单状态，应用 View/Sort/Refresh/Paste 及 AutoArrange/AlignToGrid，列头右键新增名称/修改日期/类型/大小与递增/递减排序项。
- **验证**：`cargo test --workspace --no-fail-fast` **336 passed + 1 ignored / 0 failed**（`target\test-menu-188.log`），`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-menu-188.log`）；新增 `background_menu_action_uses_stable_host_ids` 与 `prepare_background_menu_rebuilds_view_sort_and_keeps_customize` 单测验证桌面/文件夹排序字段映射、自定义文件夹 ID 保留、View/Sort 勾选与启用状态。release 隐藏桌面探针 `verification\hidden-native-context-menu-test.ps1`（输出 `target\native-menu-188\`）实测：桌面背景 16 项（查看/排序方式/刷新/灰置粘贴/Open Git GUI/Open Git Bash/在 WinShell 中打开/NVIDIA App/新建/显示设置/显示管理/个性化），树校验“中等图标”“名称”“递增”勾选、“自动排列/对齐到网格”勾选、粘贴 disabled；文件夹背景 18 项（查看/排序方式/刷新/自定义文件夹/灰置粘贴/在终端中打开/Git/在 WinShell 中打开/授予访问权限/新建/属性），树校验“详细信息”“名称”“递增”勾选；桌面项 32 项、文件项 32 项，`DESKTOP_BACKGROUND_NATIVE=True`、`FILES_BACKGROUND_NATIVE=True`、`DESKTOP_ITEM_NATIVE=True`、`FILES_ITEM_NATIVE=True`；截图 `desktop-background-menu.png`、`files-background-menu.png`。
- **产物与边界**：重建 `dist\WinShell-Installer.exe` **123,177,432 字节** / SHA-256 `268F9F48E744B21F29267850CC92392AC51D294D4578E4F26109C0FCC3FC73EF`（`--list` 13/13），版本副本 `dist\WinShell-Installer-188.exe`（`<已移除的下载链接>`）。回收站/此电脑等特殊页因原生命令 ID 偏移、清空回收站确认与主题弹窗语义仍保留自绘菜单；列头自绘菜单已补排序；隐藏桌面合成点击仍不能驱动原生菜单跟踪循环，命令选中后的动作分派由单测与代码路径覆盖；本轮环境列表无远端 Win10 机器在线，未实机复测；`#94` 保留。


### 5.31 开始菜单登录预热与磁盘缓存，消除首次打开慢和图标重载（#189，2026-12-24）

- **复现与根因**：同一常驻 `win-start` 进程隐藏/显示本身 5–15ms 且图标已缓存；问题集中在**冷进程**：宿主登录/启动时从未预热 `win-start.exe`，`StartMenuApp::new` 同步扫描所有安装应用且 `IconLoader` 仅进程内缓存、单 worker 串行提取 48/32px PNG，导致首次弹出先黑帧，再显示彩色首字母占位块，约 4s 后图标才全部替换。
- **登录隐藏预热**：`win-shell-host` 在窗口初始化末尾新增 `ensure_start_prewarmed(rect, scale)`（`WIN_SHELL_START_PREWARM=0/false/off/no` 可关闭，dry-run 跳过），当不存在 `WinShellRsTrayWindow` 时以 `--tray --no-tray-icon --hidden --monitor l,t,r,b,scale` 启动同级 `win-start.exe` 并常驻复用。`win-start` 隐藏启动时先在离屏坐标 `-32000,-32000` 创建窗口，GPUI 完成首帧后再经 `finish_hidden_start_warmup(monitor,dock)` 恢复到任务栏对齐位置并同步 `SW_HIDE`；`start_shell_host` 的固定 600ms 隐藏竞态改为 2500ms 异常回退（仅当期间无用户切换才隐藏）。新增命名互斥 `Local\WinShellRsStartTray`，宿主回退启动与登录预热冲突时等待已有托盘窗口就绪并转交 toggle/search，不再产生重复进程或丢失登录后立即点击。
- **应用列表与图标磁盘缓存**：新增 `apps/win-start/src/cache.rs`，默认 `%LOCALAPPDATA%\win-shell-rs\start-cache`（`WIN_SHELL_START_CACHE_DIR` 可覆盖，`WIN_SHELL_START_CACHE_DISABLE=1` 关闭，隔离 `WIN_SHELL_START_MENU_DIRS` 未显式配缓存目录时自动禁用）。`apps-v1.tsv` 缓存名称/路径/包 ID，命中时首帧立即使用并在后台重扫更新；图标按 FNV-1a 64 键（路径/尺寸/解析后的快捷方式目标源文件长度与 mtime）存 `icons/<key>-<size>.png`，原子写、校验 PNG 头；UWP、快捷方式与 exe 均读写缓存，账号图片仍直读。`preload_icons` 先批量入队 48px 再 32px，避免列表项被固定项 32px 交错拖慢。
- **实测（Windows PowerShell 5.1 PrintWindow 抓帧）**：① 空缓存隐藏预热 7s 后经其托盘窗口发送 `WM_TOGGLE_START_AT`：15ms 抓帧已全部为真实图标（固定项、分类卡片/列表均无占位）；② 使用已生成 212 个图标的磁盘缓存再隐藏预热 1s/1.5s：15ms 同样完整；精确生产参数 `--tray --no-tray-icon --hidden` 15ms 截图完整；③ 对照未预热直接可见冷启动：约 350ms 已出窗口但列表仍为首字母块，约 1200ms 才全部真实图标，证明登录预热是首开秒开的关键。
- **门禁与产物**：`cargo test --workspace --no-fail-fast` **340 passed + 1 ignored / 0 failed**（`target\test-start-warm.log`，含新增缓存往返/截断与异种文件拒绝/非 PNG 载荷拒绝/缓存键跟踪测试 4 项）；`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-start-warm.log`）。重建 `dist\WinShell-Installer.exe` **123,213,329 字节** / SHA-256 `EFDC898F70BF56411EEB018754B0791CA791BC3B44BB8EAAB8888E035A47B109`（`--list` 13/13），版本副本 `dist\WinShell-Installer-189.exe`。
- **边界**：不经过宿主预热的独立直接启动仍依靠磁盘缓存把首次图标加载从约 4s 缩短到约 1.2s，但首帧仍可能短暂出现占位块；正常登录或安装后由宿主预热的路径 15ms 内完整。当前未覆盖安装包到正在运行的 WinShell 桌面，待用户实际覆盖安装/重新登录后确认登录预热进程存在。

### 5.32 托盘 Shell_NotifyIconGetRect 兼容 Tauri/tray-icon 应用（#190，2026-12-24）

- **现象与根因**：Microsoft Rewards（Tauri 2.12 + tray-icon 0.25.1，legacy v0 注册）在 WinShell 托盘左键打不开、右键无菜单；其 `tray_proc` 收到任何托盘回调先调用 `Shell_NotifyIconGetRect`，返回失败（现有 WinShell 未实现该查询，shell32 返回 `E_FAIL 0x80004005`）就直接 `return 0`，导致左右键事件全部被吞掉。
- **协议与实现**：`crates/win-sysinfo/src/tray_icons.rs` 的 `Shell_TrayWnd` `WM_COPYDATA` 分支实现 `dwData=3`（40 字节 `TRAYNOTIFYDATA` 请求）：校验签名 `0x34753423`、cbSize=32；按查询 GUID 或 hwnd+id 匹配已注册图标；opcode=2 返回 `MAKELONG(width,height)`（24×24），opcode=1 返回 `MAKELONG(left,top)`，以最近点击屏幕锚点为中心的 24×24 矩形，无锚点回退 `GetCursorPos`；未知/格式错误返回 0，使 shell32 正常返回 `E_FAIL`。`post_tray_click` 在发回调消息前记录每图标最后点击坐标（上限 256 条），确保溢出浮层关闭后异步回调的 GetRect 仍有稳定位置。
- **验证**：隐藏桌面 `getrect` 探针由 `hr=0x80004005` 变为 `hr=0x00000000 rect=-12,-12,12,12`；新增 `verification/tauri-tray-fixture.cs/.exe` 复刻 Tauri/tray-icon legacy v0 路径（每次回调先 GetRect，失败即丢弃；左键打开主窗、右键弹出菜单）。release 宿主隐藏桌面实测：左键回调 `0x0201/0x0202` 后 `OPEN visible=True`，右键回调 `0x0204/0x0205` 后 `MENU_SHOWN visible=True`。新增 2 项单测（打包格式、查询匹配与锚点）；全工作区 **342 passed + 1 ignored / 0 failed**（`target\test-190.log`），`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-190.log`）。
- **产物与边界**：重建 `dist\WinShell-Installer.exe` **123,231,249 字节** / SHA-256 `A9F7923F2E5E944E9EEE751675D5F3245F80CD076B7563CBA721495D5D5853BE`（`--list` 13/13），版本副本 `dist\WinShell-Installer-190.exe`。当前未覆盖安装到正在运行的桌面；用户需安装/覆盖后重新登录使新宿主生效。真实 Microsoft Rewards 单实例与运行中桌面冲突，本轮用等价 tray-icon fixture 完成端到端验证。

### 5.33 安装器原生开始菜单布局捕获不再弹出开始菜单（#191，2026-12-24）

- **现象与根因**：安装到“正在记录原版开始菜单固定布局...”阶段时，原生 Windows 11 开始菜单会自动弹出。根因是内嵌脚本 `assets/capture-native-start-layout.ps1` 在原生开始菜单未打开时调用 `keybd_event` 合成 Win 键（`0x5B`）强行打开原生开始菜单供 UIA 抓取，结束后再发 Esc 关闭；若期间焦点变化还可能误关用户窗口或遗留开始菜单。
- **非侵入式采集**：脚本删除全部 `keybd_event`/`SendKey` 合成按键；仅在用户原本已经打开原生开始菜单（存在可见 `StartMenuExperienceHost` 窗口）时读取固定磁贴并写入原快照，否则立即输出 `SKIP=start_not_open` 退出，由 `win-start` 继续使用原生默认/既有布局。跳过或失败只把原因输出到 stdout，不再覆盖已有有效 `start-native-layout.txt`；成功写临时文件后原子替换。`operations.rs` 为 PowerShell 子进程增加 6 秒超时、独立 stdout/stderr 与超时/轮询失败终止并继续安装，异常只记录日志不阻塞安装。界面文案改为“正在检查原版开始菜单固定布局...”。
- **验证**：Windows PowerShell 5.1 实测脚本 562ms 返回 `SKIP=shell_tray_owner_is_win-shell-host`（未发送任何按键），预置 Sentinel 快照内容保持不变；新增回归单测 `native_start_capture_never_injects_keyboard_or_opens_start` 断言脚本不含 `keybd_event`/`SendKey`/`SendInput`/`SendKeys` 且含 `SKIP=start_not_open`。win-installer **54 passed**；全工作区 **343 passed + 1 ignored / 0 failed**（`target\test-191.log`），Clippy 0 源码警告（`target\clippy-191.log`）；安装包隔离目录 `--silent --components tools` 安装与 `--uninstall --silent` 均退出码 0（`target\installer-191-smoke-install.log` / `-uninstall.log`）。
- **产物与边界**：重建 `dist\WinShell-Installer.exe` **123,231,995 字节** / SHA-256 `59DE9A0DF9B29BFDCE0059235FCC06FCF924562463AD4F7C634C908984B9F61F`（`--list` 13/13），版本副本 `dist\WinShell-Installer-191.exe`。若用户安装前未打开原生开始菜单，本次不读取原版固定顺序，而是沿用 win-start 原生默认或已有固定列表；本机已由 WinShell 接管，无法在本机原生 Explorer 下实拍“已打开原生开始菜单”分支，由脚本静态约束与逻辑路径覆盖。

### 5.34 开始菜单“全部”区中文拼音分组与固定排序（#192，2026-12-24）

- **现象与根因**：打开开始菜单首页，已固定区下方的“全部”区把绝大多数中文应用全部堆在最前面的 `#` 组里（如“本地安全策略/便笺/事件查看器…”连续多行同组），与原生 Windows 11 26H2 按拼音首字母 `A–Z` 分栏、每组独占一行向下排列不一致。根因是 `apps/win-start/src/library.rs` 的 `app_group_key` 对所有非 ASCII 首字符统一返回 `#`，且 `group_apps_by_initial` 只把 `all_apps` 的旧缓存顺序直接入组，没有应用组内原生固定排序。
- **实现**：新增 GB2312 一级汉字拼音边界表（23 个首字母边界，`WideCharToMultiByte(936)` 取 GBK 码，无 I/U/V 首字母），`app_group_key` 对汉字返回拼音首字母（`便笺→B`、`豆包→D`、`计算器→J`、`微信→W`、`火绒→H`），ASCII 字母仍大写，数字/符号/未映射字符进 `#`。`group_apps_by_initial` 改为 BTreeMap 按 `#`→`A–Z` 分组并在组内排序：拉丁/ASCII 开头应用按不区分大小写字母序在前，中文应用用 `CompareStringEx("zh-CN", NORM_IGNORECASE)` 按 Windows 原生中文排序（实测与原生截图中 `J` 组“计算器、记事本、嘉立创下单助手、截图工具”以及 `H` 组“HUAWEI、画图、火绒”一致）。网格、列表与分类视图共享同一分组结果，首页仍为“搜索框 → 已固定 → 全部”吸顶结构，组间/组内按 8 列网格或单列向下流式排布，旧 `start-view.txt`、缓存文件和固定项存储无需迁移。
- **验证**：新增/更新 `group_apps_by_initial_uses_pinyin_and_native_order` 单测（乱序输入覆盖 `#/A/B/D/H/J/W` 与组内精确顺序）；`win-start` **25 passed**。隐藏桌面 `verification/hidden-start-26h2-audit.ps1` debug 与 release 均重新截图：`target/start-26h2/home.png`/`home-release.png` 显示 `#: 360 Zip`、`A: Administrative Tools, AMD Bug Report Tool, AMD Install Manager, ATK HUB`、`B: 本地安全策略, 便笺`、`C` 向下续排，不再把所有中文应用堆在 `#`；`view-list.png` 同顺序单列显示。全工作区 **346 passed + 1 ignored / 0 failed**（`target/test-192.log`），Clippy 0 源码警告（`target/clippy-192.log`）。
- **边界**：拼音首字母采用 GB2312 一级字表覆盖常用简体应用名；极少数二级字/多音字首字（如“重庆”重读）可能仍归 `#` 或采用字表读音，不影响常见应用；分类视图仍沿用原启发式分类，本项不改变其分类规则。

### 5.35 资源管理器左侧导航按环境显示可选项目（#193，2026-12-24）

- **现象与根因**：资源管理器/此电脑左侧导航固定显示 `Linux`（WSL）行，即使当前用户未注册任何 WSL 发行版也显示；没有 WSL 的机器上该 shell 命名空间无有效图标/目标，表现为白色/空白入口。继续审计发现 `主文件夹`、`图库` 也未按系统版本判断：Windows 10 / Server（build < 22000）原生没有 Home，build < 22621 没有 Gallery，旧系统同样可能显示空白项。
- **WSL 检测**：新增 `crates/win-sysinfo/src/wsl.rs`，读取 `HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss` 下每个已注册发行版子键的 `DistributionName`（仅 `wsl.exe` 存在但无发行版时为 false），`WIN_SHELL_WSL_DISTROS` 仅作验证夹具覆盖；导出 `wsl_registered_distributions()`/`wsl_available()`。`win-files` 仅在列表非空时渲染 `Linux` 节点，展开后列出各发行版并导航到 `\\wsl.localhost\<distro>`（build ≥ 22000）或 `\\wsl$\<distro>`；修复 UNC 根路径 `file_name()` 为空导致子项标签显示整条 `\\wsl.localhost...` 的问题，新增 `nav_path_label` 提取末尾发行版名。
- **其他可选导航项**：新增 `optional_nav_visibility(build, distros)`：`主文件夹` 仅 build ≥ 22000、`图库` 仅 build ≥ 22621、`Linux` 仅存在已注册发行版；隐藏 Home/Gallery 时其上/下分隔线一并省略，Windows 10 显示为快速访问目录、分隔线、此电脑、网络的原生精简布局。`WIN_SHELL_FILES_NAV_BUILD` 仅作验证环境变量模拟旧 build。继续核对：快速访问 6 个目录与自定义固定项本来就只保留 `is_dir()` 存在路径，不存在项已隐藏；OneDrive/库/回收站按既有原生基准不常驻导航栏；此电脑与网络为系统必备项。
- **验证**：新增 `override_parsing_trims_sorts_and_deduplicates`、`optional_nav_items_follow_os_build_and_registered_wsl`、`nav_path_label_names_wsl_unc_share` 单测；`win-sysinfo` **108 passed**、`win-files` **6 passed**。隐藏桌面实测：`target/nav-193/release-no-wsl.png`（本机真实无 Lxss 注册）左栏只有主文件夹/图库/快速访问/此电脑/网络，`Linux` 行完全消失；`target/nav-193/with-wsl.png` 设置 `WIN_SHELL_WSL_DISTROS=Ubuntu-24.04` 时出现企鹅图标 Linux 行，`with-wsl-expanded.png` 展开显示 `Ubuntu-24.04` 子项；`target/nav-193/win10-no-wsl.png`（`WIN_SHELL_FILES_NAV_BUILD=19045`）隐藏主文件夹/图库/Linux，只保留快速访问、此电脑、网络。全工作区 **346 passed + 1 ignored / 0 failed**（`target/test-192.log`），Clippy 0 源码警告（`target/clippy-192.log`）。
- **边界**：当前环境列表无在线远端 Win10 实机，Win10 布局由 build 逻辑单测与 `WIN_SHELL_FILES_NAV_BUILD=19045` 隐藏桌面截图验证；WSL 子项在真实发行版上的点击打开未在本机验证（本机无发行版），但按注册表名称生成 UNC 根路径并按 `nav_path_label` 显示。本批安装包在 #194 统一重建：`dist/WinShell-Installer-192.exe` **123,200,365 字节** / SHA-256 `5C66B2D2406B7CA9B35AFC0CDEAC740A3579B0E82FBCEDAF80DDBD3DF61249AA`（`--list` 13/13，`<已移除的下载链接>`）；隔离目录 `--silent --components tools` 安装/卸载退出码均为 0（`target/installer-192-smoke-install.log` / `-uninstall.log`）。

### 5.36 远端 Win10 实测与 WSL 企鹅图标修复（#195，2026-12-24）

- **远端实测（#192/#193）**：在在线远端 `TEST-VM`（Windows Server 2022 Standard，build 20348.5761，Win10 时代 Shell API）下载并校验 #192/#195 安装包（SHA-256 一致），`--silent --components all --dir <test-root>\test-win10-195 --takeover none` 退出码 0、13/13 文件落地；隐藏桌面实测发现并确认：#192 中文拼音分组在真实 build 20348 生效（夹具中文快捷方式按 `#`(360 Zip)、A(Alpha/Arc)、B(本地安全策略/便笺)、C(此电脑)、D 向下分栏）；#193 在真实 Win10 build 上隐藏 `主文件夹`/`图库`，无 Lxss 注册时隐藏 `Linux`，左栏仅保留快速访问 6 项、此电脑、网络，与 Win10 原生布局一致。
- **发现与根因**：Server 2022/部分 Win10 未注册 Linux Shell 命名空间 CLSID（`shell:::{B2B4A4D1-2754-4140-A2EB-9A76D9D7CDC6}`），`special_icon_for` 返回了通用空白页图标；WSL 子项在真实磁盘无发行版夹具路径时也退化为通用文件夹图标。本机 #193 仅因 Win11 注册了该 CLSID 才显示企鹅。
- **修复**：`apps/win-files/src/main.rs` 新增 `wsl_executable_path()`（遵循 `SystemRoot`，定位 `System32\wsl.exe`）、`is_wsl_unc_path()`（识别 Win10 `\\wsl$\<distro>` 与 Win11 `\\wsl.localhost\<distro>` 及子路径），`wsl_icon()` 优先从 `wsl.exe` 提取企鹅图标、仅在缺失时回退 Shell 命名空间；Linux 根行与所有 WSL UNC 子项统一使用该图标。新增 `wsl_unc_detection_handles_both_namespace_roots` 单测。
- **验证**：本地 `win-files` **7 passed**（`target/test-195-files.log`），全工作区 **347 passed + 1 ignored / 0 failed**（`target/test-195.log`）；本地隐藏桌面 `target/nav-193/with-wsl-expanded.png` 中 Linux 与 Ubuntu 子项均为企鹅。远端 #195 重新安装后探针 `<test-root>\verification\win10-195-probe.ps1` 截图：`win10-195/start-home.png` 分栏正确、`files-nix0-win10.png` 无 Home/Gallery/Linux、`files-wsl-win10.png` 与 `files-wsl-expanded-win10.png` 级联显示企鹅 Linux 行和 `Ubuntu-2...` 子项。安装包 `--list` 13/13，隔离 `tools` 安装/卸载退出码均 0（`target/installer-195-smoke-*.log`）。
- **产物与边界**：重建 `dist/WinShell-Installer.exe` **123,200,852 字节** / SHA-256 `41C4C86E67E3F67EC1FC3F4CCE38098AEAB9DAD84343F1E326D2150F854BD1B7`，版本副本 `dist/WinShell-Installer-195.exe`（`<已移除的下载链接>`）。远端为 Server 2022（Win10 时代 Shell API、英文快捷方式名），中文拼音分组用中文 `.lnk` 夹具实测；远端有 `wsl.exe` 但无真实 Lxss 发行版，发行版真实路径打开仍需在装有 WSL 的机器人工复核；本轮 Rust 1.100.1 重装为 minimal 组件，Clippy 未重跑（改动范围仅上述导航图标辅助函数与单测）。

### 5.37 接入 Windows 原生通知中心（#196，2026-12-24）

- **现状与根因**：此前 WinShell 只捕获 `Shell_NotifyIcon` 的 `NIM_MODIFY + NIF_INFO` 托盘气泡，收不到第三方程序通过 WinRT / Windows App SDK / `ToastNotificationManager` 发到 Windows Notification Platform（WPN）的 Toast，因此程序发出的通知在 WinShell 内不出现。
- **数据层**：新增 `crates/win-sysinfo/src/windows_notifications.rs`，动态加载系统 `winsqlite3.dll` 以只读方式轮询 `%LOCALAPPDATA%\Microsoft\Windows\Notifications\wpndatabase.db`（`win-sysinfo` 新增 `roxmltree = "0.21.3"`）。查询 `Notification.Type='toast'` 并关联 `NotificationHandler.PrimaryId`（AUMID）及 `HandlerSettings` 的 `s:toast`/`s:banner`、解析 `ToastGeneric`/`ToastText*` XML、`launch`/`activationType`、`duration`（short 6s / long 25s / reminder|alarm|incomingcall 常驻）、`<header title>` 与 `<action>`；应用名优先 `AppsFolder` 显示名并映射 `Windows Defender*`→“Windows 安全中心”、`Microsoft.Windows.Explorer`→“Windows 资源管理器”，图标经 `extract_apps_folder_icon_png` 提取，缺失时回退首字母 monogram。勿扰状态持久化在 `HKCU\Software\WinShell-RS\Notifications\DoNotDisturb`，同时读取系统全局通知开关与 `NoToastApplicationNotification` 策略；WinShell 自管 `dismissed-windows-notifications.txt` 已清除 ID，不写 WPN 数据库。支持 protocol/`ms-` 启动目标与 AUMID 激活回退。
- **UI 层**：`TrayNotification` 扩展 `app_id/launch/activation_type/actions/arrival_ms/allow_banner/banner_timeout_ms/is_windows_toast`，与托盘气泡合并排序；任务栏铃铛/计数继续按合并后的通知更新。右下角新增 `WinShellToastBanner`（`TOAST_W=382`、`TOAST_H=118`，按任务栏停靠方向与 DPI 贴合右下角），支持右侧滑入/淡入、6s/25s/常驻超时、最多 6 条队列、首次快照只建立基线不弹历史通知、全屏/勿扰/系统关闭时抑制；横幅正文点击激活并移除，右上角 `×` 仅移除不激活。通知与日历面板（`WinShellCalendarPanel`）新增带图标的通知行、来源/时间/标题/两行正文、单条 `×`、清除全部、勿扰开关以及可滚动通知列表（`ScrollHandle`，列表高度上限 248px，保留 3 行可视区并滚动查看更早通知）。
- **关键修复**：GPUI 对 `show:false` 窗口把初始 `WindowBounds` 延后到 `activate()` 才应用，WinShell 用 Win32 `ShowWindow(SW_SHOWNOACTIVATE)` 显示横幅时不经过该路径，导致窗口退回 1440×753 默认尺寸。`ToastBannerApp::sync_visibility` 在首次显示前按当前显示器物理矩形、任务栏高度、边框度量和 DPI 显式 `resize_own_window` + `move_own_window_position` 到 388×121 外框（客户区 382×118）。另外 GPUI 内置 `with_animation` 对从未被 `activate` 的窗口不推进动画帧，首帧会冻结在滑入起点（关闭按钮被裁掉、点击落到正文）；改为定时 16ms 的显式 `cx.notify` 驱动 220ms 滑入/淡入，并给正文列固定 260px 宽度避免关闭按钮被挤出。
- **验证**：`win-sysinfo` 新增 6 个通知解析/数据库单测通过；隐藏桌面夹具探针 `verification\notifications-196-probe.ps1`：`RESULT_NOTIFICATIONS_196_OK=True baseline_hidden=True banner_shown=True size_ok=True dismissed=True close_button=True persisted=True dnd_suppressed=True`；使用 Windows PowerShell 5.1 WinRT `ToastNotificationManager.CreateToastNotifier("WinShell.NotifyTest").Show()` 的真实 Toast 探针 `verification\notifications-196-real-probe.ps1`：真实 WPN 落库 `Id=1131`，横幅与通知中心均收到，`RESULT_NOTIFICATIONS_196_REAL_OK=True banner=True size_ok=True close_ok=True close_no_activate=True panel=True`，关闭 `×` 日志为 `dismiss id=win:1131 activate=false`；验证后已从真实 WPN 数据库清理全部 `WinShell.NotifyTest` 测试行。截图：`target\notifications-196\banner-settled.png`（横幅）、`banner.png`（滑入中）、`panel-with-native.png`（3 行原生通知与滚动区）、`panel-dnd.png`（勿扰）、`real-banner.png`/`real-panel.png`（真实 WinRT Toast）。全工作区 **353 passed + 1 ignored / 0 failed**（`target\test-196-workspace.log`）。
- **产物与边界**：重建 `dist\WinShell-Installer.exe` **123,409,361 字节** / SHA-256 `811F45F4A5C1177254711D8A9F77022BB19DFCCE19B9D47E540075AB4F841CE8`（`--list` 13/13），版本副本 `dist\WinShell-Installer-196.exe`；隔离 `tools` 静默安装/卸载退出码均 0（`target\installer-196-smoke-*.log`）。本轮远端 `TEST-VM` 离线，未做远端实机复测；Toast `<action>` 按钮已解析但横幅/面板尚未渲染按钮，`activationType=background` 的 COM 激活器回退为按 AUMID/协议打开；清除全部只写 WinShell 本地 dismissed 状态、不删除 WPN 行；Clippy 未重跑。

### 5.38 发布前完整复核与 0.1.96 版本重建（#197，2026-12-24）

- **版本统一为 `0.1.96`（三段式 `x.y.z`）**：`Cargo.toml` 的 `[workspace.package] version = "0.1.96"`，`tools\rc-pp\Cargo.toml`、`tools\shader-precompile\Cargo.toml` 同步，`Cargo.lock` 中全部 workspace 包刷新为 `0.1.96`；任务管理器“关于”版本改为读取 `env!("CARGO_PKG_VERSION")`；安装器清单 `installer.manifest` 的 `assemblyIdentity` 改为 `0.1.96.0`，安装器标题显示 `WinShell-RS 安装器 v0.1.96`。
- **构建脚本版本化**：`scripts\build-installer.ps1` 从 `Cargo.toml` 读取版本并校验三段式格式及与 `installer.manifest` 的一致性；构建后同时输出 `dist\WinShell-Installer.exe`、`dist\WinShell-Installer-0.1.96.exe` 与 `dist\WinShell-0.1.96.exe`（三者字节一致）。
- **完整复核结论**：`cargo test --workspace` **353 passed + 1 ignored / 0 failed**（`target\test-0.1.96-workspace.log`）；`cargo check --workspace --all-targets` 通过（`target\check-0.1.96-workspace.log`）；`cargo clippy --workspace --all-targets -- -D warnings` **0 警告**（`target\clippy-0.1.96-workspace.log`，复核中发现并修复 `win-shell-host` `toast_log` 的 `collapsible_if` 后重跑）。静态安全复核确认：原生通知模块以 `SQLITE_OPEN_READONLY` 只读轮询 WPN 数据库，仅写自身 `HKCU\Software\WinShell-RS\Notifications` 与本地 dismissed 状态文件，不写系统 WPN 数据库；发布 Rust 源码无 HTTP/下载/自更新网络代码（`crates\win-sysinfo\examples\net_probe.rs` 为示例程序不进入安装包）；安装器清单加载严格按已知组件/文件名白名单解析，卸载仅删除清单记录且 SHA-256 未变化的文件，接管项均有备份与恢复记录，隔离目录安装/卸载退出码均为 0。
- **回归与安装器烟测**：#196 通知夹具隐藏桌面探针在最终源码构建上重跑 `RESULT_NOTIFICATIONS_196_OK=True`（基线隐藏、横幅显示 388x121 外框/382x118 客户区、关闭按钮仅 dismiss 不激活、持久化、勿扰抑制）；`WinShell-Installer-0.1.96.exe --list` 显示 `嵌入 payload：13/13 个文件`；隔离目录 `--silent --components tools --takeover none --disable-services none` 安装退出码 0、生成安装清单，`--uninstall` 退出码 0 且空安装目录被清理（`target\installer-0.1.96-*.log`）。
- **产物**：`dist\WinShell-Installer-0.1.96.exe` **123,411,474 字节** / SHA-256 `4D0B9C5B13AD52F181776F31EFFAF4F8D4A67840CE6E7B880FAA1A986BB74094`，`dist\WinShell-Installer.exe` 与 `dist\WinShell-0.1.96.exe` 同哈希。
- **边界**：当前可见环境无在线远端 Win10，未做远端实机复测；PE 暂未嵌入 Win32 `VERSIONINFO` 资源，版本信息体现在安装器标题、任务管理器“关于”、文件名与安装清单中；历史未实现项（Toast action 按钮、#94 长期项等）不变。

### 5.39 发布前原创应用图标嵌入与任务管理器界面清理（#198，2026-12-24）

- **原创应用图标统一嵌入**：为 9 个随安装器分发的程序分别制作独立主题的原创图标（`win-files` 暖橙文件夹与蓝色圆标、`win-taskmgr` 青蓝活力曲线、`win-start` 紫底四瓣风车、`win-island` 洋红胶囊、`win-shell-host` 深灰显示器、`win-shell-install` 绿色安装圈、`win-shell-launcher` 珊瑚色纸飞机、`win-shell-watchdog` 深色盾牌心跳、`win-taskmgr-install` 青蓝齿轮显示器）；均为独立 AI 绘制并归一化为 1024px 透明母版后生成 16/20/24/32/40/48/64/128/256 九尺寸 `app.ico` 与 `app-256.png`，不复制 Windows 原生图标、资源管理器黄色文件夹、Edge 旋涡或 PowerShell 终端标识，避免商标与版权侵权。各程序 `assets\app.rc` 使用资源 ID 1，`build.rs` 通过 `embed-resource` 编入 PE；`win-installer` 沿用已原创的 `winshell-installer.ico`（ID 1）。同步修正 `crates\win-sysinfo\src\shell_host.rs`：托盘窗口从自身模块资源 `LoadImageW(Some(hinstance), ID 1, IMAGE_ICON, 0, 0, LR_DEFAULTSIZE | LR_SHARED)` 加载图标，失败才回退 `IDI_APPLICATION`，确保 `win-start` 等托盘程序在任务栏通知区显示专属小图标；WinShell 任务栏/进程列表继续通过可执行文件路径提取图标，因此安装后的 `win-taskmgr`、`win-files`、`win-start`、`win-island`、`win-shell-host` 等均显示各自图标。
- **任务管理器清理**：移除左侧导航顶部标题下的 `Rust · Win11 26H2 基线` 副标题；设置页“外观”仅保留“窗口外观 / 高对比度”，“行为”保留“结束任务确认 / 默认排序 / 进程分组 / 应用历史记录 / 全局热键”的用户可读表述，“关于”仅保留版本号 `0.1.96`；移除调试提示、材质判定、Windows 内部版本、DWM 桌面合成、系统透明效果、远程桌面会话、虚拟/镜像适配器、进程采样间隔、性能图历史长度、`SetProcessInformation`、ETW/SRUM、IFEO 接管命令等实现/诊断细节；性能、启动、用户、服务、应用历史等页头与错误提示改为面向普通用户的简洁表述（不再显示采样毫秒数、`WTS 会话枚举`、`SCM 枚举`、`Win32 服务`、注册表/应用商店实现细节等）。
- **其余残留排查**：清理 `win-start --help` 中的“P3 第一步”“自动化测试用”“调试用”等字样，清理 `win-shell-watchdog` 帮助中的“自动化测试用”，统一为面向用户的功能说明；对全部 `apps`/`crates` 非测试源码扫描 `26H2/基线/P1/P2/P3/自动化测试/调试用/测试模式/TODO/FIXME/mock/stub/占位` 等可见字符串，确认生产界面与正常 CLI 帮助无残留；仅保留 `win-installer` 在显式设置内部自动化环境变量时的跳过还原点日志（正常用户安装不会进入该分支）及未随安装包分发的 `apps/gpui-spike`、`dwm-spike` 开发实验子工程。
- **验证**：`verification\verify-icons-198.ps1` 对全部 10 个 release 可执行文件检查通过：每个均有 1 个图标组、可提取 256/48/16px 三个尺寸（`target\verify-198-final-icons.log`，`ICON_CHECK=PASS`）；隐藏桌面 `taskmgr-clean-198-probe.ps1` 启动 `target\release\win-taskmgr.exe --page settings` 成功截图 `target\verify-198-final\taskmgr\taskmgr-settings-clean.png`（窗口 1236x819 客户区 1220x780，标题栏左侧显示专属任务管理器小图标，侧栏无基线副标题，关于仅版本号）；全工作区 **353 passed + 0 failed + 1 ignored**（`target\test-198-workspace.log`）；`cargo clippy --workspace --all-targets -- -D warnings` 0 警告（`target\clippy-198-workspace.log`）；安装器 `--list` 13/13、隔离目录 tools 静默安装/卸载退出码 0 且目录清理（`target\installer-198-verify-*.log`）。
- **最终交付产物（覆盖 #197 的同版本二进制）**：`dist\WinShell-Installer-0.1.96.exe`、`dist\WinShell-0.1.96.exe`、`dist\WinShell-Installer.exe` 三者一致，**124,641,753 字节** / SHA-256 `F97FF6090810ED5EE6EC8116CC04E0F24C84F1C685629F5AEBA5CAECCE1796C9`（相对 #197：+1.23 MB，主要来自 9 个程序的多尺寸图标资源）。
- **边界**：当前版本保持 `0.1.96` 作为发版版本；PE 仍未嵌入 Win32 `VERSIONINFO` 资源；历史边界（Toast action 按钮、#94 长期项等）不变。

### 5.40 任务栏悬停预览防闪烁与最小化窗口完整预览（#200，2026-12-24）

- **版本**：发布版本递增为 `0.1.97`（根 `Cargo.toml`、`tools\rc-pp`、`tools\shader-precompile`、`Cargo.lock`、`installer.manifest` `0.1.97.0`），安装包产物同步为 `WinShell-Installer-0.1.97.exe` / `WinShell-0.1.97.exe`。
- **预览闪烁根因与修复**：GPUI `img()` 每次拿到新的 `Image::from_bytes` 都走异步解码，刷新间隔（180ms）内新帧未解码时旧图已被替换，导致任务管理器等持续刷新窗口的缩略图周期性空窗闪烁。`win-shell-host` 新增三层 `PreviewImageCache`（`retired/previous/current`）：新 PNG 先以新 `Arc<Image>` 压入 `current`，原 `current→previous→retired`，最老一代在第三代到来后才 `remove_asset(cx)`；`TaskPreviewApp::render` 按由旧到新绝对定位叠放三层，新帧解码期间下层旧帧持续可见，目标切换/关闭/结束应用时清理三层资产；渲染不再每帧重新 `from_bytes`。新增 `preview_image_cache_keeps_three_generations_while_refreshing` 单测。
- **最小化窗口预览**：`PrintWindow` 对最小化窗口返回空面。`win-sysinfo\window_thumb.rs` 新增 `is_window_minimized` 与 `capture_minimized_window`：读取 `WINDOWPLACEMENT`，普通窗口按 `rcNormalPosition`、最小化前最大化窗口按所属显示器工作区取尺寸；`RestoreMinimizedGuard` 兜底恢复原始最小化 placement；临时以 `SW_SHOWNOACTIVATE` 在原位置恢复（Windows 会把直接离屏的 `rcNormalPosition` 钳回桌面），紧接着 `SetWindowPos` 移到虚拟桌面外（保留 `SWP_NOACTIVATE`），`RedrawWindow` 仅做失效通知不阻塞跨进程绘制，随后轮询 `PrintWindow(PW_RENDERFULLCONTENT)`。`WindowThumbnail` 新增 `minimized: bool`，host 对 `minimized=true` 只冻结该帧，每 150ms 轻量 `IsIconic` 探测，窗口恢复后清空冻结并记录 `live_resume` 恢复实时抓取。
- **半绘制帧修复**：隐藏桌面首轮测试发现最小化抓取偶发只拿到标题栏 + 空白客户区（文字尚未绘制），原 `rgba_has_content` 把浅色背景误判为已就绪。现要求恢复后至少 170ms 且连续两次抓取内容一致才接受（首次等待 90ms、重试 45ms、最多 10 次/560ms 超时），并保留内容阈值兜底；修复后连续 3 次隐藏桌面验证与实时帧像素差 `diff_px=0`，文字完整。
- **验证**：全工作区 **356 passed + 1 ignored / 0 failed**（`target\test-0.1.97-workspace.log`）；`cargo clippy --workspace --all-targets -- -D warnings` 0 警告（`target\clippy-0.1.97-workspace.log`，修复两处测试代码 Clippy 告警）；普通预览回归 `hidden-preview-test.ps1`：`RESULT_PREVIEW_HOVER_CLOSE_END=True`（`target\preview-200\normal-preview-0.1.97-final.log`）；新增 `verification\hidden-preview-minimized-test.ps1`：隐藏桌面夹具启动 host，先验证普通预览后最小化夹具窗口，悬停任务栏按钮得到 `capture ... minimized=true`，抓取帧 280×133（源 420×200）、亮点 34005/35604、与实时帧 `diff_px=0`；持续约 1.2s 采样 `IsIconic` 全为 True，窗口原始位置 320,220,740,420 与前台窗口不变；恢复窗口后日志出现 `live_resume`、预览保持可见。连续 3 次 `RESULT_MINIMIZED_PREVIEW=True`（`target\preview-200\minimized-preview-0.1.97-run1..3.log`）。隐藏桌面为非交互桌面，`CopyFromScreen` 返回无效句柄，故通过 host 抓帧落盘 `WIN_SHELL_PREVIEW_DUMP_DIR` + PNG 校验和（`png_sum=`，仅测试环境变量启用）检查真实缩略图像素，未做屏幕录像。
- **安装器验证与产物**：`--list` 13/13；隔离目录 `--silent --components tools --takeover none --disable-services none` 安装退出码 0、`--uninstall --components all` 退出码 0 且空目录清理（`target\installer-0.1.97-*.log`）。三份产物一致：**124,639,693 字节** / SHA-256 `B2CE1E01C54C317C88F9CA8D063198615A260599517872B5EA3EB1901FB4B125`。
- **边界**：当前在线环境未包含 Win10 远端 `TEST-VM`，本轮未做 Win10 实机复测（改动仅用 Win32 `PrintWindow`/`SetWindowPlacement`/`SetWindowPos`/`RedrawWindow` 等 Win10 已有 API）；同应用多窗口预览上限仍为 4 个（`matching_windows`/`show_preview_group` 未改）；PE 仍未嵌入 `VERSIONINFO`；历史边界不变。

### 5.41 任务栏底部 1px 彩色细线与无边框窗口客户区对齐（#201，2026-12-24）

- **版本**：发布版本递增为 `0.1.98`（根 `Cargo.toml`、`tools\rc-pp`、`tools\shader-precompile`、`Cargo.lock`、`installer.manifest` `0.1.98.0`），安装包同步为 `WinShell-Installer-0.1.98.exe` / `WinShell-0.1.98.exe`。
- **现象与根因**：当前桌面 2560×1440、100% 缩放下，任务栏最底部一行（屏幕 y=1439）不是任务栏颜色而是壁纸彩色内容。Win32 实测已安装 0.1.96 的 `WinShellTaskbar:0:0`：outer `(-3,1391)-(2563,1442)`、client `(0,1391)+2560×48`；`WinShellDesktop:0:0`：outer `(-3,-1)-(2563,1442)`、client `(0,-1)+2560×1440`，两者客户区底边均为 1439、整屏最后一行无窗口覆盖。根因在 GPUI Windows 平台对无标题栏 popup 的边框偏移假设：`WM_NCCALCSIZE` 把客户区顶边恢复到窗口顶边（上边框 0px），不可见调整边框全部留在底部（3px），而 GPUI `calculate_window_rect`/`calculate_client_rect` 按 `height_offset/2` 对称拆成上 1px/下 2px，导致窗口客户区整体上移 1px 且底部少 1px；项目内 `own_window_metrics` 同样用 `frame_h/2` 推算 `top_offset`，使快速设置/日历/任务视图/通知横幅/托盘溢出层定位也偏上 1px。
- **修复**：`crates\win-sysinfo\src\shell_windows.rs` 的 `own_window_metrics` 改用 `ClientToScreen` 实测 `left_offset`/`top_offset`（失败才回退 `frame/2`）；新增 `align_own_window_client(hwnd, left, top, width, height)`，按实测边框偏移与目标物理矩形用 `SetWindowPos(SWP_NOACTIVATE|SWP_NOZORDER|SWP_NOOWNERZORDER)` 对齐客户区。`apps\win-shell-host\src\main.rs` 新增 `taskbar_physical_rect` 计算四向停靠的物理任务栏矩形；`TaskbarApp::new` 创建后对齐任务栏客户区到该矩形，`DesktopApp::new` 创建后对齐桌面客户区到显示器物理矩形；新增单测 `taskbar_physical_rect_flushes_to_each_monitor_edge_including_high_dpi`。
- **验证**：新增 `verification\hidden-edge-coverage-test.ps1` 在隐藏桌面依次以 `--dock bottom/top/left/right` 启动 debug 与 release 宿主，逐边核对客户区（`target\edge-201\edge-coverage.log`、`target\edge-201\edge-coverage-release.log`）：四向全部 `DESKTOP_OK=True TASKBAR_OK=True`、`RESULT_EDGE_COVERAGE=True`；bottom 任务栏 client `(0,1392)+2560×48` 底边 1440、desktop client `(0,0)+2560×1440`，top/left/right 亦分别贴合屏幕边缘。全工作区 **357 passed + 0 failed + 1 ignored**（`target\test-0.1.98-workspace.log`）；`cargo clippy --workspace --all-targets -- -D warnings` 0 警告（`target\clippy-0.1.98-workspace.log`）；安装器 `--list` 13/13，隔离目录 tools 静默安装/卸载退出码 0 且空目录清理（`target\installer-0.1.98-*.log`）。
- **产物**：`dist\WinShell-Installer-0.1.98.exe` / `dist\WinShell-0.1.98.exe` / `dist\WinShell-Installer.exe` 同哈希，**124,642,241 字节** / SHA-256 `ECA51CEF580B8A0EF1F828BE6B0982A9315928FED5B6B10FEAC7B67E0CC9AF68`。
- **边界**：隐藏桌面无法用 `CopyFromScreen` 做屏幕像素采样，本轮以 Win32 实测客户区矩形完整覆盖屏幕边缘（含底边 y=1440）为直接证据，未覆盖当前正在运行的用户桌面进程；远端 Win10 本轮不在线未实机复测（改动仅用 `ClientToScreen`/`SetWindowPos` 等 Win10 已有 API）；PE 仍未嵌入 `VERSIONINFO`；历史边界不变。

### 5.42 右键菜单连点、回收站空态图标与最小化动画锚点修复（#202–#204，2026-12-25）

- **版本**：发布版本递增为 `0.1.99`（根 `Cargo.toml`、`tools\rc-pp`、`tools\shader-precompile`、`Cargo.lock`、`installer.manifest` `0.1.99.0`），产物同步为 `WinShell-Installer-0.1.99.exe` / `WinShell-0.1.99.exe`。
- **右键菜单连续点击偶发丢失**：根因是所有原生菜单通过 `TrackPopupMenuEx` 模态运行，菜单打开期间外部右键会被系统消费用于关闭菜单，不会传给底层窗口，因此连续快速右键表现成每隔一次丢失。新增 `win-sysinfo::popup_owner::track_popup_menu_following_right_click` 与 `win-fs::track_popup_menu_following_right_click`：`TrackPopupMenuEx` 返回 0 时检查 `GetAsyncKeyState(VK_RBUTTON)` 仍按下，等待右键释放后取 `GetCursorPos`，若位置变化则在新位置重开同一 HMENU（最多 8 次）；`PopupMenuOwner` 新增 `cancelled_owners` 取消标记，被新请求 `cancel_active_owner` 取消的旧菜单不再重开，避免竞态。接入任务栏空白/运行窗口/固定项/托盘菜单、桌面菜单、Win+X 菜单以及桌面/文件管理器的 Shell `IContextMenu`。
- **清空回收站后图标仍为满**：`win-fs::recycle_bin_is_empty` 生产路径原先用 `recycle_bin_dirs().is_empty()`，会把只有孤立 `$R*` 残留而没有 `$I*` 项记录的目录判为非空；Shell 原生右键只把 `$I*` 当项目，所以出现“右键清空回收站已置灰、桌面图标仍显示满”。新增 `dir_has_recycle_items` / `recycle_bin_has_item_records`，仅扫描 `$I*` 项记录（排除目录）；保留 `dir_has_recycle_files` 供清空流程继续清理孤立 `$R*`。host 在轮询空/满切换与清空完成时清空 `icon_cache` 并记录 `recycle-state` 日志；新增单测 `recycle_bin_is_empty_ignores_orphan_payload_without_item_record`。
- **最小化左下角黑框与还原锚点**：根因是 `minimize_to_taskbar` / `restore_from_taskbar` 在 `ShowWindow(SW_MINIMIZE/SW_RESTORE)` 后立即恢复 `DWMWA_TRANSITIONS_FORCEDISABLED`，DWM 异步合成过渡时属性已恢复，原生过渡仍朝默认左下角收缩/展开。新增 `TransitionGuard`：读取原值 → 置 true 并 `DwmFlush` 提交 → 全程持有 → Drop 前 flush 再恢复；覆盖 `minimize_to_taskbar`、`restore_from_taskbar`、`minimize_shell_window`、`activate_shell_window`。restore 在 guard + overlay 下执行 `SW_RESTORE` / `DwmFlush` / `SetForegroundWindow` / 24ms 首帧等待后再释放；分组最小化前台窗口走任务栏锚点动画，其余窗口走 guarded minimize。
- **验证**：全工作区 **358 passed + 0 failed + 1 ignored**（`target\test-0.1.99-workspace.log`）；`check --workspace --all-targets` 通过（`target\check-0.1.99-workspace.log`）；Clippy `--workspace --all-targets` 0 源码警告（`target\clippy-0.1.99-workspace.log`）；隐藏桌面探针 `target\anim-probe.ps1` 对 0.1.99 release 宿主实测：激活点击后第二次点击 `MINIMIZED=True`、第三次点击 `RESTORED=True`、正常位置 `320,220,740,420` 保持不变、结束后无残留 `WinShellAnimOverlay`（`target\anim-probe-099\run.log` `ANIM_PROBE_OK`）。隐藏桌面无交互前景/屏幕 DC，overlay 抓帧与真实鼠标右键模态输入无法复现，右键重开与 DWM guard 以 Win32 行为与代码路径核对，需真实桌面人工复核。安装器 `--list` 13/13；tools 隔离安装退出码 0；默认目录 `%LOCALAPPDATA%\Programs\WinShell-RS` 已恢复为 0.1.99 全组件并全接管重启（系统还原点 #53，宿主 PID 31908）。
- **产物**：`dist\WinShell-Installer-0.1.99.exe` / `dist\WinShell-0.1.99.exe` / `dist\WinShell-Installer.exe` 同哈希，**124,672,884 字节** / SHA-256 `7DC50BCC9C4A43F44E9943247E3176F322F5B3102376E2269D904857E29C3F11`。
- **边界**：PE 仍未嵌入 `VERSIONINFO`；隐藏桌面无法验证真实 DWM 合成过渡与鼠标右键模态关闭（Win11 真实桌面需人工复核黑框和连续右键）；Win10 远端本轮未在线；`#94` 保持。

### 5.43 桌面右键“显示设置/个性化”ms-settings 路由修复（#204，2026-12-25）

- **版本**：发布版本递增为 `0.1.100`（根 `Cargo.toml`、`tools\rc-pp`、`tools\shader-precompile`、`Cargo.lock`、`installer.manifest` `0.1.100.0`），产物同步为 `WinShell-Installer-0.1.100.exe` / `WinShell-0.1.100.exe`。
- **现象与根因**：桌面空白处右键菜单来自原生 Shell `IShellView` 的 `IContextMenu`。其中“显示设置(&D)”“个性化(&R)”原先走 `IContextMenu::InvokeCommand` 的原生 `ms-settings:display` / `ms-settings:personalization` 动词；在 WinShell 接管 Shell、Explorer 协议关联不存在时，Shell 内部 `ShellExecuteEx` 阻塞约 45 秒后才失败并弹出“该文件没有与之关联的应用来执行该操作”。自定义回退菜单的 `apply_desktop_menu_action` 早已走 `open_uri` → `settings_launcher::open_settings_uri`，仅原生 Shell 菜单遗漏。
- **修复**：`win-fs\lib.rs` 新增 `BG_CMD_DISPLAY_SETTINGS = 0x7D41`、`BG_CMD_PERSONALIZE = 0x7D42` 与 `desktop_background_host_command`（规范化标签后精确匹配简体/繁体中文及英文 `Display settings`/`Personalize`/`Personalise`）。`prepare_background_menu` 仅在桌面背景（`desktop == true`）扫描顶层非子菜单项，用 `SetMenuItemInfoW(MIIM_ID)` 将命中项的命令 ID 改写为稳定宿主 ID；`background_menu_action` 将其映射为新增的 `ShellBackgroundAction::DisplaySettings` / `Personalize`。`win-shell-host` 的 `apply_shell_background_action` 复用 `open_uri("ms-settings:display", "显示设置")` / `open_uri("ms-settings:personalization", "个性化")` 直接拉起 WinShell 设置页；`win-files` 对同名动作也接入 `open_settings_uri`。文件夹背景菜单不改写，第三方命令 ID 保持不变。
- **验证**：`win-fs` 新增标签匹配单测与 `prepare_background_menu_rewrites_desktop_settings_commands`（桌面改写、第三方 ID 33 保留、文件夹菜单保持原始 ID 104 不改写）；全工作区 **360 passed + 1 ignored / 0 failed**（`target\test-0.1.100-workspace-rerun.log`；首轮 `multi_item_shell_menu_builds_and_invokes_copy_path` 因并发剪贴板 0x80070005 偶发失败，单独与次轮均通过）；`check --workspace --all-targets` 通过（`target\check-0.1.100-workspace.log`）；Clippy 0 源码警告（`target\clippy-0.1.100-workspace.log`）。隐藏桌面 release 探针 `verification\hidden-desktop-settings-menu-probe.ps1`（日志 `verification\hidden-desktop-settings-probe.log`）：真实弹出桌面菜单树中“显示设置(&D)”ID=32065、“个性化(&R)”ID=32066；选中后宿主分别于 484ms/261ms 内记录 `action=settings label=显示设置 dry_run=true uri=ms-settings:display` 与 `action=settings label=个性化 dry_run=true uri=ms-settings:personalization`，`D204_PROBE_OK`，无 45 秒阻塞。
- **安装与产物**：`--list` 13/13（`target\installer-0.1.100-list.log`）；隔离目录 `--components tools --dir target\installer-0.1.100-smoke\app` 安装/卸载退出码 0 且目录清理（`target\installer-0.1.100-{install,uninstall}.log`，测试还原点 #54）；默认目录 `%LOCALAPPDATA%\Programs\WinShell-RS` 已从 0.1.99 在线升级为 0.1.100 全组件全接管（`target\installer-0.1.100-default-upgrade.log`，系统还原点 #55，宿主 PID 30948，安装文件与 release 构建同哈希）。产物 `dist\WinShell-Installer-0.1.100.exe` / `dist\WinShell-0.1.100.exe` / `dist\WinShell-Installer.exe` 同哈希，**124,682,672 字节** / SHA-256 `602A7C5B16F91B20F6BBC5F4CF018EB7C4BC8C0665E2FBAEE5D39E06E8A8DAEC`。
- **边界**：隐藏桌面探针使用 `--dry-run-open` 核对菜单 ID 改写与宿主路由，实际设置窗口拉起复用已验证的 `settings_launcher` 路径（映射单测覆盖 `ms-settings:display`→`display`、`ms-settings:personalization`→`personalization`），未在隐藏桌面额外创建真实设置窗口；英文/繁体标签仅单测覆盖，未在对应语言系统实测；“显示管理”等未报告项未改写；PE 仍未嵌入 `VERSIONINFO`；远端 Win10 本轮不在线；历史边界不变。

### 5.44 托盘残影/重复图标清理与剪贴板访问加固（#205，2026-12-25）

- **版本**：发布版本递增为 `0.1.101`（根 `Cargo.toml`、`tools\rc-pp`、`tools\shader-precompile`、`Cargo.lock`、`installer.manifest` `0.1.101.0`），产物同步为 `WinShell-Installer-0.1.101.exe` / `WinShell-0.1.101.exe`。
- **托盘残影与重复图标**：根因在 `crates\win-sysinfo\src\tray_icons.rs` 的全局图标表只按 `NIM_DELETE` 删除条目；应用被强制结束或崩溃时窗口销毁但不会发送 `NIM_DELETE`，条目永久残留并变成不可点击的幽灵图标；重开应用后新 HWND 注册会再追加一条，出现两个托盘图标。新增 `prune_stale_icons_with` / `prune_stale_icons`（保留 `owner_hwnd == 0` 的无法校验条目，其余以 `IsWindow(owner_hwnd)` 判断，删除已销毁窗口），并在 `handle_payload` 应用事件前、`TrayIconServer::snapshot`、以及 `apps\win-shell-host\src\main.rs` 的三处托盘快照（250ms 轮询与 `snapshot_hidden_tray_icons` / `snapshot_visible_tray_keys`）前调用。新增单测 `prune_stale_icons_drops_dead_owner_windows`。
- **剪贴板卡死根因取证**：运行时多次调用 `GetOpenClipboardWindow()` / `GetClipboardOwner()` / `GetClipboardSequenceNumber()` 实测：复制图片后系统剪贴板被外部进程 `GameViewer.exe`（PID 25240，网易 UU 远程，窗口类 `UURemoteClipboard`，锁窗口 `0x404FA`）持有约 150 秒不释放（10:22:55–10:25:21，序列号停在 90），期间任何应用 `OpenClipboard` / 粘贴都被阻塞或失败，与用户所述“粘贴渐渐卡死、强制停止弹不出、强制结束后托盘残影”吻合。源码与运行时复核：WinShell 无任何持续剪贴板轮询/剪贴板监听，`win-shell-host` 仅在用户桌面粘贴/剪切时读取文件剪贴板，`win-island` 当时未运行；持有锁的外部进程无法由 WinShell 从外部强制 `CloseClipboard`，需用户在 UU 远程关闭剪贴板同步或退出该软件。
- **WinShell 侧加固**：`apps\win-island\src\platform.rs` 新增 `clipboard_has_text()`（`IsClipboardFormatAvailable(CF_UNICODETEXT)` 单次非阻塞探测）与 `clipboard_sequence_number()`（`GetClipboardSequenceNumber`，不打开剪贴板），`read_clipboard_text()` 先检查文本格式，图片/文件剪贴板不再打开；`apps\win-island\src\main.rs` 新增 `last_clipboard_seq`，tick 中仅在序列号变化且为文本剪贴板时读取，读取成功后才消费序列号（被占用则下个 tick 重试），点击复制与重新开启开关时同步/重置序列号，设置说明改为“仅当剪贴板内容变化时读取文本”。后台监控 `target\clipboard-lock-monitor.log` 在 10:29–10:35 期间对主动设置位图记录均为 `open=0`，未再触发持锁。
- **验证**：全工作区 **361 passed + 1 ignored / 0 failed**（`target\test-0.1.101-workspace.log`）；`check --workspace --all-targets` 通过（`target\check-0.1.101-workspace.log`）；Clippy 0 源码警告（`target\clippy-0.1.101-workspace.log`）。隐藏桌面 release 探针 `verification\hidden-tray-prune-probe.ps1` 对 0.1.101 宿主连续发送 3 条不同已销毁 owner HWND 的 `NIM_ADD`：`icons=1,1,1`，无累积重复图标，`D205_TRAY_PRUNE_PROBE_OK`（`target\tray-prune-probe\probe.log`）。
- **安装与产物**：`--list` 13/13（`target\installer-0.1.101-list.log`）；隔离目录 `--components tools --dir target\installer-0.1.101-smoke\app` 安装/卸载退出码 0 且空目录清理（`target\installer-0.1.101-{install,uninstall}.log`，还原点 #56）；默认目录 `%LOCALAPPDATA%\Programs\WinShell-RS` 由 0.1.100 在线升级为 0.1.101 全组件全接管（`target\installer-0.1.101-default-upgrade.log`，还原点 #57，宿主 PID 31332，安装主机 hash 与 release 一致）。产物 `dist\WinShell-Installer-0.1.101.exe` / `dist\WinShell-0.1.101.exe` / `dist\WinShell-Installer.exe` 同哈希，**124,690,939 字节** / SHA-256 `D3A6D99ADA992C76900C45E24DD866369D0120AD5EBF8B1ABE017023805F8269`。
- **边界**：剪贴板卡死主因是外部 UU 远程进程长期占用剪贴板，WinShell 无法强制其它进程释放；本轮未改动或退出用户远程会话，需用户在 UU 远程关闭剪贴板同步/退出后复测粘贴。WinShell Island 文本历史加固仅有单测与编译验证，未在隐藏桌面启动完整灵动岛窗口。PE 仍未嵌入 `VERSIONINFO`；远端 Win10 本轮未复测；`#94` 保持。

### 5.45 资源管理器右键菜单动作闭环与属性修复（#206，2026-12-25）

- **版本**：发布版本递增为 `0.1.102`（根 `Cargo.toml`、`tools\rc-pp`、`tools\shader-precompile`、`Cargo.lock`、`installer.manifest` `0.1.102.0`），产物同步为 `WinShell-Installer-0.1.102.exe` / `WinShell-0.1.102.exe`。
- **背景/条目菜单动作闭环**：`win-files` 的查看（列表/大图标）、自动排列、对齐网格、递增/递减、按大小排序、刷新、属性、自定义文件夹、授予访问权限、新建文件夹/文本文档、两次“撤消 新建”、在 WinShell 中打开、条目单选/多选删除与背景“撤消 删除”均经隐藏桌面实测有真实结果。修复 `hidden-files-menu-actions-probe.ps1` 的“撤消”首字编码（`0x6492` 误作“撒”改为 `0x64A4`）。
- **条目“属性”误报与多选属性无窗口**：原条目右键“属性”弹 `#32770` 标题“桌面 / 此项目的属性未知。”。`crates\win-fs\src\lib.rs` 优先以 `IContextMenu::GetCommandString(GCS_VERBW)` 取规范动词后调用，并将条目“属性”改写为宿主 ID `ITEM_CMD_PROPERTIES=0x7D52`；`ShellItemAction` 新增 `Properties`，`rewrite_item_menu_commands` 同时改写 Delete/Properties；`win-files` 两条原生菜单路径单选走 `win_sysinfo::show_properties`，多选走 `win_fs::show_multi_properties`。多选无窗口的根因是 `bind_children` 用内部 COM 指针身份比较父目录误返回 87，且 `SHMultiFileProperties` 后线程立即退出关闭 out-of-proc 属性层；删除误判，改为独立 STA 线程、消息泵保活并等待新增可见 `#32770` 销毁（上限 600 秒）。
- **验证**：全工作区 **364 passed + 1 ignored / 0 failed**（`target\test-0.1.102-workspace.log`）；`check --workspace --all-targets` 通过（`target\check-0.1.102-workspace.log`）；`win-fs` 42 passed / 1 ignored；release 编译无新增 warning。隐藏桌面探针：`hidden-files-menu-actions-probe.ps1` 全部步骤通过（查看/排序/刷新/属性/自定义/共享/新建/撤消新建/在 WinShell 中打开/删除撤消）；`hidden-files-item-undo-probe.ps1` 单选删除与撤消通过；`hidden-files-multiselect-undo-probe.ps1` 框选两项→“删除 2 个项目”→隔离回收站→背景“撤消 删除”恢复 2 项通过；`hidden-files-item-actions-probe.ps1` 单选属性 `alpha.txt 属性` 474×648、创建快捷方式 `.lnk`、多选合并属性 `[alpha.txt, ... 属性]` 425×648 均通过。0.1.102 release 下 `verification\hidden-desktop-settings-menu-probe.ps1` 重跑 `D204_PROBE_OK`（显示设置/个性化 257ms/261ms 内 dry-run 路由）。
- **安装与产物**：`--list` 13/13（`target\installer-0.1.102-list.log`）；隔离目录 tools 静默安装/卸载退出码 0 且空目录清理（`target\installer-0.1.102-{install,uninstall}.log`，还原点 #59）。产物 `dist\WinShell-Installer-0.1.102.exe` / `dist\WinShell-0.1.102.exe` / `dist\WinShell-Installer.exe` 同哈希，**124,770,101 字节** / SHA-256 `18F494FDE106A4C3B510CDA9568097DC617C76C609639A5FD422C39ED14047A7`。
- **远端 TEST-PC 验证**：下载包哈希与交付一致；隔离安装 `files` 组件（不接管）后隐藏桌面运行 0.1.102 `win-files.exe`：`hidden-files-item-undo-probe.ps1`、`hidden-files-multiselect-undo-probe.ps1` 通过；`hidden-files-item-actions-probe.ps1` 的单选属性（`alpha.txt 属性` 474×648）与创建快捷方式通过；聚焦多选属性探针通过（`alpha.txt, ... 属性` 425×648）；`hidden-files-menu-actions-probe.ps1` 背景动作全部通过，仅“在 WinShell 中打开”因隔离安装未接管、Shell 动词未注册而按预期缺席；整段 item-actions 在远端慢 Shell 下与“外部立即删除刚创建的快捷方式”竞态导致后续多选菜单未弹出，拆分聚焦后多选属性正常。验证完成后卸载隔离组件并清理 `<test-root>\WinShell-Test-0.1.102`。
- **边界**：远端 TEST-PC 当前实际系统为 Windows 11 专业版 26300，并非此前的 Win10/Server 2022 环境；本机活动桌面未覆盖安装；原生第三方条目（复制文件地址/打开方式/发送到/压缩等）仅检查菜单结构存在，剪贴板类未点击以免覆盖用户剪贴板；`show_multi_properties` 保活上限 600 秒且依赖 `#32770` 检测，跨父目录多选未专门处理；桌面宿主“撤消”栈仍为空；PE 未嵌 `VERSIONINFO`；`#94` 保持。

### 5.46 文件夹/文件拖入回收站删除修复（#207，2026-12-25，0.1.102 同版本重建）

- **版本**：按用户要求版本号保持 `0.1.102` 不变（`Cargo.toml`、`tools\rc-pp`、`tools\shader-precompile`、`Cargo.lock`、`installer.manifest` `0.1.102.0` 均未改），同版本覆盖重建发布产物。
- **修复三条路径**：
  1. **桌面进程内拖拽**：`apps\win-shell-host\src\main.rs` 原先只把桌面图标拖拽当网格移动；新增 `recycle_bin_icon_bounds`、`point_in_bounds`、`delete_paths_to_recycle_bin`，在 `finish_pointer_action` 释放时判断落点是否位于桌面回收站图标边界内，命中则调用 `win_fs::delete_to_recycle_bin` 逐项删除真实路径，并刷新桌面条目、清空选中、清图标缓存与回收站空/满状态。
  2. **外部 OLE 拖入桌面**：桌面根元素注册 `.on_drop::<ExternalPaths>`，`handle_external_drop` 用 `window.mouse_position()` 判断落点（`FileDropEvent::Submit` 会更新该坐标）；命中回收站图标范围时调用同一删除函数，落在其它桌面位置忽略，避免擅自移动文件。
  3. **`win-files` 拖放来源/目标**：`handle_external_drop` 在 `SpecialView::RecycleBin` 页面接收拖入真实路径并删除、刷新，不再报“无法将项目放入此位置”；`begin_external_drag` 的 `DragOutcome::Copy` 分支（GPUI Windows drop target 固定返回 `DROPEFFECT_COPY`）改为观察文件系统，全部路径消失时刷新并提示“已移动 N 个项目”，部分消失提示检查，未消失才提示已复制。
- **安全边界**：`crates\win-fs\src\lib.rs` 新增 `pub fn is_recycle_payload(path: &Path) -> bool`（`$R…` 且配对 `$I…` 存在）；桌面删除与回收站页面删除过滤该函数，跳过已是回收站载荷的条目避免二次回收；新增单测 `recycle_payload_detection_requires_paired_info_record`。
- **本地验证**：全工作区 **365 passed + 1 ignored / 0 failed**（`target\test-0.1.102-workspace-drop.log`）；`check --workspace --all-targets` 通过（`target\check-0.1.102-drop-workspace.log`）；`win-fs` 43 passed / 1 ignored（`target\test-0.1.102-win-fs-drop.log`）。0.1.102 release 重新运行三项隐藏桌面探针全部通过：桌面内拖文件夹与文件到回收站（`DESKTOP_RECYCLE_DRAG_PROBE_OK`）、`win-files` → 桌面回收站图标物理 OLE 拖拽（`FILES_TO_RECYCLE_OLE_PROBE_OK`）、源窗口 → 已打开回收站页（`FILES_TO_RECYCLE_PAGE_PROBE_OK`）；探针脚本新增 `-BinDir` 参数以便直接验证 release/安装目录二进制。
- **安装与产物**：安装器 `--list` 13/13（`target\installer-0.1.102-drop-list.log`）。重建产物 `dist\WinShell-Installer-0.1.102.exe` / `dist\WinShell-0.1.102.exe` / `dist\WinShell-Installer.exe` 同哈希，**124,779,772 字节** / SHA-256 `048EEB60D7329314F35297C7AFACB24993BC686E4DFA9630B16358C13997DA14`。
- **远端 TEST-PC 验证**：下载包哈希与交付一致；隔离目录静默安装 `files,host`（`--takeover none --disable-services none`，还原点 #17）后在隐藏桌面运行同一组 0.1.102 探针，桌面内拖文件夹/文件到回收站、`win-files` 拖文件夹到桌面回收站、拖文件夹到已打开回收站页三条路径均通过，隔离回收站生成 `$R/$I` 载荷且文件夹内 `inside.txt` 保留；随后 `--uninstall --dir` 退出码 0、移除 9 个文件并删除空安装目录与测试目录。远端实际系统为 Windows 11 专业版 26300（并非 Win10/Server 2022）。
- **边界**：从桌面图标拖出到其它应用窗口（跨进程 OLE 源）仍未实现；拖到桌面非回收站区域的外部 OLE 当前忽略，源 `win-files` 仍可能按 COPY 提示已复制；本机活动桌面未执行覆盖安装；PE 未嵌 `VERSIONINFO`；`#94` 保持。

### 5.47 中文文件夹拖入回收站崩溃与 Rewards 静默自启动修复（#208，2026-12-25，0.1.102 同版本重建）

- **版本**：按用户要求版本号保持 `0.1.102` 不变，同版本覆盖重建发布产物。
- **根因一：中文名称拖入回收站触发宿主 panic**：`crates\win-fs\src\lib.rs` 的 `strip_recycle_prefix(name, prefix)` 原实现用 `name[..prefix.len()]` 按字节截取 UTF-8 字符串。真实桌面拖放“新建文件夹”进回收站时，`is_recycle_payload` 对中文名称调用该函数，前缀长度 2 落在“新”字的 3 字节 UTF-8 编码内部，直接 panic，宿主进程在 `SHFileOperationW` 之前退出，看门狗随后拉回原生 Explorer，表现为桌面黑屏并恢复旧样式、文件夹未删除。修复为 `name.as_bytes()` 与 ASCII 前缀字节做 `eq_ignore_ascii_case` 比较，匹配后用 `name.get(prefix_bytes.len()..)` 取后缀，任何非 ASCII 名称均不会 panic。新增单测 `recycle_prefix_handles_non_ascii_names_without_panicking`，覆盖“新建文件夹”“说明.txt”不 panic、`$R新建文件夹` 去前缀、纯中文/单字“新”不匹配及 `$R中文载荷` 映射 `$I中文载荷`。
- **根因二：MSIX 打包启动任务参数丢失**：`crates\win-sysinfo\src\startup.rs` 的 `StartupSource::Packaged` 原只保存 `aumid`，`activate_packaged_startup` 调用 `IApplicationActivationManager::ActivateApplication` 时传 `PCWSTR::null()`，忽略清单中的 `uap10:Parameters="--hidden"`。本机 Microsoft Rewards `AppxManifest.xml` 声明 `Executable="microsoft-rewards-desktop.exe"`、`EntryPoint="Windows.FullTrustApplication"`、`uap10:Parameters="--hidden"`，导致登录自启动弹出主窗口。修复为 `StartupSource::Packaged` 增加 `arguments: Option<String>`，`collect_packaged_startup_apps` 从 `task.parameters` 提取 trim 后非空参数并用于展示及激活；`activate_packaged_startup(aumid, arguments)` 将参数转 UTF-16 传入激活接口，AUMID 激活失败时仍回退到带参数的清单命令启动。
- **本地门禁**：全工作区 **366 passed + 1 ignored / 0 failed**（`scripts\cargo.ps1 test --workspace --quiet`，`check --workspace --all-targets` 通过）；新增 1 项中文回收前缀单测，既有 `parses_rewards_extension_executable_and_parameters` 保持通过。
- **本地与远端验证**：本地 release 隐藏桌面中文夹具“新建文件夹”隔离回收站拖放通过 `DESKTOP_RECYCLE_DRAG_PROBE_OK`，桌面日志 `drop-recycle-item name=新建文件夹 ok=true`、`drop-recycle names=新建文件夹`。远端 TEST-PC 下载包 SHA-256 与交付一致；隔离安装 `files,host` 后在隐藏桌面运行 0.1.102 探针：① `hidden-startup-rewards-probe.ps1` 输出 `STARTUP_REWARDS_PROBE_OK`，Rewards 进程命令行为 `microsoft-rewards-desktop.exe --hidden`，Tauri 主窗口 `visible=False`；② `hidden-desktop-recycle-drag-probe.ps1` 中文文件夹隔离回收站与 `-RealRecycle` 真实 D 盘回收站均通过（`FOLDER_DRAG_OK`、`DESKTOP_RECYCLE_DRAG_PROBE_OK`，真实回收站 `$R/$I` 计数增加且载荷完整）；③ `hidden-files-to-recycle-ole-probe.ps1` 从 `win-files` 拖中文文件夹到桌面回收站输出 `FILES_TO_RECYCLE_OLE_PROBE_OK`，宿主日志 `drop-recycle-item source=external-ole name=新建文件夹 ok=true`；④ `hidden-files-to-recycle-page-probe.ps1` 拖中文文件夹到已打开回收站页输出 `FILES_TO_RECYCLE_PAGE_PROBE_OK`。
- **探针修正**：隐藏桌面 `SwitchDesktop` 后 GPUI 文件管理器窗口已可见，原探针再调用 `ShowWindow(SW_SHOW)` 反而使窗口隐藏、拖拽输入落空；移除该调用后 OLE/页面探针在中文夹具与 ASCII 对照均通过（产品代码无回归）。`hidden-desktop-recycle-drag-probe.ps1` 真实回收站目录改为按夹具所在卷根解析（不再假定系统盘）；`hidden-startup-rewards-probe.ps1` 等待放宽至 45 秒并按 `done entries=` 判定、轮询 Rewards 窗口创建；`hidden-files-to-recycle-page-probe.ps1` 增加输入驱动退出码日志。
- **安装与产物**：安装器 `--list` 13/13；重建产物 `dist\WinShell-Installer-0.1.102.exe` / `dist\WinShell-0.1.102.exe` / `dist\WinShell-Installer.exe` 同哈希，**124,776,757 字节** / SHA-256 `08AE60A4CD6FCA1129CA5EDD52875CC43FDAE9A2CB5C56E16AE11A01523AB7F6`（`<已移除的下载链接>`）。
- **远端收尾与边界**：远端隔离安装实例 `--uninstall --dir` 退出码 0，移除 9 个文件、安装清单与空目录，测试目录 `<test-root>\verify-208` 已删除，无残留 WinShell/Rewards 进程。远端系统会把 D 盘删除重新送入 D 盘回收站，测试目录删除后残留 300 项均为 `verify-208` 测试产物的 `$R/$I`（已逐项解析原始路径确认无用户文件；系统 `SHEmptyRecycleBinW`/`Clear-RecycleBin` 在该环境挂起，未能自动清空）。本机活动桌面未覆盖安装；PE 未嵌 `VERSIONINFO`；`#94` 保持。

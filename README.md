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

## 使用语言

- 开发语言：Rust（通过 windows-rs 调用 Win32/COM，使用 GPUI 绘制界面），包含少量 C 与 PowerShell 脚本。
- 界面语言：简体中文。

## 开源协议

本项目采用 MIT 协议，并附加以下限制：**禁止 Anthropic 的 Claude（包括 Claude Code、Claude API、Claude 系列模型及相关产品）以任何方式使用、复制、修改、分发本项目源码、文档或编译产物。**

详见 [`LICENSE`](LICENSE)。
## 托盘修复记录（#221，0.1.105）

- 问题：鼠标悬停右下角微信托盘图标时，微信自弹的消息提示框出现在屏幕左上区域（如 `(512, 405)`），而不是位于右下角微信图标正上方。
- 根因：
  1. 旧实现未维护图标固定槽位矩形，`Shell_NotifyIconGetRect` 回退使用点击/悬停锚点 ±12px，且 `post_tray_mouse_move` 每次转发悬停 `WM_MOUSEMOVE` 都会用光标瞬时值覆盖锚点；当光标在悬停容差内移出或快速划过图标时，应用查询到的图标矩形随光标漂移，按图标矩形定位的提示框随之偏离右下角锚点。
  2. 悬停回调 `WM_MOUSEMOVE` 的 `wParam` 直接取光标瞬时值，光标处于格子边缘时坐标也随之偏移。
  3. 提示泵送使用 `±56px` 容差判断光标是否仍在图标上（图标槽位实际宽仅 32px），光标离开图标后仍在继续泵送 `WM_MOUSEMOVE`，给应用的延迟弹窗续命。
- 修复：
  - 新增固定槽位矩形表 `TRAY_SLOT_RECTS`（`register_tray_slot_rect` / `tray_slot_rect`），主任务栏按右侧固定控件精确宽度计算 32px 槽位、溢出面板按 40px 网格计算槽位，在悬停进入时登记；`NIM_DELETE` 时同步清理槽位矩形。
  - `handle_tray_get_rect_query`（`Shell_NotifyIconGetRect`）优先返回登记的固定槽位矩形，不再随光标或点击漂移。
  - `post_tray_mouse_move` 移除覆盖点击锚点的副作用；`tray_forward_hover_callback` 统一使用图标槽位中心坐标打包 `wParam`。
  - `TrayTooltipApp` 悬停泵送范围收紧为图标槽位矩形（横向 ±4px、纵向 ±6/8px 容差），光标离开槽位立即停止泵送 `WM_MOUSEMOVE`，与原生 Explorer 行为一致。
- 验证：`clippy --workspace --all-targets -D warnings` 0 告警，`cargo test --workspace` 全部通过（含新增固定槽位优先于漂移锚点单测）；在独立隐藏桌面测试机用正式安装包隔离安装出的 host 于隐藏桌面实测：槽位矩形中心与真实图标中心仅差 1px，`wParam` 偏差 ≤1px，弹窗水平中心位于图标正上方（偏差 1px、底边在任务栏上方），光标快速移至左上角后延迟弹窗仍锚定在图标正上方，离开图标 450ms 后 `WM_MOUSEMOVE` 增量为 0；211 消息卡回归与 9 图标回归通过；隔离卸载退出码 0 且目录清空。

## 托盘修复记录（#222，0.1.105）

- 问题：Tailscale 的托盘图标在右下角主任务栏消失（进程与 `NIM_ADD` 均正常，`tray-icons.tsv` 中存在 `guid:2419edfb...` 条目）。
- 根因（后续在 #223 实测修正认知）：
  - 旧版托盘可见性只看自有正向白名单 `tray-visible.txt`，导致未写入白名单的应用不显示。
  - #222 误将 `HKCU\Control Panel\NotifyIconSettings` 中 `IsPromoted` **缺省**当作原生提升显示；实测真实系统 40 个注册表项中仅 4 个显式 `IsPromoted=1`，其余 Tailscale、豆包、UU 等默认项均为 `IsPromoted` 缺省且原生默认收在 `^` 隐藏区，导致 #222 引入“安装后全部软件都跑到右下角主任务栏”的回归（由 #223 修正为仅 `IsPromoted=1` 默认提升）。
- 修复（#222 已落地的基础设施）：
  - `win-sysinfo` 新增 `tray_native_promoted`（按 IconGuid / 路径+UID 匹配读取原生 `IsPromoted`）与 `set_tray_native_promoted`（对已有注册表子项写 `IsPromoted` DWORD，成功后刷新缓存；不新建子项）。
  - 新增显式隐藏列表 `tray-hidden.txt`（`WIN_SHELL_TRAY_HIDDEN_FILE` 可覆盖路径）与统一有效可见计算。
  - 任务栏可见区、`^` 溢出面板、托盘拖拽跨区移动、设置页“其他系统托盘图标”开关统一走该有效可见计算，并在用户拖拽或切换开关时双向同步原生 `IsPromoted`。

## 托盘修复记录（#223，0.1.105）

- 问题（#222 包实机反馈）：
  1. Tailscale 右下角仍看不到图标（用户此前拖拽已将其写入 `tray-hidden.txt` 且 `IsPromoted=0`，位于 `^` 隐藏面板内，非图标丢失）。
  2. 安装后大量软件都跑到右下角主任务栏可见区。
  3. 把图标从主任务栏拉进隐藏区时首开面板出现右侧白色竖条/白框，二次打开 `^` 才正常。
  4. 微信鼠标悬停消息提示框仍出现在屏幕左上角而非图标上方。
- 根因与修复：
  1. **默认提升规则**：`IsPromoted` 缺省原按 `unwrap_or(true)` 提升。改为优先级：`tray-hidden.txt` 显式隐藏 > `tray-visible.txt` 显式显示 > 仅 `IsPromoted == 1` 默认提升可见，`IsPromoted=0` 或缺省默认收进 `^` 隐藏面板（与原生 Win11 一致）。Tailscale 不硬编码特判，按用户当前隐藏设置正常显示在 `^` 面板内，可从 `^` 拖回主任务栏或在设置页开启。
  2. **拖拽白框**：原 `tray_overflow_columns(count)` 令窗口宽度随图标数量从 1 变 2 变化（80→120），`SetWindowPos` 先扩大窗口而 GPUI 首帧未及时铺满新区域露出白底，二次打开无需 resize 所以正常。修复为固定 5 列 × 4 行外框（client 234×194，外框固定约 240×197），运行中可见状态下绝不 resize（仅在隐藏状态且外部 DPI 改变导致尺寸不符时调整）；`TrayOverflowApp` 轮询缩短至 80ms，网格固定高度 `.overflow_hidden()`；拖拽离开任务栏自动打开面板不再要求隐藏区非空，并锚定在 chevron 槽位中心而非光标位置。（注：#227 已修正为“按隐藏图标数量自适应紧凑尺寸 + 隐藏态预 resize + 拖拽预占一格”，固定 5×4 外框导致面板异常放大的问题已移除，防白框机制继续保留。）
  3. **微信提示位置**：`Shell_NotifyIconGetRect` 槽位此前仅在 hover 回调懒注册，未悬停或隐藏图标查询未命中时回退到陈旧点击锚点或 `GetCursorPos`（导致气泡飞到光标或左上角）。修复为 `TaskbarApp::render` 每次渲染主动注册全部可见槽位及 chevron 回退矩形（`register_tray_fallback_slot_rect`，支持多显示器按查询窗口 `MonitorFromWindow` 匹配对应显示器 chevron），`TrayOverflowApp::render` 主动注册面板内槽位；`handle_tray_get_rect_query` 常规回退固定为托盘锚点或 `SPI_GETWORKAREA` 右下角固定矩形，常规路径不再使用 `GetCursorPos`（仅保留 `SPI_GETWORKAREA` 失败时的极端二级兜底）。
  4. **chevron 面板锚点与触发矩形精度**：chevron 开关保留在 `on_click`（避免 GPUI 按下时多路事件重复触发 toggle），面板居中锚点改用 chevron 槽位真实矩形中心（不再用可能偏离按钮的光标 X/Y），外部点击 watcher 的豁免矩形 `trigger_rect` 改用精确 chevron 槽位矩形（不再用光标位置 ±16px 窄框），消除“点在槽位偏侧被误判为外部点击而先关后开”的竞态。
- 验证：`clippy --workspace --all-targets -D warnings` 0 告警，`cargo test --workspace` 全部通过；独立隐藏桌面测试机正式安装包隔离安装实测。

## V0.2.0 发版前复核与版本升级（#224）

- 发版前复核：`clippy --workspace --all-targets -- -D warnings` 0 告警；`cargo test --workspace` 全量通过（400 passed / 0 failed / 2 ignored）。
- 版本升级：自 `0.1.105` 升级为三段式 `0.2.0`（展示名 `V0.2.0`）。`[workspace.package]`、`tools/rc-pp`、`tools/shader-precompile`、`Cargo.lock` 与安装器 `installer.manifest`（`0.2.0.0`）统一一致；任务管理器关于页与安装器标题经 `env!("CARGO_PKG_VERSION")` 自动展示 `0.2.0`。
- 发版纪律：GitHub 仓库 `abandoer/WinShell-RS` 在发版前保持私有（private=True），核对报告交付用户确认后再执行正式发布/公开动作。用户确认实机测试通过后，2026-12-27 已同步至 `main` 并将仓库开源。

## 0.2.0 实机三项问题修复（#225–#227，版本保持 0.2.0）

- 问题（0.2.0 实机反馈）：
  1. Tailscale 托盘图标仍缺失。
  2. 隐藏图标面板（`^`）被放大成固定 5×4 异常大小，只有少量隐藏图标时出现大片空白。
  3. 微信鼠标悬停消息提示框仍出现在屏幕左上角，而不是图标正上方。
- 根因：
  1. **共用协议缺口 `SHAppBarMessage(ABM_GETTASKBARPOS)`**：shell32 向 `Shell_TrayWnd` 发送 `WM_COPYDATA(dwData=0, cbData=64)`，WinShell 此前对所有 `dwData=0` 返回 0。微信靠该返回值取得任务栏边/矩形来定位气泡，失败时退回 `(0,0)` 左上角；Tailscale 的 Go 托盘库 `tailscale/walk` 在 `NewNotifyIconWithGUID` 创建窗口后先调用 `isTaskbarPresent()`（即 `SHAppBarMessage(ABM_GETTASKBARPOS) != 0`），返回 0 时直接跳过 `NIM_ADD`，导致图标根本没有注册（`SetIcon`/`SetVisible` 只发 `NIM_MODIFY` 失败，只有收到 `TaskbarCreated` 广播才恢复）。
  2. 微信还会用 `FindWindow("Shell_TrayWnd") + GetWindowRect + PtInRect` 辅助判断任务栏，协议窗口 0×0 会让它判定失败。
  3. #223 为避免可见态 resize 露白，改用固定 5×4 外框，所有隐藏图标数量都显示 234×194 逻辑像素，失去原生紧凑尺寸。
- 修复：
  1. `tray_icons.rs` 新增 `WM_COPYDATA dwData==0 && cbData==64` 的 `ABM_GETTASKBARPOS` 响应：解析 offset 40 的 `msg==5` 与 offset 48 的全局 atom，`LoadLibraryW("shcore.dll")` 取序号 184（原型 `(atom, 0) -> *mut c_void`）得到 40 字节共享 payload，仅写回 offset 12 的 `uEdge` 与 16..32 的 `rc`（left/top/right/bottom），其余字段保持不动，成功返回 1；失败安全返回 0。任务栏边/矩形由主 `TaskbarApp::render` 通过 `register_tray_taskbar_geometry` 实时上报，无上报时用 `SPI_GETWORKAREA + GetSystemMetrics` 推导（含自动隐藏任务栏底部条带）。
  2. 同步隐藏协议窗口 `Shell_TrayWnd` 的窗口矩形到真实任务栏条带（`SetWindowPos(... SWP_HIDEWINDOW)` 保持隐藏，不移动 Explorer 窗口），使微信的窗口矩形辅助检测与主协议一致。上报矩形改用 `win32_client_rect_on_screen` 取任务栏可见客户区（如 `0,1032,1920,1080`，不含 DWM 不可见边框 `-3..1923`）；因 `TaskbarApp::render` 可能早于托盘协议线程创建 `Shell_TrayWnd`，窗口创建后再调用 `sync_new_tray_protocol_window` 补同步一次已发布的几何，避免协议窗口停留在默认 136×39。
  3. `Shell_NotifyIconGetRect` 对 GUID-only 查询（HWND=0、uID=0，Tailscale/walk）改为按匹配到的 GUID 条目的真实 `(owner_hwnd, id)` 查槽位与显示器回退，不再因 0/0 找不到槽位。
  4. Tailscale 图标兜底：`NotifyIconSettings` 读取原生 `IconSnapshot`（REG_BINARY，校验 PNG 签名 + IHDR + IEND，限制 ≤256 KiB），GUID 图标注册时 `hIcon=0` 优先使用原生快照，其次回退 exe 关联图标；GUID 图标即使收到 `NIF_ICON + hIcon=0` 也永不被置为空白帧（保留微信 HWND/UID 图标 0↔实句柄闪烁/空白行为）。
  5. 隐藏面板恢复按需紧凑尺寸：`tray_overflow_columns(count)=clamp(1,5)`，1 图标 74×74（外框约 80×77）、3 图标 154×74、5 图标 234×74、9 图标 234×114（5 列流式换行）；主窗口初始为最小 74×74，首次显示前在隐藏态 `SetWindowPos` 到真实尺寸；为继续避免可见态 resize 白框，拖拽离开任务栏自动打开 `^` 面板时按 `hidden_keys.len() + 1` 预留拖入格，图标落位后无需扩大窗口；槽位/落点/拖拽 DPI 推导统一改用 `monitor_scale`（不再用窗口尺寸反推，拖拽预占格时尺寸与当前数量不一致也不会偏移），`TrayOverflowApp::render` 去掉固定高度裁剪，内容按实际行数铺满。
- 验证：`cargo clippy --workspace --all-targets -- -D warnings` 0 告警；`cargo test --workspace` 全量通过；新增 ABM wire/payload 单测、PNG 快照校验单测、GUID 图标零句柄不空白单测与紧凑面板尺寸/定位单测；重建 0.2.0 安装包并在独立隐藏桌面测试机实测（隔离目录 + 隔离注册表 + 独立桌面）：1) ABM 探针 `AB_RET=1 EDGE=3 RC=0,1032,1920,1080`，隐藏 `Shell_TrayWnd` 窗口矩形同为 `0,1032,1920,1080` 且 vis=False；2) walk 风格 GUID fixture（先 gate 再 NIM_ADD）`ADD_G1/ADD_G2/VER/ICON/VIS` 全 True，GUID-only `Shell_NotifyIconGetRect` 均 `hr=0`；3) 隐藏面板 2 图标外框 120×77（紧凑），洋红 IconSnapshot 256 像素与绿色 HICON 256 像素均正常渲染；4) 9 图标回归外框 240×117、无白框、8.5s 橙色闪烁 20/30 帧、英文 tooltip 宽 93px 全通过；5) `--uninstall --components host` 退出码 0，12 文件/清单/空目录全部移除，残留进程 0、隔离注册表键 0。详见交付报告。

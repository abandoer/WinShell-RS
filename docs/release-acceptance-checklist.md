# 发布前单轮验收清单（2026-12-19 V2 版）

> 目标：用户在线时按本清单走完一轮即可决定是否发布。清单外项目不再作为本轮阻塞项；已实现功能与环境受限项见文末第 7 节与 `docs/00-execution-plan.md` 第 15 节。

## 0. 当前基线结论

- 代码状态：全 workspace `check --workspace --all-targets`、`build --workspace --all-targets`、`clippy --workspace --all-targets -- -D warnings`（1.100.1 GNU 官方 clippy 组件，0 警告）、`test --workspace --no-fail-fast` 已通过；全量测试 **179 passed + 1 ignored、0 failed**（日志 `target/v2-test3.log`、`target/v2-clippy-final.log`）。
- 发布口径（本次验收基线）：Windows 11 26H2（Build 26300.10253）、界面语言 zh-CN；主题支持 **深色默认 / 浅色 / 高对比度** 与 `WIN_SHELL_ACCENT` 全应用强调色联动（`WIN_SHELL_THEME`、`WIN_SHELL_SURFACE`）；缩放公式覆盖 100%/125%/150%/200%（实机切换仍受 96 DPI 环境限制）；双语/双屏验证机为 TEST-PC（隐藏桌面）。
- 最终冒烟结果（2026-12-19 22:35–22:38）：UAC 管理员任务管理器 IFEO 接管→重定向启动→恢复系统原版通过（`target/p1-admin-ifeo-log.txt`）；隐藏桌面 `fix-ui-hidden.ps1`、`recycle-hidden-test.ps1`（`leftover_recycle_entries=0 desktop_ini_kept=True`）、`p4-shell-drill.ps1`（`DRILL_RESULT=PASS`）通过；发布包 8 个 release exe 只读状态/路由冒烟通过；测试后无残留进程、无备份文件、无演练注册表键。整壳生产安装/恢复沿用 2026-12-18 实机通过记录（#75/#76），本轮 installer 仅风格 lint 修复，可由用户按第 4.2 节复跑一次。
- 本次发布包内容：`win-files.exe`、`win-taskmgr.exe`、`win-start.exe`、`win-shell-host.exe`、`win-shell-launcher.exe`、`win-shell-install.exe`、`win-shell-watchdog.exe`、`win-taskmgr-install.exe`，以及 `scripts\restore-shell.ps1|.cmd`、`scripts\restore-taskmgr.ps1|.cmd`。解压包保留仓库目录结构，恢复脚本按 `scripts\..\target\release\*.exe` 查找可执行文件。

## 1. 开始前准备（必做）

1. 保存并关闭正在编辑的文档/工程；确认有管理员账户可用，关闭无关远程桌面与录屏。
2. 确认当前没有残留的整壳/任务管理器接管（只读命令）：

```powershell
cd <repo>
.\target\release\win-taskmgr-install.exe status
.\target\release\win-shell-install.exe status
```

   预期：没有 `%LOCALAPPDATA%\win-shell-rs\taskmgr-ifeo-backup.txt` 与 `%LOCALAPPDATA%\win-shell-rs\shell-backup.txt`；`taskmgr.exe` 的 IFEO `Debugger` 未指向 `win-taskmgr.exe`；`HKCU\Software\Microsoft\Windows\CurrentVersion\Policies\System\Shell` 未被设置（或为本机原来的值）。

3. 记下应急恢复入口（测试整壳接管时可能短暂没有桌面）：
   - 优先：`Ctrl+Alt+Del` → 任务管理器 → 文件/运行新任务 → 勾选“以系统管理权限创建此任务” → 运行
     `pwsh -NoProfile -ExecutionPolicy Bypass -File "<repo>\scripts\restore-shell.ps1" -Apply`
   - 任务管理器接管恢复：运行 `scripts\restore-taskmgr.cmd`（自动请求 UAC；加 `-Launch` 可同时拉起系统 `taskmgr.exe`）。
   - 确认亮度当前为 **30%**（之前约定的保持值）；测试中改动亮度/音量后要还原到 30%。
4. 安装器在正式安装前会自动创建系统还原点（失败则中止不写文件）；如系统盘“系统保护”未启用或存在 `HKLM\SOFTWARE\Policies\Microsoft\Windows NT\SystemRestore\DisableSR=1` 策略，请先启用/解除后再测试；所有测试只使用仓库目录与 `%LOCALAPPDATA%\win-shell-rs\` 自有的数据文件，不删除用户文件。

## 2. 自动化回归（无需管理员，约 1–2 分钟）

```powershell
.\scripts\cargo.ps1 test --workspace --no-fail-fast
```

- 预期：`179 passed + 1 ignored`（性能基准 `benchmark_100k_directory` 被 ignore）、0 failed、0 warning。
- 本机 `clippy` 因工具链组件缺失无法运行（见第 7 节），不属于失败项。
- 可选隐藏桌面回归（不占用第一桌面，会创建 `WinSta0\win-shell-rs-test`）：
  - `pwsh -File target\recycle-hidden-test.ps1`（回收站 5600 项清空模态、已运行秒数、永久删除、还原）
  - `pwsh -File target\p4-shell-drill.ps1`（整壳隔离 HKCU 演练：安装/看门狗/恢复/清理；不写真实 HKLM）
  - 双屏机 TEST-PC：`target\b-dual-start.ps1`、`b-dual-flyouts.ps1`、`b-dual-monitor.ps1`、`b-pin-reorder.ps1`、`b-alt-tab.ps1`（日志应分别出现 `DUAL_START_OK=True`、`DUAL_FLYOUTS_OK=True`、`SPAN_COLORS_OK=True GEOMETRY_OK=True LAYOUT_OK=True`、`REG_OK=True RESTART_OK=True REG_FALLBACK_OK=True`、`ALT_TAB_OK=True`）。

## 3. 普通权限 GUI 单轮验收（核心功能）

逐项打开 `target\release\*.exe`（**不要**先安装 IFEO/Shell），按“预期”确认后勾选：

### 3.1 文件管理器 win-files

- [ ] 双击 `win-files.exe` 默认首页为“此电脑”，不是空白页；左侧树可展开盘符与文件夹，进退文件夹时左侧导航不上下抖动。
- [ ] 左侧点击文件夹进入、后退/前进/向上/刷新；鼠标侧键前进/后退；Ctrl+滚轮缩放文字/图标生效。
- [ ] 重命名 `F2`（含扩展名确认）、新建文件夹、删除到回收站（弹出确认模态）；`Shift+Delete` 永久删除（弹出确认模态）；复制/粘贴/剪切/粘贴/同目录粘贴生成“副本”。
- [ ] 打开“回收站”：大量条目加载有进度、显示不重名冲突、悬停列表只有一个文件名；清空回收站弹确认→**窗口中央模态**进度显示“已处理 done/total”与“已运行：N 秒”；取消不删除；确认后进度走完列表清空。永久删除、还原单项/批量同名冲突显示别名。
- [ ] 拖拽专项（本轮修改了 OLE 移动结果处理）：
  - 选中 2 个测试文件夹外的临时文件，拖到另一个文件夹窗口/桌面图标区，确认**只移动所选文件**，另一个未选文件保持原位置；
  - 拖到空白处/按 Esc 取消，源文件必须全部保持原位置（不得被删除）；
  - 跨窗口拖拽到资源管理器窗口目标文件夹，源位置只有被移动项消失；剪切后再取消同理；
  - 复制/移动一个文件夹到**它自身或其子文件夹**（含大小写不同的路径拼写）应报错“无法复制/移动”，不得生成递归副本。
- [ ] 任意不一致：记录步骤与截图到验收日志。
- [x] **26H2 样式二轮严格对齐（2026-12-20，V8，源码与隐藏桌面截图复核）**：默认窗口 1270×782（截图 1286×790 与原生一致）；深色实色主文字 #FFFFFF；标题页签/侧栏 `Segoe UI Variable`；Fluent 图标 + 分层双色 SVG 命令/状态图标；侧栏此电脑默认折叠、新增网络/Linux chevron 行（Linux 使用 Shell CLSID Tux 图标）、移除库/OneDrive/回收站入口；命令栏三项分隔线 x=103/396/579 与原生一致；状态栏分隔线 x=79、激活视图按钮背景 #4D4D4D/黑色线；列头 caret/行偏移/此电脑磁贴复核。证据 `target/style-audit/current-solid-v8g.png`、`current-thispc-v8g.png` vs `native-clean.png`、`native-thispc-clean.png`；`cargo test --workspace --no-fail-fast` **180 passed + 1 ignored、0 failed**；`cargo clippy --workspace --all-targets -- -D warnings` 0 警告。仍存非控件差异：地址/搜索框壁纸透明渐变未模拟、隐藏桌面 ClearType 彩边及 CJK 标签 1–2px 栅格宽度。

### 3.2 任务管理器 win-taskmgr

- [ ] 打开 `win-taskmgr.exe`，进程页实时刷新、CPU/内存列有值；切换性能页（CPU/内存/磁盘/网络/GPU，有 60 秒曲线与指标）、应用历史、启动应用（来源不能只有 1–2 项，应覆盖注册表 Run/启动文件夹/商店启动任务）、用户、详细信息、服务、设置 8 页。
- [ ] 右键/结束任务：普通进程弹确认并结束；关键系统进程（`csrss.exe` 等）不允许结束并有提示；`Ctrl+Shift+Esc`（未安装 IFEO 时由系统任务管理器响应，已安装时由 win-taskmgr 响应）。
- [ ] 非管理员查看 HKLM 启动项禁用/服务控制时出现中文“拒绝访问/需要管理员”提示，不崩溃。

### 3.3 开始菜单 win-start

- [ ] 运行 `win-start.exe`（或 `--tray --stay-open`），主页搜索/固定磁贴/推荐/全部应用字母分组/键盘上下与 Enter 启动（记事本/计算器）、右键固定与取消固定、磁贴拖拽排序。
- [ ] 底部用户头像打开账户菜单、电源菜单；设置 `WIN_START_POWER_DRY_RUN=1` 时点击睡眠/关机/重启只记日志不真执行（日志见 `WIN_START_POWER_LOG`）；锁定可实机点一次并解锁返回。
- [ ] Win 键托盘模式可切换显示/隐藏，Esc/点击外部关闭。

### 3.4 Shell 宿主 win-shell-host（可先在隐藏桌面跑既有脚本，再在真实桌面 `--dry-run-open` 观察）

```powershell
.\target\release\win-shell-host.exe --dry-run-open
```

- [ ] 桌面真实壁纸、此电脑/回收站系统图标、文件拖拽/框选/整组拖拽/重命名/删除到回收站/新建文件夹/右键菜单（含显示更多选项→排序方式）。
- [ ] 任务栏居中项：开始、搜索、任务视图、固定文件夹/Edge；点击开始/搜索分别拉起或切换 `win-start`；固定项右键/拖拽重排、`Win+1..9` 与顺序一致。
- [ ] 悬停任务栏应用出现缩略图预览；同应用多窗口出现多行标题，点击切换；移入弹层不自动消失。
- [ ] 托盘时钟/输入法/音量/电池；快速设置面板：亮度滑杆（测完恢复到 30%）、音量滑杆/静音、Wi-Fi/蓝牙设备列表与勿扰开关（先设置 `WIN_SHELL_QUICK_DRY_RUN=1` 做 dry-run，再按第 5 节做真实开关）、完整月历上下月/今天/点选日期。
- [ ] 任务视图（按钮与 `Win+Tab`）卡片网格、点击激活、Esc 关闭；`Win+D` 显示桌面/恢复、`Win+R` 打开运行对话框、`Alt+Tab` 切换应用；Alt+Tab 退出后不吞键。
- [ ] 多屏（TEST-PC 双屏）：两屏各有桌面和任务栏；分别从副屏/主屏点开始、快速设置、任务视图，均出现在被点击屏幕的对应位置（双屏自动脚本日志已覆盖，可人工再看一眼）。
- [x] 真实桌面材质（2026-12-19 复核）：当前会话 `probe` 报 `composition_enabled=true / remote_session=false / virtual_display=false / mode=Translucent / backdrop=Mica / mica_supported=true`；正常桌面 2560×1440 截屏核对 `win-files` 深色 Mica Alt（`target/normal-files-dark-mica.png`）、`win-taskmgr` 深色 Mica（`target/normal-taskmgr-dark-mica.png`）、`win-files` 浅色 + `#FF8800` 强调色 Mica（`target/normal-files-light-mica.png`）均正常透出壁纸着色。任务栏 Desktop Acrylic 与开始菜单 Acrylic 可按第 5 节目视复核。

## 4. 管理员 / 提权集成验收（按顺序做，风险已列出）

> 以下步骤涉及 HKLM 注册表，请确认第 1 节应急恢复路径可用。每一步失败时先恢复再重试。

### 4.1 任务管理器按用户 App Paths 接管（0.3.7，普通终端即可；清理旧版全机 IFEO 时需管理员）

1. 只读检查：`.\target\release\win-taskmgr-install.exe status`。
2. 安装：`.\target\release\win-taskmgr-install.exe install`
   - 预期：输出“已保存原状态备份 …”“已设置按用户 App Paths = …\win-taskmgr-launcher.exe”；`%LOCALAPPDATA%\win-shell-rs\taskmgr-ifeo-backup.txt` 为 V2 三行格式；`HKLM\...\IFEO\taskmgr.exe\Debugger` 不存在（旧版 WinShell 占用会被清理，第三方调试器不动）；ShellExecute / 开始菜单 / 运行打开 `taskmgr.exe` 启动 `win-shell.exe taskmgr`；在 WinShell 外壳运行时，直接 CreateProcess 由 Host 会话守卫接管，`Ctrl+Shift+Esc` 由 `win-start` 全局钩子接管；其他 Windows 账户不受影响。
   - **重复安装保护**：保持已安装状态再运行一次 `win-taskmgr-install.exe install`，预期拒绝并提示“备份文件已存在…”，**不得**修改备份文件或 `App Paths` 值（原始系统状态不能丢）。
3. 恢复：在终端运行 `pwsh -ExecutionPolicy Bypass -File scripts\restore-taskmgr.ps1 -Launch`（自动请求 UAC），或已有管理员终端运行 `scripts\restore-taskmgr.cmd -Launch`；预期：恢复原 `App Paths`（原本不存在则删除值并清理空键）、删除 `win-taskmgr-launcher.exe` 与备份文件、打开系统原版任务管理器；旧版两行 `debugger_existed` 备份仍按旧版 IFEO 原样恢复；再次 `status` 显示无备份、未指向 `win-taskmgr-launcher`。
4. 若步骤 2 失败：不要手动删备份先运行恢复脚本；若备份缺失或损坏，新版 `uninstall` 会拒绝自动删除第三方 `App Paths`/`Debugger` 并保留备份（单测已覆盖）。

### 4.2 整壳设置（文件夹路由 + Shell + IFEO）

1. 只读计划：`.\target\release\win-shell-install.exe plan`（如支持 `warning` 会提示缺少 exe）。预期列出 10 个注册表目标且不写任何文件。
2. 关闭 `win-shell-host`/`win-start`，在**管理员终端**运行：
   `.\target\release\win-shell-install.exe install --confirm-production --exe-dir <repo>\target\release`
   - 预期：创建 `%LOCALAPPDATA%\win-shell-rs\shell-backup.txt` 并写入 10 项；运行 `explorer.exe C:\Windows` 由 `win-files.exe` 打开；无参数 `explorer.exe` 由登录/外壳路由启动 `win-shell-host.exe`（当前交互桌面可先手动运行）。
   - **重复安装保护**：再次运行同样命令，预期立即拒绝（备份已存在），不改注册表、不覆盖备份（单测与实现均已加固）。
3. 恢复：`.\scripts\restore-shell.ps1 -Apply`（自动请求 UAC；或管理员终端加 `-NoElevate`）。预期：恢复 10 项原值、清理新建空键与备份文件；`explorer.exe` 回到系统原版；`status` 无备份。
4. **默认不要重复真实注销/重启登录 Shell 测试**：此前已通过（`target\p4-real-logon.log` `P4_REAL_LOGON_RESULT=PASS`）。如确需复测，先准备好第 1 节 Ctrl+Alt+Del 应急命令，并接受可能短暂无桌面。
5. 看门狗：此前管理员 UAC 下 `already_running`/`launched` 两分支已通过；常规验收只需跑一次只读/演练（`target\p4-watchdog-production-test.ps1`）确认逻辑未回归。看门狗恢复需管理员 token 且显式 `--confirm-production-restore`，不随宿主自动拉起。

## 5. 真实设备 / 系统变更项（仅在用户接受风险时做）

- [x] **DWM 材质实机**：真实物理显示器交互桌面（非远程/虚拟显示栈）启动 `win-shell-host.exe --dry-run-open`、`win-files.exe`、`win-taskmgr.exe`、`win-start.exe --tray`，观察 Mica/Mica Alt/Acrylic 着色与中性色；记录截图。若设备仍为虚拟显示栈，原生 Explorer 同样降级，注明即可。**已核对（2026-12-19，DESKTOP 2560×1440 正常桌面与 TEST-PC 正常桌面）**：`probe` 报 Mica 可用；`target/normal-files-dark-mica.png`、`normal-taskmgr-dark-mica.png`、`normal-files-light-mica.png` 实拍通过；整壳任务栏 Desktop Acrylic、开始菜单 Acrylic 目视正常。
- [x] **Wi-Fi / 蓝牙真实切换**：优先用有线网络并连接好蓝牙键鼠时测试；先关蓝牙→再开→恢复；最后关 Wi-Fi→立即开→恢复（若通过 Wi-Fi 远程连接，**不要执行** Wi-Fi 关闭，留作未测项）。预期 UI 状态与系统设置一致，失败时回读真实状态不假装成功。**已实测（2026-12-19，TEST-PC 普通模式，带自动恢复保护）**：蓝牙 Off→On、Wi-Fi Off→On 均与 WinRT 回读一致，详见第 7 节。
- [ ] **亮度**：快速设置亮度滑杆 30% → 60% → 30%，确认屏幕变化且最后恢复到 30%。
- [ ] **电源**：先 dry-run 四项通过；然后实机点击“锁定”并解锁；保存所有工作后，按需测试睡眠→唤醒、重启、关机（各一次；关机/重启会中断会话，此项可留到最后或发布后验证）。预期：动作立即生效，无错误弹窗。
- [ ] **Hyper-V / CI**（可选，不阻塞发布）：有 Windows ISO 时以管理员跑 `scripts\vm\create-baseline-vm.ps1` 建基线 VM/快照；把仓库推到 GitHub 触发 `.github/workflows/ci.yml`，确认 `clippy -D warnings`/test/build 在 windows-latest 通过。

## 6. 本轮修复专项核对（已由单测覆盖，人工至少走 1 遍 4.1/4.2）

- [ ] `win-taskmgr-install`：重复安装拒绝且不覆盖备份；损坏备份/缺失备份遇到第三方 App Paths/Debugger 时拒绝删除并保留备份；安装失败回滚清理刚生成的备份与 launcher；旧版两行 `debugger_existed` 备份按 IFEO 恢复、V2 三行备份按 App Paths 恢复（自动化测试 7 项通过）。
- [ ] `win-shell-setup::save_snapshot`：已存在备份时 `create_new` 拒绝覆盖（单测 `save_snapshot_refuses_to_overwrite_existing_file`）。
- [ ] `win-files` OLE 拖拽：`DROPEFFECT_NONE` 分支不再删除任何源路径；只有 `DROPEFFECT_MOVE` 才清理仍存在的源项；取消拖拽保留全部文件（人工按 3.1 拖拽专项验证）。
- [ ] `win-fs` 复制/移动：目标位于源目录自身/后代（含大小写变体）统一返回错误 87，不允许递归自复制；覆盖已存在目标文件改为 `rename` 原子替换，失败不删除原目标（单测 `copy_and_move_into_case_variant_descendant_are_rejected` 通过）。
- [ ] `restore-shell.ps1`/`restore-taskmgr.ps1`：提权子进程为空时返回失败而非误报成功；`-Launch` 使用 `%SystemRoot%\System32\taskmgr.exe` 绝对路径拉起系统任务管理器。
- [ ] `win-shell-install`：相对 `--exe-dir` 会转换为绝对路径；exe 存在性检查改为 `is_file()`。

## 7. V2 完成项与剩余环境受限项

V2 已完成并经本地验证（不再作为缺口）：
- 浅色 / 高对比度主题：`ShellTheme` + `WIN_SHELL_THEME=light|dark|highcontrast`，四应用全部颜色改走 `themed_rgb/themed_rgba`，原生标题栏 `DWMWA_USE_IMMERSIVE_DARK_MODE` 同步，隐藏桌面逐应用截图核对通过（`theme-light-*`、`theme-hc-*`、`theme-dark-*`）。
- 全应用自定义强调色联动：`WIN_SHELL_ACCENT` / 系统 `DWM\AccentColor` 驱动选中高亮、开关、滑块、头像、焦点边框；隐藏桌面 `#FF8800` 截图核对通过。
- 看门狗自动拉起：生产备份存在或 `WIN_SHELL_AUTO_WATCHDOG=1` 时宿主自动启动 watchdog，`WIN_SHELL_NO_WATCHDOG=1` / 普通 `--dry-run-open` 不启动；隐藏桌面 `v2-auto-watchdog.log` 实测通过。
- clippy：官方 1.100.1 GNU clippy 组件安装完成，`cargo clippy --workspace --all-targets -- -D warnings` 0 警告（`target/v2-clippy-final.log`）。
- 125%/150%/200% 缩放公式与 Win10 Build 19045 材质回退：已补单测（DPI 150%/200%、`win10`）。

仍受当前环境限制（需实体设备/远程设施，按发布说明如实告知）：
| 项 | 现状 | 处理建议 |
|---|---|---|
| ~~真实物理桌面 DWM Mica 材质~~ | **已复核通过（2026-12-19）**：当前正常桌面 `probe` 材质可用，`win-files` 深色 Mica Alt、`win-taskmgr` 深色 Mica、`win-files` 浅色 + `#FF8800` 强调色实拍见 `target/normal-*-mica.png` | 仅任务栏 Desktop Acrylic / 开始菜单 Acrylic 可按需再目视确认 |
| 真实 Wi-Fi/蓝牙开关 | **已实测通过（2026-12-19，TEST-PC 普通非演练模式）**：蓝牙关闭 `on=false`/状态 Off、再开恢复 On；Wi-Fi 关闭后 2 秒内 `WLAN 2\|WiFi\|On→Off`，toast“Wi-Fi已关闭”（无演练字样），脚本自动恢复 On 且网关可达。证据 `target/z-quick-real.log`、`z-wifi-toggle-result.log`、`z-quick-real-bt-off2.png`、`z-quick-real-wifi-off.png`、`z-quick-real-wifi-restored.png` | 已完成；演练模式仍可用 `WIN_SHELL_QUICK_DRY_RUN=1` 复核 |
| 真实睡眠/关机/重启 | 会中断当前会话；TEST-PC 无自动登录保障；dry-run 与提权错误路径已验证 | 发布前由用户在本机手动目视一次（或发布后验证） |
| 125% / 150% / 200% 实机视觉对照 | **已实测通过（2026-12-19，TEST-PC 双 1920×1080 切换 `rel=0/1/2/3`）**：修复辅助窗口按标题识别 + `show:false` 初始隐藏、快速设置响应式高度与跨屏 resize、`task_view_size` 钳制、应用初始窗口按逻辑工作区收缩居中；125%/150%/200% 下 host 启动隐藏、快速设置、任务视图、开始菜单、win-files、win-taskmgr 均截图核对无裁切/清晰。证据 `target/z-dpi-150-v4-quick.png`、`z-dpi-150-v4-taskview.png`、`z-dpi-200-v4-quick.png`、`z-dpi-200-v4-taskview.png`、`z-dpi-200-v4-start.png`、`z-dpi-200-v5-files.png`、`z-dpi-200-v5-taskmgr2.png` | 已完成；测试后已还原 100% |
| Windows 10 22H2 视觉对照 | 无 Win10 镜像；Build < 22000 回退逻辑有单测 | 在 Win10 VM/实机复核 |
| Hyper-V 基线 VM | 需管理员、虚拟交换机、80GB VHD；D 盘仅有 Win11 ISO | 用户提供 Win10 ISO 并以管理员运行 `scripts\vm\create-baseline-vm.ps1` |
| GitHub Actions 远程实跑 | 工作区非 git 无远程；`.github/workflows/ci.yml` 已配 clippy -D warnings/test/build | 推到 GitHub 后确认一次 |

## 8. 通过标准与发布动作

满足以下全部条件即可发布：
- 第 2 节全量测试 `207 passed + 1 ignored / 0 failed`（含安装器 27 项），clippy 0 源码警告；
- 第 3 节核心 GUI 勾选项全部通过，无崩溃/卡死/误删文件；
- 第 4 节管理员集成（任务管理器 IFEO、整壳安装/恢复）全部通过且恢复后无备份文件、无 `Debugger`/Shell 残留、系统 Explorer 与任务管理器正常；
- 收尾检查：无残留 `win-shell-*.exe`/`win-taskmgr*.exe`/`win-files.exe`/`win-start.exe` 测试进程；`HKCU\Software\win-shell-rs-drill` 不存在；亮度 30%；关闭测试用的 `WIN_START_POWER_DRY_RUN`/`WIN_SHELL_QUICK_DRY_RUN` 等环境变量。

发布打包：使用 `target\final-release\` 中的最终 release 可执行文件、脚本、许可证与文档（校验值见 `target\final-release\SHA256SUMS.txt`）；压缩包为 `target\final-release-win-shell-rs.zip`。如发布到 GitHub，保留根目录 `LICENSE` 及 `docs/research-notes.md` 的“仅参考思路、不复制代码/资源”声明。

## 9. 可选组件安装器验收（2026-12-20；2026-12-21 增加卸载、安装前还原点、Fluent 界面重绘、原创图标与鼠标移动闪烁修复）

- 最终产物：`dist\WinShell-Installer.exe`（**98,220,714 字节**，SHA-256 `97E0012FDE614003E1AEA4341A8CD5F46F6102DB86EB49EA9A573E2643078034`），`--list` 显示 12/12 payload 已嵌入；`scripts\build-installer.ps1` 可重建；下载地址 `<已移除的下载链接>`；TEST-PC 桌面与 `<test-root>\WinShell-Installer.exe` 已部署同一版本。
- 界面（2026-12-21 Fluent 2 重绘）：自绘浅色中性背景 + 白色圆角卡片 + `#0F6CBD` 强调色 + Segoe UI Variable 字体族 + 圆角勾选框/开关/渐变主按钮/底部状态卡片与进度条；嵌入无边框 EDIT；Per-Monitor V2 高 DPI（`scale_from_dpi` + `WM_DPICHANGED`）；鼠标命中/悬停/按下/焦点环与 Tab / Shift+Tab / Space / Enter / Esc 键盘导航；旧自动化控件 ID（含 1010/1011、1101–1105、1201/1202、1300、1401–1405）由屏幕外原生控件保持兼容。
- 原创图标：`apps\win-installer\assets\winshell-installer.ico`（九尺寸 76,512 字节）、`winshell-installer-256.png`、`winshell-installer-preview.png`，源脚本 `scripts\make-installer-icon.py`；图案为蓝色圆角底板 + 三片错位白色半透明面板 + 暖橙四角星，规避系统/第三方品牌轮廓；已嵌入 exe 并显示于窗口标题栏/任务栏，界面头部为同源 GDI+ 矢量。
- 默认行为：GUI 默认目录 `%LOCALAPPDATA%\Programs\WinShell-RS`、只勾选 `files`、桌面/开始菜单快捷方式默认勾选；未勾选组件不复制、不建快捷方式；“卸载所选组件”按钮与 CLI `--uninstall [--components <csv|all>] [--dir <目录>]` 保持可用。
- 安装前还原点：默认强制创建（UAC 提权辅助进程 + PowerShell/WMI `CreateRestorePoint` + `Get-ComputerRestorePoint` 回读；临时设 `SystemRestorePointCreationFrequency=0` 并恢复原值）；取消 UAC、策略 `DisableSR=1`、系统保护关闭、WMI 失败均中止安装且不写文件；`DisableSR=1` 在提权前直接检测并提示；自动化测试可用 `WINSHELL_INSTALLER_TEST_SKIP_RESTORE_POINT=1`（生产默认不设）。
- 卸载安全：安装写入 `.winshell-install-manifest.tsv`（头 + 组件 + 文件 SHA-256/大小 + 快捷方式目标），加载严格校验；仅删清单记录且哈希/大小/快捷方式目标匹配的项；被修改文件与改指向快捷方式保留并报告；跳过链接；最后组件卸载后删清单，空目录非递归删除；无清单/损坏清单/未安装组件 fail-closed。
- 自动化证据（2026-12-21 Fluent 新版）：全 workspace **211 passed + 1 ignored / 0 failed**（`target/fluent-workspace-test.log`）；安装器单测 **31 passed**（`target/fluent-installer-test.log`，含 DPI 映射、常见窗口尺寸布局不重叠、命中测试、EDIT 缩放矩形 4 项新单测）；workspace clippy 0 源码警告（`target/fluent-workspace-clippy.log`）；本机（DESKTOP）隐藏桌面 GUI（debug/release）通过（`target/fluent-release-gui.log`、`target/fluent-release-interaction.log`，截图 `target/fluent-release-initial.png`、`target/fluent-release-done.png`、`target/fluent-proof-release/` 含悬停/安装/卸载/键盘焦点/提取图标）；TEST-PC 最终版 CLI 与隐藏桌面 GUI 通过（`<test-root>\verification\installer-uninstall-cli-test.log`、`installer-uninstall-gui-test.log`，截图 `verification\shots\installer-zha-uninstall-initial.png`、`installer-zha-uninstall-done.png`，`UNINSTALL_CLI_ZHA_RESULT=PASS`；CLI 脚本 size/hash 断言已同步新版）。历史旧版基线（27/207 passed、98,068,415 字节）已作废。
- **未完成验证/环境限制**：TEST-PC 真实 UAC 可完成提权并进入 WMI（说明 UAC/辅助进程链路通），但 `HKLM\SOFTWARE\Policies\Microsoft\Windows NT\SystemRestore\DisableSR=1` 导致 `CreateRestorePoint` 异常 `HRESULT=0x80131501`；安装器现已在提权前 0 秒中止并给出中文原因，无文件写入。DESKTOP 系统保护配置看似启用但无人点 UAC，等待 180 秒超时会安全清理，真实还原点**成功创建**的完整路径尚未实机验证；需在启用系统保护且可点 UAC 的机器（例如解除 TEST-PC 该策略后）补一次成功路径验证。
- 事故记录：旧版 TEST-PC CLI 测试脚本因 `$Root`/`$root` 大小写覆盖误删用户 `Start Menu\Programs`，已从 `Default` 模板恢复系统默认项，按 Python 3.13 安装重建其快捷方式组，并按桌面快捷方式/安装目录补回本机已安装应用的开始菜单入口（豆包/Cline/Trae CN/UU远程/Cursor）；`ProgramData` 全用户入口与 `Startup` 未受损；其余自定义快捷方式/排序无法恢复（无历史/卷影副本）。测试脚本已修正为 `$TestRoot`/`$scRoot` 并增加安全根目录白名单。
- 渲染/闪烁修复（2026-12-21）：`ui::paint` 离屏双缓冲 + `FrameCache` 静态层缓存 + `Fonts` 字体缓存；鼠标跟踪只在首次 `WM_MOUSEMOVE` 注册 `TrackMouseEvent(TME_LEAVE)`，`WM_MOUSELEAVE`/`WM_LBUTTONUP`/EDIT 焦点变化按需失效，不再每次 `EN_CHANGE` 整窗重绘。release 实测单帧 `WM_PAINT` 11.57ms（原 26.48ms）、完整重绘周期 60.61ms（原 128.93ms），GDI 对象无泄漏（77→73）；`target/installer-flicker-stress-test.ps1` 在 DESKTOP `FLICKER_STRESS_RESULT=PASS`，TEST-PC 实测 41.37–70.12/182.95–298.97ms（旧 i3 + 虚拟显示，随负载波动，功能/稳定性/GDI 全部通过，按参数化 100/350ms 预算完整通过），`installer-fluent-interaction-test.ps1` / `installer-uninstall-gui-test.ps1` 对 release 回归 PASS；真实桌面鼠标移动目视待最终确认（隐藏桌面无法保持 hover）。
- TEST-PC 交付现场：桌面与 `<test-root>\WinShell-Installer.exe` 为最新版（98,220,714 字节 / `97E0012F...`，校验一致），`<test-root>\README-安装说明.txt` 与 `verification\` 日志/截图/脚本已同步；无预装组件、无残留进程/测试目录/快捷方式，用户启用系统保护后双击安装器按需勾选即可安装或卸载。
- 范围：安装器不修改默认 Shell、文件关联或注册表接管项；`tools`/`host` 的 Shell 接管/恢复仍需按独立流程运行，不在安装器内自动接管。

## 10. 任务栏托盘点击、任务栏缩回与多屏修复验收（2026-12-21 晚）

- **托盘单击/双击/右键（任务栏可见区）**：本机隐藏桌面 `verification\hidden-tray-test.ps1` 通过——单击发送 `WM_LBUTTONDOWN→WM_LBUTTONUP→NIN_SELECT` 并打开应用；双击发送上述单击序列后接 `WM_LBUTTONDBLCLK→WM_LBUTTONUP→NIN_SELECT`；右键发送 `WM_RBUTTONDOWN→WM_RBUTTONUP→WM_CONTEXTMENU` 弹出应用菜单，点击“退出”应用退出（`verification\hidden-tray-test.log`）。
- **托盘单击/双击/右键（`^` 溢出区）**：`verification\hidden-overflow-test.ps1` 通过——图标默认在隐藏区（任务栏无该图标），点击 `^` 打开 `WinShellTrayOverflow` 并渲染图标；单击打开应用且弹层在系统双击间隔+60ms 后自动隐藏；双击两组完整序列并立即隐藏；右键菜单可见并可退出（`verification\hidden-overflow-test.log`）。
- **任务栏运行窗口按钮再次点击缩回**：`verification\hidden-taskbar-toggle-test.ps1` 通过——`False→True→False`（置前→最小化→还原），`RESULT_TASKBAR_TOGGLE=True`（`verification\hidden-taskbar-toggle-test.log`）。
- **多屏第二屏与点击桌面置底**：本机单屏隐藏桌面确认任务栏 topmost、桌面已去 topmost 并钉底；真实双屏（TEST-PC）需用户空闲时复测：第二屏出现任务栏、第二屏应用窗口可见、点击桌面不再盖住前台应用（代码见 `crates\win-sysinfo\src\shell_windows.rs`，待实机勾选）。
- **自动化**：`cargo test -p win-sysinfo tray_icons` 9 passed、`cargo test -p win-shell-host` 15 passed、两 crate `clippy --all-targets -- -D warnings` 0 警告；全 workspace `cargo test --workspace --no-fail-fast` **231 passed + 1 ignored、0 failed**（`target\tray-fix-workspace-test.log`）。本机 `scripts\build-installer.ps1` 重建的最新 `dist\WinShell-Installer.exe` 为 **98,627,943 字节** / SHA-256 `D23F9AEBE4E612298ACE701DE4E42BF7445ACEF8F53180F7054AB6FDA4E0B57E`（12/12 payload；仅本机，未部署远端；第 9 节旧哈希为历史版本）。
- **人工快速核对**：真实桌面（空闲时）启动 `win-shell-host.exe`，依次单击/双击/右键任务栏可见区与 `^` 内任一带托盘图标的应用（如微信），确认单击打开主窗口、双击同样可见、右键菜单含“退出”等且可点击；再打开记事本点击任务栏按钮两次确认最小化/还原；双屏机确认第二屏任务栏与窗口可见。
## 11. 2026-12-21 最终修复批次验收（开始菜单 / 任务栏 / 回收站 / 黑屏与卸载 / 安装器对齐）

- **开始菜单（win-start + shell_host）**：窗口 640×720（`START_MENU_LOGICAL_H=680→720`），首页移除调试底栏，胶囊搜索框、6 列固定磁贴、完整标签、点击应用后收起；`library.rs` 默认固定项只取系统内置 curated（上限 18），`start-pinned.txt` 升级 v2，旧版自动补全列表迁移前备份 `start-pinned.legacy.txt`，含自定义项时保留并升级，不再把未固定应用按字母固定；`WH_MOUSE_LL` 钩子检测 Start 外部点击并用 `ShowWindowAsync(SW_HIDE)` 非阻塞隐藏，350ms 防重开 grace 避免点击开始按钮后立刻重开；开始按钮右键弹出原生 Win+X 菜单（`winx_menu.rs`，现代入口 + 关机/注销子菜单 + 管理工具）。
- **任务栏动画与预览框**：`window_anim.rs` 用独立顶层分层窗口（`WS_EX_LAYERED|TOOLWINDOW|NOACTIVATE|TOPMOST` + `UpdateLayeredWindow`）抓屏快照后从被点击按钮位置收缩（最小化 150ms）/展开（还原 175ms），无快照时回退真实 `ShowWindow`；按钮矩形来自 `ClientToScreen` 的 40×40 逻辑按钮；预览框支持鼠标上移停留（`popup_hovered`），右上角 × 按钮调用 `close_shell_window` 发送 `WM_CLOSE` 并立即隐藏预览。
- **回收站（win-fs + host）**：桌面右键清空现改用独立置顶主题化 GPUI 工具窗口 `WinShellRecycleConfirm`（深/浅主题表面 + 主题文字；空回收站菜单项 grayed/disabled，不再使用旧的 `MessageBoxW`）；桌面图标按 `SIID_RECYCLER`/`SIID_RECYCLERFULL` 空/满状态轮询更新；`empty_recycle_bin_with_progress` 并行删除 `$I/$R`、失败重试（25/75ms）、最多两轮清理复扫，最终以全新扫描复核目录与剩余项，仍有残留或线程 panic 时返回错误码而**不误报成功**，成功后 `SHChangeNotify(SHCNE_UPDATEDIR)` 通知 Explorer 刷新。单测 `recycle_empty_structured_sid_dir_and_locked_payload_never_false_success` 覆盖 SID 子目录结构及独占锁文件不得假成功；真实环境 39,340 项回收站验证 `before=Some(39340) result=Ok(()) total=39340 done=39340 failed=0 after=Some(0) empty=true`。
- **黑屏循环与卸载 0xc0000142**：根因（TEST-PC 日志/事件）：注册表 Shell 指向 host，安装器先起 host 再结束 Explorer，Winlogon 重启 `userinit` 启动第二个 host，因 `Local\WinShellRS.Host` 互斥量立即退出，Winlogon 判定 Shell 退出并反复重启导致整屏黑屏/延迟恢复；旧卸载先删文件时 host 仍自动拉起 watchdog 导致 loader 0xc0000142。修复：`parent_process_name()`（Toolhelp32）；`win-shell-host` 互斥失败先做 10×50ms 宽限重试，仍失败时由 `should_wait_as_shell_placeholder(parent)` 判定：父进程为 `userinit.exe` **或 `None`（userinit 启动 Shell 后立即退出，父 PID 常已不在进程快照中）** 时作为占位 Shell 每 400ms 等待接管；父进程仍为 explorer/终端/watchdog 等时手动第二实例立即退出；`win-shell-watchdog` 增加进程镜像名校验、`active_shell_host_pid()` 与 `wait_for_replacement_host`，生产模式发现替代 host 时 `reattach` 且不计崩溃；卸载顺序：`uninstall_selected` 在有 Shell 恢复动作时只先调用 `force_stop_ui_processes` 停止 launcher/UI 进程解锁文件，保留 host/watchdog；提权 `helper_restore` 先恢复 services → 计划任务/任务管理器 → Shell 注册表，**全部成功后才调用 `force_stop_shell_processes` 停止 watchdog→host→launcher→UI** 并返回，停进程失败会在错误文案中明确“已恢复哪些/尚未修改哪些”；UAC 取消或恢复失败时 WinShell host 仍存活，不会先杀 Shell；无 Shell 恢复动作的普通卸载仍在 UAC 前 `force_stop_shell_processes` 停全部；只停止安装目录内进程。
- **安装器布局对齐**：`apps/win-installer/src/ui.rs` 安装位置卡片 `dir_field.y = dir_card.y + 36`、高 34、距卡片底 12px，`browse_btn` 与输入框完全同 y/高；`assert_layout_fits` 新增字段间距/卡片边距/浏览按钮同行断言；隐藏桌面 release 截图 `target/installer-final-align-check2.png` 核对输入框与“浏览…”已对齐。
- **最终复核（含追加修复 P1–P7）**：`cargo test --workspace` **244 passed + 1 ignored / 0 failed**（`target\workspace-test-final4.log`），`cargo clippy --workspace --all-targets -- -D warnings` 通过（`target\clippy-final2.log`）；`scripts\build-installer.ps1` 重建 `dist\WinShell-Installer.exe` **98,736,831 字节** / SHA-256 `9E713A086281AE42672EC6774BB15D3F171DDB1F1073CB98BD1C420513C7C788`（12/12 payload，替代 §9 及旧批次哈希）。追加修复：① host 占位父进程退出竞态与纯函数单测 `second_host_waits_for_shell_handoff_after_userinit_exits`；② 卸载/helper 恢复顺序（见上）；③ Win+X“运行”改走 `rundll32.exe shell32.dll,#61`；④ 任务栏固定应用/“新窗口”改后台 `open_path`；⑤ `start-pinned.txt` 旧自动固定列表迁移支持旧自动补全算法精确匹配/超过 18 项已安装项（单测 `legacy_auto_fill_with_third_party_entries_migrates`）；⑥ 还原动画用 `WPF_RESTORETOMAXIMIZED` 处理“最大化后最小化”窗口；⑦ 仅左键外部点击记录 `LAST_OUTSIDE_DISMISS_MS`，右键外部点击不再吞掉紧接的开始按钮点击。回收站最终复跑 cargo test 后出现 4,830 项构建临时文件，正常桌面用户上下文 WMI probe 验证 `before=Some(4830) result=Ok(()) total=4830 done=4830 failed=0 after=Some(0) empty=true`，`Shell.Application` 再次核对 `RECYCLE_COUNT_FINAL=0`。

## 12. 2026-12-21 预览框收尾与黑屏崩溃根因修复批次

- **任务栏悬停预览框**：悬停任务栏应用出现预览框；鼠标可上移进入预览框并停留（离开任务栏 400ms 旅行宽限、离开预览 250ms 宽限）；预览框右上角有「结束应用」与「×」：× 发送 `WM_CLOSE` 关闭目标窗口，结束应用调用 `end_task_for_window` 结束该任务栏应用进程（拒绝系统/WinShell/UWP 受保护映像，失败回退关闭窗口），两者都会收起预览。release 隐藏桌面验证 `verification\hidden-preview-release-test.log` 输出 `RESULT_PREVIEW_HOVER_CLOSE_END=True`。
- **黑屏/卡死根因修复**：根因为 host 在 GPUI 输入回调内同步调用原生 `MessageBoxW`（桌面右键清空回收站确认），模态消息循环重入 GPUI 窗口过程导致 `AppCell::borrow_mut` 借用 panic/abort（`0x40000015`，崩溃转储 `win-shell-host.exe.{14420,19580}.dmp`），宿主退出后桌面全黑直到 Windows 自动重启 Shell。修复：清空回收站确认改为 `cx.spawn` + `background_spawn` 异步；同类 `TrackPopupMenuEx` 模态菜单全部移到后台线程并用本线程创建的 1×1 透明 `PopupMenuOwner` 隐藏窗口作为 owner（任务栏固定应用菜单、Win+X 菜单、win-files「显示更多选项」Shell 扩展菜单），不再阻塞/重入 GPUI；`recycle_dialog.is_some()` 防重复弹窗。
- **自动化回归**：`verification\hidden-blackfix-test.ps1`（debug 与 release host 均通过，日志 `verification\hidden-blackfix-test.log`、`verification\hidden-blackfix-release-test.log`）——确认框打开期间合成鼠标移动宿主存活、点「否」取消保留夹具、点「是」清空夹具且保留 `desktop.ini`、右键开始按钮 Win+X 菜单出现且 Esc 关闭 `selected=None`、右键固定应用菜单出现且 Esc 关闭 `pinned-menu closed cancelled=true`，宿主全程不崩溃；结果 `RESULT_BLACKFIX_RECYCLE_CANCEL_CONFIRM=True WINX_TRUE=True PINNED_MENU=True`。
- **最终复核**：`cargo test --workspace` **249 passed + 1 ignored / 0 failed**（`target\workspace-test-blackfix.log`）；`cargo clippy -p win-sysinfo -p win-fs -p win-shell-host -p win-files --all-targets` **0 警告**；`dist\WinShell-Installer.exe` 重建 **98,757,658 字节** / SHA-256 `86A8FFDC3EA2BBFFAF9E37C69C220DBC5EA5AD9B1C85196628DFF104D6433464`（12/12 payload，替代 §11、§9 旧哈希）；release 预览回归 `RESULT_PREVIEW_HOVER_CLOSE_END=True`。人工复核：真实桌面中悬停任务栏应用上移进预览框点 × 与「结束应用」，再右键桌面回收站清空（确认弹窗期间移动鼠标）确认不再黑屏，Win+X 与任务栏固定应用右键菜单可正常弹出/取消。

## 13. 2026-12-21 去额外快捷方式与任务管理器内部条目验收

- **安装器不创建快捷方式**：`components.rs`/`install.rs`/`manifest.rs`/`main.rs`/`ui.rs` 已改：安装不再生成任何桌面/开始菜单 `.lnk`；安装前仅移除指向当前安装目录的旧版 WinShell 快捷方式；新清单不记录 shortcuts，旧清单仍可加载并由卸载/升级清掉旧快捷方式；GUI“快捷方式”开关卡改为只读“集成方式”说明，旧 CLI 快捷方式参数保留为无操作兼容。本机实测临时目录安装 `tools`：`EXIT=0`，清单 `shortcut=` 行 0，桌面/Programs 的 `WinShell*.lnk` 计数保持 4/4；隐藏桌面 GUI 断言 `RESULT_UI_SHORTCUT=True`，截图 `target\installer-shortcut-fix.png`。
- **开始菜单不显示 WinShell 内部快捷方式**：`win-start` 扫描全部应用与 `shell:AppsFolder` 时过滤 4 个内部快捷方式及指向内部 exe 的 WinShell 项（含旧版遗留 `.lnk`）；单测 `scan_filters_winshell_internal_shortcuts` 通过。
- **任务管理器应用列表**：`win-taskmgr` 将 `win-shell-host.exe`/`win-start.exe` 留在后台进程，不再列为“应用”；`win-files.exe` 有窗口时仍按文件资源管理器应用显示；单测 `internal_shell_processes_stay_in_background_not_apps` 通过。原生 Windows 任务管理器“启动应用”保持无 WinShell 项（未新增 Run/启动文件夹/计划任务/服务入口）。
- **自动化与构建**：`cargo test --workspace --no-fail-fast` **253 passed + 1 ignored / 0 failed**（`target\workspace-test-shortcut-fix.log`）；修改 crate clippy 0 源码警告（`target\shortcut-fix-clippy.log`），其他 crate 无需修改；`dist\WinShell-Installer.exe` 重建 **98,742,033 字节** / SHA-256 `C174E746158902A2E35CD74410AA9096C48DBD0632BD74C4F96E4E031D4EE5AA`（12/12 payload，替代 §12/§11/§9 历史哈希）。
- **用户待办**：旧版本机安装产生的 4 个桌面 + 4 个开始菜单 `WinShell*.lnk` 仍保留（未代删）；可手动删除，或升级/卸载时由新安装器自动清理。

## 14. 2026-12-21 开始菜单原版固定/布局与账户/全部应用验收

- **原版固定布局**：`win-start` 采用 v3 存储（原生快照 > 原生清装默认顺序），旧 v2 未自定义默认自动迁移并备份；安装器在 Shell 接管前调用内嵌 `capture-native-start-layout.ps1` 捕获原版“已固定”顺序到 `start-native-layout.txt`，失败不阻塞安装。当前本机已接管，原生 `start2.bin` 不可离线解析，升级后落为本机可用的原生默认 10 项；自定义 v3 布局不被覆盖。
- **全部应用**：`IconLoader` 后台线程按 固定磁贴 → 推荐项目 → 全部应用 预取/缓存图标，隐藏桌面首页截图固定磁贴与推荐项图标完整、点击后 150ms 截图已显示完整图标列表（`target/start-audit-home.png`、`target/start-audit-allapps-quick.png`），列表行 24px 图标 + 24px 边距。
- **账户/电源**：账户弹层含账户卡 + “更改账户设置 / 锁定 / 注销”，点击设置实际拉起 `SystemSettings.exe`，注销演练日志 `action=signout dry_run=true ok=true`；电源弹层为原生紧凑三项。
- **自动化与构建**：`cargo test --workspace` **256 passed + 1 ignored / 0 failed**；`dist\WinShell-Installer.exe` 重建 **98,779,009 字节** / SHA-256 `59F564624BF17BC2972EFA6990CABF05421ADF7E350A3638D987EE0E3418FFB3`（12/12 payload，替代 §13 历史哈希）。
- **复核**：`win-start`/`win-installer` 编译无源码警告（单测/构建日志）；隐藏桌面交互未影响真实桌面，测试拉起的 `SystemSettings.exe` 与 `win-start` 已结束。

## 15. 2026-12-22 未对齐审计与任务栏运行窗口分组/深色右键菜单验收

- **任务栏未固定运行应用合并**：同一 exe 多窗口只显示 1 个任务栏按钮；悬停出现多窗口预览（可上移停留、× 关闭窗口、结束应用），单击全组最小化/恢复下一个窗口，右键深色菜单列出窗口标题 +「固定到任务栏」+「关闭窗口/关闭所有窗口」。隐藏桌面 `verification\hidden-taskbar-group-child.ps1` 两窗口实测仅 1 图标、预览 300×279、菜单 `window-menu open windows=2 titles=["Align Group Two", "Align Group One"]`、Esc `cancelled=true`；截图 `target\align-audit\group-taskbar-two-windows.png`、`group-preview.png`、`group-menu.png`。
- **固定到任务栏**：`win-sysinfo::desktop_style::pin_taskbar_executable{,_in}` 创建/复用 `.lnk`；单测 `pin_creates_lnk_and_reuses_existing_for_same_target` 通过（`cargo test -p win-sysinfo --lib` 77 passed）；固定应用深色菜单 `verification\hidden-pinned-menu-probe.ps1` 截图 `target\align-audit\pinned-menu.png`（打开新窗口 / 从任务栏取消固定）。隐藏桌面合成鼠标未能点击菜单项，真实桌面点击固定项建议人工核对一次 `.lnk` 是否出现在任务栏。
- **右键菜单深色化**：`popup_owner::enable_dark_native_menus` 应用于固定应用与未固定窗口组菜单，隐藏桌面截图均为深灰底白字。
- **开始菜单推荐项**：图标 32px、行高 56；release `verification\hidden-start-audit.ps1` 通过（`ALLAPPS_CLICK_DONE elapsed_ms=2810`、账户设置拉起后退出、注销演练 `ok=true`），首页截图 `target\start-audit-home.png` 已更新。
- **回归**：`cargo test --workspace` **257 passed + 1 ignored / 0 failed**（`target\align-workspace-test-final.log`）；修改 crate clippy 0 警告（`target\align-clippy2.log`）；debug `hidden-blackfix-test.ps1`（`RESULT_BLACKFIX_RECYCLE_CANCEL_CONFIRM=True WINX_TRUE=True PINNED_MENU=True`，脚本已改为条件等待菜单窗口以适配隐藏桌面偶发 2–3s 后台调度延迟）、`hidden-taskbar-toggle-test.ps1`（`False,True,False`）、`hidden-preview-test.ps1`（扫描范围排除托盘图标）通过；release `hidden-preview-test.ps1`（`RESULT_PREVIEW_HOVER_CLOSE_END=True`）与 `hidden-start-audit.ps1` 通过。
- **构建产物**：`dist\WinShell-Installer.exe` **98,803,585 字节** / SHA-256 `7CB072344C66914F0F78BDC4DE4D7B479FD96F40B8A695B144E83E6FC5405CD1`（12/12 payload；替代 §14 历史哈希；未部署至远端 TEST-PC）。
- **人工核对建议（真实桌面空闲时）**：① 打开同一应用两个窗口确认任务栏仅 1 个按钮，悬停/右键/单击行为；② 右键菜单点「固定到任务栏」后确认图标保留在任务栏；③ 开始菜单首页推荐项图标与 Win11 原版比例。仍待后续：任务管理器进程页网络/GPU/电源使用列、时钟快速设置拆分通知中心/日历、真实 UAC 还原点成功路径与双机部署。

## 16. 2026-12-22 功能进度审计、托盘面板拆分与任务管理器 GPU 列验收

- **进度清单**：新增 [`docs/feature-progress.md`](feature-progress.md)，记录 GCU 实测确认能力、总览状态、本批新增项与剩余任务（#120–#123、#94/#100/#101/#106 及新增缺口 A/B/C）。
- **托盘面板拆分**：网络/音量/电池/托盘图标打开 `WinShellQuickPanel`（386×433，6 开关 + 亮度/音量 + 网络电池摘要 + 设备）；时钟/通知铃铛打开独立 `WinShellCalendarPanel`（386×623，上方通知区 + 底部固定月历）；两侧互斥、自适应屏幕高度。隐藏桌面 `verification/hidden-calendar-panel-test.ps1` 输出 `RESULT_PANEL_SPLIT_OK=True`（`verification/hidden-calendar-panel-batch2.log`，截图 `target/quick-settings-batch2.png`、`target/calendar-panel-batch2.png` 已目视复核）。
- **任务管理器 GPU 列**：`ProcessGpuSampler` 通过 `\GPU Engine(*)\Utilization Percentage` 按 PID 汇总并记录最忙引擎；进程页新增“GPU”“GPU 引擎”两列并支持表头排序及应用分组合并；10 列总宽 926，debug/release 截图 `target/align-audit/taskmgr-gpu.png`、`target/align-audit/taskmgr-processes.png` 确认表头完整、实时值正常（如 `0.4% / 3D`、`24% / 3D`）。
- **开始菜单推荐名称**：推荐区 `.lnk`/`.url` 去扩展名显示友好名称，普通文件保留扩展名；`target/start-audit-home.png` 确认无 `.lnk` 后缀。
- **自动化与隐藏桌面回归**：`cargo test --workspace` **260 passed + 1 ignored / 0 failed**（`target/align-batch2-workspace-test.log`）；修改 crate clippy 0 警告（`target/align-batch2-clippy.log`）；debug `hidden-preview-test.ps1`（`RESULT_PREVIEW_HOVER_CLOSE_END=True`）、`hidden-taskbar-toggle-test.ps1`（`RESULT_TASKBAR_TOGGLE=True STATE_SEQUENCE=False,True,False`，修正宽任务栏按钮扫描范围）、`hidden-blackfix-test.ps1`（`RESULT_BLACKFIX_RECYCLE_CANCEL_CONFIRM=True WINX_TRUE=True PINNED_MENU=True`）通过；release `hidden-surface-audit.ps1` 通过。
- **产物**：`dist\WinShell-Installer.exe` **99,000,751 字节** / SHA-256 `D07F8782EFD6AA8CC05A419BC6460DC3AA85831B7D442598BA8EAE7D267E2BFC`（12/12 payload，`target/align-batch2-release.log`，替代 §15 历史哈希）。
- **未完成/待推进**：进程页“网络”列（需 ETW 逐进程网络统计）、“电源使用情况/趋势”列（需 EcoQoS/功耗模型与历史采样）（详细信息页 GPU 列已在 §17 完成）；#94/#100/#101 真实 UAC 还原点成功路径/双机部署，以及 #106 浏览器加载问题。

## 17. 2026-12-22 任务栏右键菜单与详细信息 GPU 列验收

- **任务栏空白处右键菜单**：右键任务栏空白处弹出深色原生菜单（任务管理器 / 分隔线 / 任务栏设置）；选择“任务管理器”拉起 `win-taskmgr.exe`（缺失回退 `taskmgr.exe`），选择“任务栏设置”打开 `ms-settings:taskbar`；Esc 或点击外部取消。隐藏桌面 `verification\hidden-batch3-audit.ps1` 输出 `RESULT_TASKBAR_MENU_OPEN=True TASKMANAGER_ACTION=True TASKBAR_SETTINGS_ACTION=True DETAILS_CAPTURE=True`，截图 `<test-root>\verification\batch3-out3\taskbar-context-menu.png`（深色 158×59，文字清晰）。
- **详细信息页 GPU 列**：10 列表头完整显示“GPU”，右对齐并参与排序；远端 TEST-PC 截图 `<test-root>\verification\batch3-out4\taskmgr-details-gpu.png`（5s 首屏）与 `batch3-out5\taskmgr-details-gpu.png`（12s 采样）显示 240 个进程及实时 GPU 百分比（如 0.1%、0.3%、2.9%），路径列完整。
- **首屏性能**：`win-taskmgr` 采样拆分为进程/性能/GPU 三个后台循环；TEST-PC 老机器由首次采样超过 4.2 秒仍 0 行缩短为约 2.5 秒内显示 240 个进程，GPU 值随后填充。
- **远端安装**：TEST-PC 下载新包 SHA-256 校验吻合（`23CBA28A...E8662`）；`--silent --components files,taskmgr,start,host,tools --dir <test-root>\test-batch3 --takeover none --disable-services none` 便携安装 `INSTALL_EXIT=0`、12 个文件与清单齐全，未修改远端 Shell 注册表/服务。
- **回归**：`cargo test --workspace` **260 passed + 1 ignored / 0 failed**（`target\batch3-workspace-test.log`）；`cargo clippy --workspace --all-targets` 无源码警告（`target\batch3-clippy.log`）；`dist\WinShell-Installer.exe` **99,018,625 字节** / SHA-256 `23CBA28A3A42AF834633FB7DC6D5BC97FD5868C697B081A47F58ECFADEEE8662`（12/12 payload，`target\batch3-release2.log`，替代 §16 历史哈希）。
- **未完成/待推进**：进程页“网络”“电源使用情况/趋势”列（需 ETW 逐进程网络统计与 EcoQoS/功耗模型，不填估算值）；#94/#100/#101 真实 UAC 还原点成功路径、真实 Shell 接管与部署；#106 浏览器加载/页面打不开问题。

## 18. 2026-12-22 任务管理器逐进程网络与电源列验收

- **逐进程网络列**：`win-sysinfo::net::NetworkSampler` 启动实时 ETW 会话 `WinShellNetMonitor`（`Microsoft-Windows-Kernel-Network`，IPv4/IPv6 发送/接收事件 10–13）按 PID 累计字节并换算 bytes/sec；无权限（`EnableTraceEx2` 返回 5）自动清理会话并显示 `—`，不伪造数据；工具栏出现“网络列需管理员权限”提示与“管理员身份启用网络列”按钮（`runas` 拉起 `win-taskmgr.exe --page processes`）。
- **电源列**：`ProcRow` 新增 `power_score/power_usage/power_trend_score/power_trend`，按 CPU/GPU/磁盘透明启发式 + EMA 历史平滑映射五档标签，支持列头排序；电源使用情况与趋势列在隐藏桌面截图中可见（如 `低/高/中/非常低`）。
- **13 列表头与滚动**：列宽调整为 200/60/82/68/84/88/72/70/96/112/136/66/74，状态列“正在运行”完整显示，表头在横向滚动后可读；表体常显横向滚动条，初始可见至“电源使用情况”列（剩余列/操作列横向滚动查看）。
- **验证与远端安装**：本机 debug/release 与远端 TEST-PC 隐藏桌面截图 `target\batch4-out3\taskmgr-processes-columns.png`、`target\batch4-release-out\taskmgr-processes-columns.png`、`<test-root>\verification\batch4-out\taskmgr-processes-columns.png`；TEST-PC 新包哈希吻合（`962192C4...98AE7`），`test-batch4` 便携安装 `INSTALL_EXIT=0`（`--takeover none`，12 文件齐全，未改远端 Shell/注册表/服务）。
- **回归与发布**：`cargo test -p win-taskmgr` 17 passed；`cargo test --workspace --no-fail-fast` **263 passed + 1 ignored / 0 failed**（`target\batch4-workspace-test.log`）；`cargo clippy -p win-sysinfo -p win-taskmgr --all-targets` 0 警告（`target\batch4-clippy3.log`）；临时探针 `etw_net_probe.rs` 已删除；`dist\WinShell-Installer.exe` **98,974,639 字节** / SHA-256 `962192C43212183DFC11DD0EE75BF665A86FB08F6F93FA10AA5EBDBE00498AE7`（12/12 payload，`target\batch4-release.log`，替代 §17 历史哈希）。
- **未实测/待推进**：ETW 提权成功路径（两端测试会话均为非管理员 Medium integrity）需管理员身份运行任务管理器后人工确认网络列实时数值；#94/#100/#101/#106 保留。

## 19. 2026-12-23 显示拓扑变化热重排与收尾验收（#138）

- **修复确认**：`win-shell-host` 启动后由 `start_display_relayout_watcher` 每 700ms 比较 `monitor_topology_signature`（device/display_id/primary/rect/dpi，不含 rcWork）；拓扑变化稳定 1.5s 后以原参数/环境启动新宿主（`WIN_SHELL_RELAYOUT_HANDOFF=1`），等待互斥量后接管并重建全部窗口/AppBar/弹层；旧看门狗被终止、新宿主创建绑定新 PID 的看门狗；`%LOCALAPPDATA%\win-shell-rs\relayout.log` 记录 `display-topology-changed old=[...] new=[...] action=handoff watchdog=...`。
- **自动化实测**：`verification\hidden-relayout-test.ps1`（独立隐藏桌面，真实 `ChangeDisplaySettingsExA`）：1920×1080 → 1600×900 → 1920×1080，三次宿主分别按对应分辨率布局（任务栏 `-3,1031,1926,51` / `-3,851,1606,51` / `-3,1031,1926,51`），每次交接后看门狗仅 1 个且 `--pid` 为新宿主；最终显示模式 `1920x1080`，无残留进程，退出码 0。
- **Progman 复核**：隐藏桌面启动宿主前 `GetShellWindow()=0x0`，启动后 `GetShellWindow()` 指向宿主 `Progman` 类窗口 `Program Manager`。
- **回归门禁**：`cargo test --workspace --no-fail-fast` **284 passed + 1 ignored / 0 failed**（`target\relayout-workspace-test.log`）；`cargo clippy --workspace --all-targets` 0 源码警告（`target\relayout-workspace-clippy.log`）；`dist\WinShell-Installer.exe` **99,277,718 字节** / SHA-256 `C49D1AE79771174F066AC4F781401F420678A426795DC6CC9A2D57D264BBA838`（12/12 payload）。
- **人工快速复核（安装/重启后）**：① 在 1920×1080 桌面安装并重启，确认底部任务栏、开始按钮、Win 键/开始菜单及其界面正常（不再等待数分钟或全屏黑）；② 若通过远程虚拟显示器连接，登录后若主屏切换，任务栏应在约 2–3 秒内自动按新分辨率重排；③ 右键桌面回收站清空确认框应在前台，清空后图标变空；④ 应用预览框右上角 × / 结束应用正常；⑤ 无 Explorer 运行时 `GetShellWindow()` 返回宿主 `Progman`。

## 20. 2026-12-23 内置设置窗口对齐原生 Windows 11 设置验收（#139–#141）

- **路线与实现**：无 Explorer 接管会话无法激活原生设置 UWP，内置 GPUI 设置窗口按 Win11 26H2 布局重写（1244×960，最小 1000×640）：顶栏返回+“设置”+500px 左对齐搜索框；300px 侧栏账户卡读取邮箱；主页真实壁纸/设备预览/推荐设置/6 主题/蓝牙开关；系统与系统信息页展示后台采集的 CPU 频率、16 核 32 线程、RAM 63.2GB/5600 MT/s/2 插槽、AMD Radeon + NVIDIA RTX 4060 Laptop 双 GPU、存储 1883.38 GB；屏幕页显示器布局/缩放 100%（96 dpi）/亮度滑条；声音真实主音量 65%；个性化真实壁纸与主题切换；网络/蓝牙真实无线电开关；任务栏显示秒、游戏模式真实注册表开关；时间页显示本地 `2026/12/23 10:21:02 星期三`；蓝色 Toast 位于右下角不挤动页面。
- **交互与稳定性实测**：隐藏桌面 15 个页面均可打开（`target\settings-audit\win-*.png`、`win-late-*.png`）；窗口空闲 3 秒 CPU 0.078s，`WM_CLOSE` 正常退出；导航 主页→系统→屏幕→返回→系统→面包屑→屏幕 日志全部命中；搜索 `wifi` 命中“网络和 Internet”“Wi-Fi 开关”并点击跳转；任务栏显示秒 `1→0→1`、游戏模式 `0→1→0` 真实写入并还原；系统信息页约 4 秒后刷新真实双 GPU、网络页约 2 秒后显示 Wi-Fi 开关、个性化页加载真实壁纸。
- **门禁**：`cargo test --workspace --no-fail-fast` **289 passed + 1 ignored / 0 failed**（`target\test-workspace-settings.log`）；`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-settings.log`）；`ms-settings:` 新增 system/timelanguage/dateandtime/region/keyboard/gaming/privacy/windowsdefender/devices/defaultapps 等路由。
- **产物**：`dist\WinShell-Installer.exe` **99,411,350 字节** / SHA-256 `B1D894B9B8F2279A1FED92EB33835960CFC6FFD6D535827E9C85F4E297A22287`（12/12 payload，`target\settings-release.log`），上传链接 `<已移除的下载链接>`。
- **人工快速复核（安装后）**：① 开始菜单/任务栏/系统信息入口打开设置应即时出现独立“设置”窗口，不再卡死或丢键盘；② 主页、系统、系统信息、屏幕、声音、个性化、网络、蓝牙、任务栏、游戏、账户、时间和语言、应用、辅助功能、隐私、更新逐页点开；③ 搜索 `wifi`/`音量`/`蓝牙` 出结果并跳转；④ 任务栏显示秒/游戏模式开关即时生效且点击后页面不跳动；⑤ 屏幕亮度、声音音量/静音用当前真实设备验证并还原；⑥ 深层行打开对应 Windows 控制面板原件。已知差异：账户显示名仍为 `<user>`（原生缓存“示例用户”未在注册表公开）及首字母头像；更新真实下载/通知等 UWP 深层页由系统原件承接。

## 21. 2026-12-23 桌面/任务栏原生菜单置顶、托盘溢出外点缩回与设置内容补齐验收（#142–#146）

- **桌面右键菜单**：桌面背景右键显示原生顶层菜单（排序方式/刷新/新建/显示设置/个性化/显示更多选项），桌面文件/快捷方式右键显示打开/重命名/删除/固定到快速访问/属性，回收站菜单含打开/清空回收站/属性，此电脑含打开/管理/属性；“显示更多选项”切经典菜单；打开任意应用窗口遮挡桌面后右键菜单仍显示在最上层。
- **任务栏/托盘菜单重复右键**：在任务栏空白、应用按钮、托盘图标上连续多次右键，每次均能弹出对应原生菜单，不再偶发无反应；菜单外部点击即关闭。
- **托盘溢出层**：点击 `^` 打开隐藏图标浮层；点击浮层内图标正常执行；点击浮层与箭头之外的任意区域（桌面/其他应用/任务栏其他按钮）浮层立即缩回，且该次点击仍作用于目标位置；再次点击 `^` 正常关闭。
- **设置内容**：系统 › 存储显示真实本地磁盘、容量与进度条且盘符不重复；网络和 Internet 显示已连接适配器与 IP/链路速率；个性化“选择主题”显示系统真实 7 个主题（含 Windows 浅色主题与 Windows 深色）；时间和语言显示真实时区与实时走秒；以上页面布局正常、搜索/导航可进入。
- **门禁**：`cargo test --workspace --no-fail-fast` **294 passed + 1 ignored / 0 failed**（`target\test-batch-fixes.log`）；`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-batch-fixes.log`）；`dist\WinShell-Installer.exe` **99,433,412 字节** / SHA-256 `725BE459FF1602C1FD445618057459E6817D1DD9F80602EEEF4AFF3C79B1DDDF`（12/12 payload）。
- **自动化实测**：隐藏桌面 `target\settings-audit\win-test-batch.ps1` / `win-test-dateandtime.ps1` 截图四页；隐藏桌面原生菜单探针连续 6 次打开/取消全部通过（6/6，`#32768` 位于 Z 序首）。
- **人工复核**：安装新版后在实体桌面验证托盘溢出外点缩回与最大化应用遮挡下桌面右键菜单置顶（本机正在进行其他工作未注入全局鼠标/未改前台窗口）。

## 22. 2026-12-23 托盘箭头方向、溢出层内部图标过滤与无黑框启动验收（#147–#150）

- **托盘 chevron**：收起状态 `^` 上箭头；点击打开隐藏图标浮层后箭头立即变为 `v` 下箭头；再次点击或点击外部/按 Esc 关闭浮层后恢复 `^` 上箭头。
- **溢出层图标**：点击开始菜单后再打开右下角箭头，浮层内只显示第三方应用托盘图标，不再出现“开始菜单/开始任务后台”图标；第三方图标仍可单击、双击、右键和拖动。
- **无黑框**：从开始菜单/桌面/任务栏/Win+X 打开文件资源管理器、任务管理器、设置、设备管理器、管理工具、注销/关机/重启等均不再弹出黑色控制台窗口；显式打开“终端/PowerShell”仍正常出现终端窗口。
- **自动化实测**：隐藏桌面 `test-overflow-chevron.ps1` / `test-overflow-chevron-release.ps1` / `test-start-audit.ps1` 通过：`overflow shown via=chevron hidden=1` → 截图下箭头 → `overflow hidden via=chevron` → 截图上箭头 → 开始后 `icons=1` 且溢出浮层仅第三方图标；`win-start` 命令行 `--tray --no-tray-icon`；PE subsystem 检查 host/launcher/watchdog/start/files/taskmgr 均为 2（GUI）；launcher `--dry-run` 重定向输出 `route=files ... dry_run=true`。
- **门禁与产物**：`cargo test --workspace --no-fail-fast` **295 passed + 1 ignored / 0 failed**（`target\test-batch-current.log`）；`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-batch-current.log`）；`dist\WinShell-Installer.exe` **99,497,412 字节** / SHA-256 `8842250402D2D6C6582CAB1E7E4D7D9CE45C3B2F9F24E0DFC423F733AC692A06`（12/12 payload），上传链接 `<已移除的下载链接>`。
- **人工复核**：安装新版后在实体桌面确认箭头展开/外点缩回后的方向切换、开始菜单启动后溢出层无内部图标，以及打开常用软件/管理功能时无黑框闪现。

## 23. 2026-12-23 任务栏设置页对齐验收：对齐方式、搜索与任务视图（#151–#153）

- **设置页**：打开“设置 → 个性化 → 任务栏”，可见“任务栏项”分组（搜索：仅搜索图标/隐藏；任务视图开关）、“任务栏行为”分组（任务栏对齐方式：居中/左对齐；在系统时钟中显示秒）和“相关设置”。
- **任务栏行为**：将“搜索”切到“隐藏”后任务栏放大镜消失；关闭“任务视图”后任务视图图标消失；将“任务栏对齐方式”切到“左对齐”后开始按钮与固定应用移至任务栏左侧，托盘保持右侧；逐一改回后恢复居中与图标显示。
- **持久化**：设置写入 `Advanced\TaskbarAl`、`Advanced\ShowTaskViewButton` 与 WinShell 自有 `Software\WinShell-RS\Taskbar\SearchVisible`；重启宿主后保持所选状态；卸载 WinShell 后原生 Explorer 任务栏不受 WinShell 搜索覆盖值影响。
- **自动化实测**：隐藏桌面 `target\style-audit\test-taskbar-settings.ps1`（debug/release）通过：实际点击三行控件，注册表 `0/0/0` → 任务栏截图左对齐且搜索/任务视图隐藏 → 再点击恢复 `1/1/1` → 截图恢复居中与两枚图标；设置日志与任务栏样式日志命中；测试后注册表缺省状态还原，无残留进程。
- **门禁与产物**：`cargo test --workspace --no-fail-fast` **296 passed + 1 ignored / 0 failed**（`target\test-batch-current.log`）；`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-batch-current.log`）；`dist\WinShell-Installer.exe` **99,509,188 字节** / SHA-256 `FB30E9D976933F9B0E5A4E56F5555BD2B8CD5D4038B9996D4FD6E70EB18CC11E`（12/12 payload，`target\build-installer-batch.log`），上传链接 `<已移除的下载链接>`。
- **人工/环境说明**：当前 `computer_use_tool` 不可用且 `omni_device_use` 返回初始化失败，本轮以隔离隐藏桌面实际操作验证；建议安装后在实体桌面重复三条开关路径确认视觉与输入体验，自动隐藏及边缘停靠仍为后续任务栏对齐项。

## 24. 2026-12-23 任务栏四向停靠与行为开关验收（#154–#156）

- **设置页**：打开“设置 → 个性化 → 任务栏”，在“任务栏行为”中可见“任务栏位置”四张卡片（底部/顶部/左侧/右侧，当前项有强调色边框）、“显示任务栏应用上的闪烁”和“单击任务栏右下角以显示桌面”两个开关；底部“相关设置 › 显示设置”说明为“任务栏所在屏幕的分辨率、缩放与显示设置”，不再写死“主显示器底部”。
- **四向停靠**：依次选择顶部/左侧/右侧/底部后任务栏立即移到对应屏幕边缘，设置页 Toast 显示“任务栏位置：…”，重启宿主后保持所选位置；左侧任务栏时钟单行、运行指示条贴左边，右侧任务栏指示条贴右边，顶部任务栏指示条位于图标上方且底边显示分隔；在顶部/左侧/右侧点击开始按钮，开始菜单均紧邻任务栏内侧弹出且不遮挡任务栏；溢出浮层随任务栏方向定位；右下角显示桌面热区随停靠边调整。
- **行为开关**：关闭“显示任务栏应用上的闪烁”后，应用有新消息/请求注意时任务栏按钮与托盘图标不再闪烁，重新开启恢复；关闭“单击任务栏右下角以显示桌面”后，任务栏角落点击不再最小化/还原所有窗口，重新开启恢复；两项均写入 `Advanced\TaskbarFlashing` / `Advanced\TaskbarSd` 并在重启宿主后保持。
- **自动化实测**：隐藏桌面 `target\style-audit\test-taskbar-dock.ps1` 在 debug 与最终 release 通过：位置切换外框 `-3,1031 1926×51` → `-3,-1 1926×51` → `-3,-1 54×1083` → `1869,-1 54×1083` → 恢复底部，每步宿主 handoff 日志与 PID 变化；开始菜单顶部/左侧/右侧分别 `637,55` / `53,351` / `1221,351`（646×723）；两开关 `1→0→1` 且日志 `toggle=taskbar-flashing/taskbar-show-desktop`；退出后 `restored Position= Flashing=1 TaskbarSd=1 leftover_windows=0`（`target\dock-test-release.log`，截图 `target\recycle-hidden-taskbar-dock-*-release.png`）。
- **门禁与产物**：`cargo test --workspace --no-fail-fast` **299 passed + 1 ignored / 0 failed**（`target\test-batch-current.log`）；`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-batch-current.log`）；`dist\WinShell-Installer.exe` **99,529,156 字节** / SHA-256 `5C001E0272AF1DF71B77B9B00FC99292B32DDA1B0F1ED5669930795CBC8B2A8C`（12/12 payload，`target\build-installer-batch.log`），上传链接 `<已移除的下载链接>`。
- **人工/环境说明**：四向停靠与开关写入已由隔离隐藏桌面真实鼠标点击验证；本批隐藏桌面为 96 DPI，未复测垂直任务栏在 125%/150%/200% 下的视觉，且未构造真实消息通知事件验证闪烁视觉启停，建议安装后在实体桌面及高缩放下各确认一次。任务栏大小、自动隐藏、徽章、所有显示器上显示任务栏、共享窗口、合并任务栏按钮、小图标、更多系统托盘图标等保留为后续批次；既有 #94 环境受限项继续保留。

## 25. 2026-12-23 全屏游戏时任务栏自动隐藏验收（#157–#159）

- **场景与预期**：以英雄联盟等无边框全屏/独占全屏应用进入游戏（覆盖整个显示器）后，WinShell 任务栏应在约 250ms 内自动隐藏，托盘溢出层与任务栏缩略预览同步收起，游戏画面不再被任务栏遮挡；Alt+Tab 切换窗口、最小化游戏、Win 键唤出开始菜单或退出游戏后任务栏立即恢复原位置/大小且不抢走前台焦点；重新切回全屏游戏后再次隐藏。多显示器时只隐藏全屏窗口所在显示器的任务栏。普通最大化窗口（带标题栏）、普通窗口、分层/透明/工具窗覆盖层、`NonRudeHWND` 窗口不得触发隐藏。
- **自动化实测**：隔离隐藏桌面 `target\style-audit\test-taskbar-fullscreen.ps1` 在 debug 与最终 release 通过：`1920×1009` 最大化窗与 `1280×720` 普通窗任务栏保持可见；`1920×1080` 无边框“League of Legends (TM) Client”夹具触发任务栏 `Visible=false`，仅一条 `fullscreen hidden hwnd=… pid=… class="WindowsForms10…" title="League of Legends (TM) Client" monitor=0,0,1920,1080`；最小化后恢复外框 `-3,1031 1926×51` 并记录 `fullscreen restored`；`SW_RESTORE` 后再次隐藏，关闭后再次恢复（`restored_count=2`），`leftover_windows=0`（`target\fullscreen-test-release.log`）。隐藏桌面 `GetForegroundWindow()` 恒为 0，故仅在 `--dry-run-open` 下用 `WIN_SHELL_TEST_FULLSCREEN_HWND_FILE` 指向夹具 HWND，分类逻辑与正式前台路径共用一个函数。
- **人工复核建议**：安装最新安装包后进入一场英雄联盟训练/对局，分别确认无边框全屏与独占全屏进入/退出/Alt+Tab 时任务栏隐藏与恢复、任务栏位置（底部/顶部/左侧/右侧）保持不变，以及 Win 键开始菜单可正常唤出；若游戏分辨率不是显示器原生分辨率导致窗口本身未覆盖全屏，请先把游戏分辨率对齐显示器再验证（本行为对齐原生 Windows 对“客户端区域覆盖显示器”的判定）。
- **门禁与产物**：`cargo test --workspace --no-fail-fast` **301 passed + 1 ignored / 0 failed**（`target\test-fullscreen-workspace.log`）；`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-fullscreen-workspace.log`）；`dist\WinShell-Installer.exe` **99,554,244 字节** / SHA-256 `8891D62CCBF14B802192AC405CF67B95245AADD7EFEC380E64BE93A76CFA144D`（12/12 payload，`target\build-installer-fullscreen.log`），上传链接 `<已移除的下载链接>`。
- **限制与剩余**：本批隐藏桌面为 96 DPI，未在 125%/150%/200% 高缩放实体桌面复测；本次未实际启动英雄联盟对局；常驻“自动隐藏任务栏”设置与屏幕边缘悬停唤出仍属于后续批次，既有 #94 环境受限项继续保留。

## 26. 2026-12-23 Windows 11 26H2 开始菜单验收（#168–#172）

- **首页布局**：打开开始菜单，窗口 858×890 圆角面板底部紧贴任务栏；顶部吸顶圆角搜索框（蓝色放大镜、占位“搜索应用、设置和文档”）；固定区 8 列 32px 图标，无推荐区、无独立“全部应用 >”翻页。
- **内联全部应用**：固定区下直接是“全部”标题与右侧“视图: 类别/网格/列表 ⌄”胶囊；类别显示 5 张 4 列卡片（高效工作/其他/娱乐/实用程序与工具/辅助功能，每卡 2×2 图标），点击分类进入 8 列网格并可返回；网格 8 列 48px 按 #/字母分组；列表按字母分组单行显示；切换后的视图在重新打开开始菜单后保持。
- **底栏与弹层**：底栏左侧显示当前 Windows 用户真实头像与用户名，右侧依次手机连接、设置、电源；“设置”打开内置设置主页，“手机连接”打开 Phone Link（无则蓝牙设置页）；点击头像展开 360 宽账户弹层并向开始菜单左外侧溢出 70px，显示真实头像、MSA 邮箱、注销、我的 Microsoft 帐户、Microsoft 365、云存储空间、查看我的福利；点击电源展开锁定/睡眠/关机/重启四项；关闭/切换后窗口恢复原位。
- **固定应用右键与文件夹**：右键固定应用出现 190 宽菜单：左移/右移（持久化）、**创建新的应用文件夹**、取消固定、管理、属性、映射/断开网络驱动器、从任务栏取消固定、已固定标题与桌面/下载/文档/图片/音乐/视频。点击“创建新的应用文件夹”生成“新建文件夹”并进入成员视图（Esc 返回）；将另一固定应用拖到文件夹瓷砖上，文件夹显示单图标或 2×2 预览并持久化；点击文件夹进入成员网格，空文件夹自动清理。
- **搜索页**：点击任务栏搜索/Win+S 后输入 edge，左栏最佳匹配 Microsoft Edge（蓝竖条、真实 Edge 图标、“应用”）与其余结果/真实设置建议，右栏详情卡显示 Edge 大图标、“打开”“选项 ⌄”、操作“新建窗口(N)”“新建 InPrivate 窗口(I)”；右上角显示 Rewards 圆圈 1/手机连接/设置三控制；底部显示 374×42“搜索索引已关闭。/重新打开索引”状态条（本机 WSearch 为 Stopped/Disabled），“重新打开索引”触发提权启用；空查询页同样显示索引状态条。
- **短屏适配**：1366×768 逻辑屏幕开始菜单高度 720（1280×600→552、1920×1080→890），底栏保持可见，内容区滚动；底栏电源等弹层位置仍可见。
- **清空回收站弹窗与空状态**：桌面右键回收站 →“清空回收站”弹出 420×228 置顶主题弹窗 `WinShellRecycleConfirm`，深色主题表面 #2B2B2B、浅色主题 #FFFFFF，标题/正文/提示使用主题文字层级，主按钮为危险红、取消为次级按钮；Esc/取消不删除；确认后在**同一窗口**显示扫描/已完成 done/total 进度并完成清空，保留 `desktop.ini` 并刷新图标。回收站为空时右键菜单“清空回收站”为灰色不可点击（`state=0x3` grayed+disabled），点击或回车不会弹出确认窗。
- **自动化实测与门禁**：`verification\hidden-start-26h2-audit.ps1` 在隔离隐藏桌面通过上述截图（`target\start-26h2\home.png`、`view-menu.png`、`view-categories.png`、`category-open.png`、`view-list.png`、`view-grid.png`、`context-menu.png`、`folder-created.png`、`folder-back.png`、`folder-dropped.png`、`folder-open-members.png`、`account-popup.png`、`power-menu.png`、`search-edge.png`、`search-empty.png`、`small-768-home.png`、`small-768-power.png`、`audit.log`）；`verification\hidden-recycle-dialog-test.ps1` 深/浅双主题通过（`verification\hidden-recycle-dialog-{dark,light}\confirm.png`，`RESULT_THEME_RECYCLE_DIALOG=True`）。`win-start` **21** passed、`win-sysinfo` **99** passed、`win-shell-host` **37** passed，Clippy 0 警告。
- **人工复核与已知差异**：建议安装后在实体桌面用真实鼠标复核右键系统动作（属性/映射断开网络驱动器/从任务栏取消固定会弹系统 UI 或修改真实任务栏固定项）、搜索索引真实 UAC、Rewards 网页、高缩放/125%/150% DPI 与小屏显示；用户名仍显示本地 `<user>`，应用文件夹重命名/取消分组/拖出为后续增强；本轮未重建安装包，仍为上一批产物。

## 27. 2026-12-23 远程 Win10 兼容、开始菜单修复与颜色模式拆分验收（#173/#174）

- **安装器兼容**：在 Windows Server 2022 Standard Build 20348.5761（无 `rstrui.exe`/`srclient.dll`）静默安装应自动跳过还原点并完成，退出码 0、12 个组件全部就位；有系统还原组件的机器仍按原流程创建还原点。自动化记录：远程无测试变量 `EXIT=0`、12 组件成功。
- **旧版图标与主题**：无 `SegoeIcons.ttf` 的旧系统上 `win-files` 自动使用 `Segoe MDL2 Assets`，导航/工具栏图标不再空白；`AppsUseLightTheme=1`、`SystemUsesLightTheme=0` 时任务栏、开始菜单、快速设置、日历为深色，`win-files` 与内置设置为浅色。
- **开始菜单**：固定项超长名称（如 `Windows Media Player Legacy`）显示为两行居中省略，不得两侧裁成残字；点击底部本地账户展开弹层后窗口向左侧扩展约 70px，扩展区域（含两侧 gutter）整窗为深色 `#202020`，无白色竖条；固定项右键菜单不出现桌面/下载等误混入项。
- **Windows 10 颜色模式（Build < 22000）**：设置 → 个性化 首页卡片显示独立“Windows 模式”和“应用模式”两行，各自显示并切换对应注册表值（`SystemUsesLightTheme` / `AppsUseLightTheme`）；“个性化”页隐藏单一“切换到深/浅色模式”按钮，改为“选择颜色模式”卡内两行，切换后广播 `ImmersiveColorSet` 并记录 `toggle=theme-scope value=... mode=... ok=...`。Windows 11（Build ≥ 22000）仍只显示原单一“选择模式”。**注意**：当前任务栏/已打开开始菜单仅在宿主进程启动时读取主题，切换后需重启宿主（或注销重登）才能刷新颜色；实时热重读归入 #162。
- **自动化实测与门禁**：`cargo test --workspace --no-fail-fast` **312 passed + 1 ignored / 0 failed**（`target\test-win10-theme-workspace.log`）；`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-win10-theme-workspace.log`）；`hidden-start-26h2-audit.ps1` 普通账户深色 `target\start-gutter4\`（长标签两行、账户弹层 934×893、x=3..930 `#202020`）、本地账户深色 `target\start-local-account-dark\account-popup.png`（934×893 无白条）均通过。
- **发布与人工复核**：`dist\WinShell-Installer.exe` **99,714,041 字节** / SHA-256 `D88F640B6A02CEB49AC566157BA6E8892167651F0CD92FA506A9FE1862991F33`（12/12 payload，上传 `<已移除的下载链接>`）。建议在远程 Win10 重新上线后覆盖安装本包，实际点击“Windows 模式/应用模式”两行并确认注册表只改对应值、重启宿主后任务栏与开始菜单颜色符合选择，同时复测长标签与本地账户弹层；远程在下载旧 `win-start.exe` 时超时离线，上述最终包与 Win10 分拆 UI 尚未在该实机复测。远程系统为 Server 2022 20348 而非消费级 Win10 22H2；#160/#162/#165/#166/#174 与 #94 环境受限项继续保留。

## 28. 2026-12-23 远程最终验收与其他系统托盘图标设置验收（#174 完成、#160 部分）

- **远程最终包**：`<test-root>\test-win10-final` 由最终安装包（SHA-256 `D88F640B6A02CEB49AC566157BA6E8892167651F0CD92FA506A9FE1862991F33`）静默安装，`EXIT=0`、12/12，无 `rstrui.exe`/`srclient.dll` 时跳过还原点；GCU 核对 `--settings home` 个性化页两行 `Windows 模式`/`应用模式` 各自切换仅改对应注册表值并即时刷新 UI/Toast，开始菜单长标签两行、本地账户弹层整窗深色无白条；测后进程清理、`APPS=1 SYSTEM=0` 恢复。
- **其他系统托盘图标（#160 部分）**：设置 → 个性化 → 任务栏 → 其他系统托盘图标显示宿主快照中的第三方托盘项标题/owner/开/关胶囊，空时显示提示；点击开关直接写 `tray-visible.txt` 并 Toast，宿主约 1 秒内热重载并把图标在任务栏/溢出区移动。隐藏桌面 `verification\probe-other-tray-icons.ps1`：初始仅微信开；点云盘同步后文件 `exe:cloudsync.exe|2;exe:wechat.exe|1`、界面变开；关微信后仅剩云盘同步，日志两条 `saved=true`。`verification\probe-host-tray-snapshot.ps1` 确认宿主创建快照文件。共享任何窗口、表情符号/笔菜单/触摸键盘/虚拟触控板、继续(Xdr)、多屏任务栏位置模式仍待后续。
- **门禁**：`cargo test --workspace --no-fail-fast` 全部通过（`target\test-tray-workspace.log`）；`cargo clippy --workspace --all-targets` 0 源码警告（`target\clippy-tray-workspace.log`）。本轮 `dist\WinShell-Installer.exe` 尚未包含 #160 改动，发布时由 #166 重建。

## 29. 2026-12-23 个性化强调色、透明效果与任务栏强调色设置验收（#162 部分）

- **强调色**：设置 → 个性化应有“强调色”卡与 Windows 11 十色色板，当前色带勾选环；点击其他颜色应写 `HKCU\Software\Microsoft\Windows\DWM\AccentColor`（`0xFFBBGGRR`）与 `ColorizationColor`（`0xC0BBGGRR`），广播 `ImmersiveColorSet`，设置页按钮/选中环/勾选环立即采用新强调色并弹出“强调色已更新为 #XXXXXX”。自动化：`verification\probe-personalization-color.ps1` 点橙色后 `AccentColor=0xFF1050CA`、`ColorizationColor=0xC01050CA`，日志 `accent=set rgb=#CA5010 accent_ok=true colorization_ok=true`，截图 `target\recycle-hidden-personalization-color-accent-orange.png`。
- **透明效果 / 任务栏强调色**：页面“透明效果”开关读写 `Themes\Personalize\EnableTransparency`，“在“开始”和任务栏上显示强调色”开关读写 `ColorPrevalence`，均广播 `ImmersiveColorSet`、Toast 与日志；自动化点击得到透明效果 `1→0→1`、任务栏强调色 `0→1→0`，测后恢复原值。透明效果对已运行宿主任务栏材质的实时热重载仍待 #162 后续。
- **门禁**：全工作区 `cargo test --workspace --no-fail-fast` **313 passed + 1 ignored / 0 failed**（`target\test-color-workspace.log`），Clippy 0 源码警告（`target\clippy-color-workspace.log`）；安装包待 #166 重建。

## 30. 2026-12-23 存储感知真实开关与清理期限验收（#162 部分）

- **存储感知**：设置 → 系统 → 存储应显示真实“存储感知”开关，读写 `HKCU\Software\Microsoft\Windows\CurrentVersion\StorageSense\Parameters\StoragePolicy\01` 并 Toast/日志；下方“临时文件清理期限”“回收站保留期限”胶囊分别读写同键 `256`/`128`，点击按 1/7/14/30/60/90 天循环并即时显示新值。
- **自动化**：`verification\probe-storage-sense.ps1` 实测初始 `on=1 cleanup=30 recycle=30`，开关 `1→0→1`，两项期限 `30→60`，日志 `toggle=storage-sense value=false/true`、`storage-sense=cleanup-days value=60`、`storage-sense=recycle-days value=60`，截图 `target\recycle-hidden-storage-sense-before.png`/`-off.png`/`-cleanup-60.png`/`-recycle-60.png`；`finally` 恢复原值 `1/30/30`。
- **门禁**：全工作区 `cargo test --workspace --no-fail-fast` **313 passed + 1 ignored / 0 failed**（`target\test-storage-workspace.log`），Clippy 0 源码警告（`target\clippy-storage-workspace.log`）；一键立即清理/下载文件夹清理及安装包（#166）待后续。

## 31. 2026-12-23 新批安装包（#160/#162/#165/#166）

- 全工作区测试 313 passed + 1 ignored / 0 failed、Clippy 0 源码警告；安装包 99,795,403 字节，SHA-256 `13B44F48765D65B88EBCA209065A417261AD4E9CB429F98C3C6B9005D83FF0F3`。
- 远端 TEST-PC 安装至 `<test-root>\test-r481`，实测隐私三开关、游戏捕获开关、任务栏“共享任何窗口”胶囊均写真实注册表并即时刷新；恢复注册表与清理进程完成。
- 限制：原 Win10 远端环境未在线，本轮远程复测平台为 TEST-PC Build 26300。

## 32. 2026-12-23 任务栏托盘图标拖回隐藏区验收（#175）

- **操作**：右下角任务栏可见托盘图标按住左键向上拖出任务栏，隐藏图标浮层应自动展开；继续拖入浮层后松手，该图标从任务栏消失并出现在浮层内，重启宿主后偏好保持；拖出后不落入松手（取消拖动）时自动展开的浮层应自动收起。
- **自动化**：`verification\probe-tray-drag-back.ps1` 在主机隐藏桌面与远端 TEST-PC 实机均通过（`BEFORE visible=[100,101] overflow_visible_before=False` → `AFTER visible=[100] open_via_drag=True drag_open_event=True drag_end_hidden=True hidden_ok=True overflow_visible_after=True`）；原 `hidden-tray-interaction-test.ps1` 的 `TEST_A_SUMMARY` 14 项全 True（既有 `taskbar_btn_click_ok=False` 记录于 `target\tray-interaction-regress2.txt`）。
- **门禁与产物**：全工作区 313 passed + 1 ignored / 0 failed，Clippy 无源码警告；安装包 99,797,451 字节 / SHA-256 `EEA64FEA89CDB5C85CA9D489401C501582DB76DB0068C6A6CB6F3101662F6A52`（`<已移除的下载链接>`）；远端安装 `<test-root>\test-dragback` EXIT=0。
- **剩余差异**：`MMTaskbarMode` 多显示器应用显示位置/二级任务栏应用按钮、隐藏区拖回任务栏按落点插入、原生输入托盘图标与深层设置项（`#94`）。

## 33. 2026-12-23 多显示器任务栏应用模式与拖回落点插入验收（#176）

- **设置**：设置 → 任务栏 → “多个显示器上的任务栏应用”循环切换 所有任务栏 / 主任务栏和窗口所在的任务栏 / 仅窗口所在的任务栏，写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\MMTaskbarMode`（0/1/2）并 Toast；任务栏约 250ms 内热更新，模式 2 下主/副任务栏均只显示本屏窗口组，模式 1 主任务栏显示全部、副任务栏只显示本屏窗口，模式 0 全部任务栏显示固定项+本屏窗口。
- **拖回插入**：将隐藏区图标拖到任务栏可见区特定图标中心松手，插入该索引位而非固定末尾；`hidden-tray-interaction-test.ps1` 断言 `order_ok=True magenta.x < cyan.x` 且 `back_visual=True`。
- **自动化**：`verification\probe-mm-taskbar-apps.ps1` 主机隐藏桌面通过（`init_log=True hot_mode2_ok=True mode2_visual_changed=True (1010 px) mode1_hot_ok=True back_hot_ok=True back_visual_similar=True`），`finally` 恢复 `MMTaskbarMode=missing`；远端 TEST-PC 新包实机通过（双任务栏 `primary=true/false` 日志，`center_diff_px=750`，`RESTORED had=False value=missing`）。全工作区 **314 passed + 1 ignored / 0 failed**，Clippy 无源码警告。
- **产物**：`dist\WinShell-Installer.exe` 99,810,251 字节 / SHA-256 `1B986FEFDA678BA17F4318B832DAC8BF1C345C79DA78F1041A16BF8B2FE66DFB`（`<已移除的下载链接>`）；远端安装 `<test-root>\test-mm` EXIT=0。
- **已知项/剩余**：旧完整托盘回归 `FLASH_FINAL_SUMMARY taskbar_btn_click_ok=False` 与 `restart_order=False` 为既有项；原生输入托盘图标、继续(Xdr)、深层设置页留 `#94`。

## 34. 2026-12-23 WinShell Island 顶部灵动岛验收（#177）

- **启动**：从安装目录运行 `win-island.exe`（或 `--tab music|search|calendar|notes|shelf|controls|tasks|tools`），顶部居中显示胶囊时钟；鼠标悬停展开 766×563 卡片，离开自动收起；点击“已固定”后保持展开，点击“收起”恢复胶囊；全屏应用前台时自动隐藏，退出全屏无焦点恢复。
- **功能检查**：音乐页读取 SMTC 当前曲目并可播放/暂停/切歌/刷新；搜索页支持开始菜单快捷方式、内置项、最近项与剪贴板历史；日历页月历与自然语言提醒；便签即时保存；暂存架支持选择文件和拖入文件、复制/移动导出；快速控制读写真实音量/静音/亮度/Wi‑Fi/蓝牙（不支持的硬件显示不可用）；任务页显示 CPU/内存前 8 行；工具页可触发截图、查看快捷键、切换全屏自动隐藏。数据保存于 `%LOCALAPPDATA%\WinShell-RS\island\data.json`（`WIN_SHELL_ISLAND_DIR` 可覆盖）。
- **自动化**：`verification\probe-win-island.ps1` 在主机与远端 TEST-PC 隐藏桌面均通过：`COLLAPSED 326×51`、`HOVER_EXPAND 766×563 opened=True`、`HOVER_COLLAPSE 326×51 collapsed=True`、8 个 TAB 均 `766×563 opened=True boot_log=True`、`NOTES_SEEDED opened=True data_kept=True`、`FULLSCREEN hidden=True hidden_log=True restored=True restored_log=True`；远端日志 `<test-root>\test-island-final\island-probe.log`。
- **门禁与产物**：全工作区 **320 passed + 1 ignored / 0 failed**（`target\test-island-final-workspace.log`），Clippy 0 源码警告（`target\clippy-island-final-workspace.log`）；安装包 **123,017,286 字节** / SHA-256 `6DCDA618EC9856EE053C545E68B0B46D88EC8B841E292328BC6002A8E6FECAD2`（`<已移除的下载链接>`），`--list` 13/13，远端安装 `<test-root>\test-island-final\app` EXIT=0。
- **已知边界**：隐藏桌面 `BitBlt` 截屏返回 `0x80070005`，真实活动桌面截图产物需人工复核；同步歌词 UI/格式转换/逐应用音量/NPU 等 PixelPerch 高级项未实现；无快捷方式和自启动（#117 约定）。

## 35. 2026-12-23 托盘 GUID/v4 兼容、桌面右键完整菜单与悬停预览同步验收（#178–#180）

- **托盘应用**：使用 GUID 注册且 `NIM_SETVERSION` 省略 `NIF_GUID` 的托盘程序，左键应打开主窗口，右键应在光标位置弹出程序菜单；自动化 `hidden-guid-tray-test.ps1` 主机/远端均 `APP_OPEN=True`、`CONTEXT_MENU=True`、`CONTEXT_V4=True`。
- **右键菜单**：桌面空白右键显示 Win11 精简菜单，选择末项“显示更多选项”弹出真实 Shell 完整菜单并包含 Git/NVIDIA 或 Grok Build/TRAE 等第三方注册项；Win10（build<22000）直接显示真实 Shell 菜单；多选菜单项（打开/删除/属性 N 个项目）由单测覆盖。
- **悬停预览**：悬浮任务栏窗口按钮显示完整窗口缩略图，打开/跟随移动平滑动画，标题与捕获画面约 180–220ms 周期刷新；`hidden-preview-test.ps1` 主机/远端均 `RESULT_PREVIEW_HOVER_CLOSE_END=True`。
- **门禁与产物**：全工作区 322 passed + 1 ignored / 0 failed（`target/test-batch178.log`），Clippy 无源码警告（`target/clippy-batch178.log`）；安装包 123,056,663 字节 / SHA-256 `3E2A3BE529273026CDDAAC42CDB8B6E7AA76E4EF41928CEB2B50967CB84D553F`（`<已移除的下载链接>`，13/13），远端 `<test-root>\test-align178\app` EXIT=0。
- **边界**：远端 TEST-PC 注册表 ProductName=Windows 10 Pro 但 Build=26300（26H2），真实 build<22000 的 Win10 直显分支待可用 Win10 机器人工复核；隐藏桌面无法注入真实 Ctrl 键态，多选 Ctrl+点击需人工桌面复核。

## 36. 2026-12-24 登录启动项、任务管理器合并展开与启动页右键验收（#181–#184）

- **#183 重启后托盘自启动**：重启进入桌面后，原 Explorer 负责的 `Run`/`RunOnce`/启动文件夹/打包启动任务应由 WinShell 宿主执行；禁用项（`StartupApproved` 奇偶位）跳过，`RunOnce` 成功后删除。自动化 `verification\hidden-startup-launch-test.ps1` 使用 GUID 托盘夹具，在 debug 与 release 宿主均得到 `ENABLED_LAUNCHED=True`、`DISABLED_SKIPPED=True`、`FIXTURE_TRAY_REGISTERED=True`、`DISABLED_FIXTURE_NOT_LAUNCHED=True`、`RESULT_STARTUP_LOGIN_LAUNCH=True`；测后临时 Run/Approved 值已清理。说明：真实重启 `userinit.exe` 触发路径、RunOnce 删除与打包应用激活尚无端到端夹具，需真机重启复核。
- **#181 任务管理器合并**：打开任务管理器进程页，多进程应用默认只显示一条聚合行（行尾 chevron ▸，如 `multi-window-fixture (2)`）；点击 chevron 或右键“展开”显示全部子进程并缩进，刷新期间保持展开；应用退出重开后恢复默认折叠。`verification\hidden-taskmgr-ui-test.ps1` 在 debug/release 均通过并留存 `taskmgr-processes-collapsed.png`/`taskmgr-processes-expanded.png`。
- **#184 启动应用页右键**：启动应用页右键任意行会先高亮该行并弹出菜单，首项按状态显示“禁用/启用”，另有“打开文件所在位置”“属性”；点击首项直接切换状态并写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run`。自动化得到 `MENU_DISABLE_REGISTRY_DISABLED=True`、`MENU_ENABLE_REGISTRY_ENABLED=True`、`RESULT_TASKMGR_CONTEXT_MENU=True`，测后清理临时启动项。
- **#182 附加与门禁**：启动应用页四个列头可点击排序并显示 ▲/▼/⇅（默认名称 A→Z）。全工作区 **326 passed + 1 ignored / 0 failed**（`target\test-batch181.log`），Clippy 0 源码警告（`target\clippy-batch181.log`）。
- **产物与边界**：安装包 **123,123,735 字节** / SHA-256 `D446FEB68B706FEAC1F2FCA31FA284039E88976391935FA2C618EA987C90F229`（`<已移除的下载链接>`，13/13）。远端 TEST-PC 离线未复测；启动影响列仍为“未测量/无”占位。

## 37. 2026-12-24 旧版本覆盖升级与旧清单卸载验收（#185）

- **旧版清单识别**：旧版本 `.winshell-install-manifest.tsv` 缺少 `win-island.exe` 等后加文件记录时不得再报“清单损坏/缺少组件文件记录”；正常进入安装/卸载流程。已有记录的哈希、文件名、组件归属、接管项/服务/快捷方式仍严格校验，非法记录仍拒绝。
- **旧版卸载**：在旧版本安装目录（含完整旧清单）运行新安装包执行卸载，应成功停止/恢复接管、删除 12 个旧文件、删除清单；若卸载后目录为空应一并删除。自动化已用真实旧目录副本（去掉 takeover/service 行）验证 `--uninstall` 退出码 0；带接管项的真实 UAC 恢复未在本机活动桌面强制执行。
- **覆盖升级**：直接运行新安装包覆盖旧安装目录并保持组件与接管项勾选：在还原点后自动恢复旧接管→停旧进程→复制新文件→写入含 `win-island.exe` 哈希的新清单→重新接管；仅保留一次系统还原点与新的接管备份。本地副本验证 `--silent --components all` 覆盖升级退出码 0、`win-island.exe` 存在且清单含记录；真实已接管在线升级待实机确认。
- **进程隔离**：其他目录运行的 WinShell 进程不再阻止当前目标目录安装/卸载；目标目录内同名进程仍阻止并提示关闭。
- **门禁与产物**：win-installer 51 passed；全工作区 **330 passed + 1 ignored / 0 failed**，Clippy 0 源码警告。最终安装包 **123,136,620 字节** / SHA-256 `747FDE48B60AB35EE68F33C9E19603FDC11B985538912B2F2A053783081B3F74`，13/13。

## 38. 2026-12-24 桌面与文件管理器默认原生完整 Shell 右键菜单验收（#186）

- **桌面背景**：在桌面空白处右键应直接弹出完整原生 Shell 菜单（桌面上可见“新建”“显示设置”“个性化”及已注册的 Git/NVIDIA/WinShell 等第三方项），不再先出现只有排序/刷新的自绘精简菜单。自动化 `hidden-native-context-menu-test.ps1` 与 `hidden-desktop-menu-test.ps1` 均通过（`RESULT_NATIVE_CONTEXT_MENU=True`、`RESULT_DESKTOP_SHELL_MENU=True`）。
- **桌面文件与多选**：右键桌面文件应直接弹出完整菜单，含“打开方式”“发送到”“属性”以及压缩/安全等第三方项；多选后右键应包含全部选中项命令（双文件多选菜单构建与“复制文件地址”调用由 `multi_item_shell_menu_builds_and_invokes_copy_path` 自动化验证）。
- **WinShell 文件管理器**：普通文件夹内右键文件行应弹出完整原生 Shell 菜单；空白处右键应弹出当前文件夹背景菜单（含“在终端中打开”、Git、新建、属性等，目标目录为当前文件夹）；列头菜单与回收站/此电脑等特殊页保持原自绘菜单。原生失败时自动回退内置菜单并显示原因。
- **门禁与产物**：全工作区 **332 passed + 1 ignored / 0 failed**（`target\test-shell-menu-workspace.log`），Clippy 0 源码警告（`target\clippy-shell-menu-workspace.log`）。新安装包 `dist\WinShell-Installer-186.exe` **123,145,836 字节** / SHA-256 `6BAE540A0565D28B91531FE2EF7C7529B2D0423B4B82528D5A2371EC13381D20`（`<已移除的下载链接>`，13/13）；`dist\WinShell-Installer.exe` 构建时被运行中安装器（PID 11560）占用，待关闭后可将新包覆盖为正式文件名。边界：隐藏桌面合成 Ctrl 多选未能真实选中两项，多选命令由单测覆盖；远端 TEST-PC 未复测。

## 39. 2026-12-24 安装器系统还原点创建与继续安装验收（#187）

- **还原点创建不再误判**：旧版卸载后安装新版本，点击“开始安装”后应顺利通过还原点阶段并完成安装，不再出现“系统未在还原点列表中返回本次创建的记录（…）；HRESULT=0x80131501”。安装器现直接调用 `SRSetRestorePointW`（带 COM 初始化与 BEGIN/END 事务），以 API 返回 `TRUE && nStatus==0 && sequence>0` 判成功，不再以 `Get-ComputerRestorePoint` 列表轮询阻断。
- **提权辅助与注册表恢复**：自动化已用 release helper 提权验证返回 `OK|44|WinShell-RS 安装前自动还原点 2026-12-24 10:36:57`，完成后 `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\SystemRestore\SystemRestorePointCreationFrequency` 恢复为不存在；release 安装包 `--silent --components files --dir <临时目录>` 退出码 0，日志显示“已创建系统还原点 #44…”并继续到 `[100/100] 安装完成`（`target\installer-restorepoint-silent.log`）。
- **门禁与产物**：win-installer 53 passed；全工作区 **334 passed + 1 ignored / 0 failed**（`target\test-restore-point-workspace.log`），Clippy 0 源码警告（`target\clippy-restore-point-workspace.log`）。最终安装包 `dist\WinShell-Installer.exe` **123,144,721 字节** / SHA-256 `4D609648CC96780822617081ADC0B50552A82D02F03B31DC5243858CCAF0DA36`（13/13），版本副本 `dist\WinShell-Installer-187.exe`（`<已移除的下载链接>`）。
- **说明**：当前测试机管理员侧 `Get-ComputerRestorePoint` 返回 0 条、`vssadmin list shadows` 无条目，Windows 系统保护未保存可枚举快照；安装器按 API 返回继续而不是中止。若需要实际可回滚还原点，请先在“系统属性 → 系统保护”为系统盘启用保护并确认已分配卷影存储。

## 40. 2026-12-24 桌面与文件管理器背景原生完整右键菜单验收（#188）

- **桌面背景**：空白处右键应出现“查看”“排序方式”“刷新”“粘贴”以及原有第三方项（Git GUI/Open Git Bash/在 WinShell 中打开/NVIDIA App/新建/显示设置/显示管理/个性化）；“查看”含超大/大/中/小图标（Win10 桌面按 raw 菜单隐藏不支持的超大图标）及自动排列/对齐到网格；“排序方式”含名称/大小/项目类型/修改日期及递增/递减，当前选项带勾选；剪贴板无文件时“粘贴”灰置，有文件时可粘贴到桌面。
- **文件管理器背景**：普通文件夹空白右键应出现“查看”（含列表/详细信息/平铺）、“排序方式”（名称/修改日期/类型/大小及递增/递减）、“刷新”、终端/Git/新建/属性等；“粘贴”按剪贴板状态启用。列头右键新增按名称/修改日期/类型/大小与递增/递减排序。
- **自动化证据**：`cargo test --workspace --no-fail-fast` **336 passed + 1 ignored / 0 failed**（`target\test-menu-188.log`），Clippy 0 源码警告（`target\clippy-menu-188.log`）；新增 `background_menu_action_uses_stable_host_ids` 与 `prepare_background_menu_rebuilds_view_sort_and_keeps_customize`。release 隐藏桌面探针输出 `target\native-menu-188\`：桌面背景 16 项、文件夹背景 18 项，菜单树核对勾选/禁用状态，`DESKTOP_BACKGROUND_NATIVE=True`、`FILES_BACKGROUND_NATIVE=True`、`DESKTOP_ITEM_NATIVE=True`、`FILES_ITEM_NATIVE=True`。
- **产物**：`dist\WinShell-Installer.exe` **123,177,432 字节** / SHA-256 `268F9F48E744B21F29267850CC92392AC51D294D4578E4F26109C0FCC3FC73EF`（`--list` 13/13），版本副本 `dist\WinShell-Installer-188.exe`（`<已移除的下载链接>`）。
- **边界**：回收站/此电脑特殊页与列头保留自绘菜单（列头已补排序）；隐藏桌面合成点击无法驱动原生菜单跟踪循环，命令动作分派由单测覆盖；远端 Win10 本轮无在线环境未复测；`#94` 保留。


## 41. 2026-12-24 开始菜单秒开与无图标重载验收（#189）

- **登录后首次点开始**：重新登录或安装完成后由宿主 `ensure_start_prewarmed` 启动的隐藏 `win-start` 应已常驻；点击任务栏开始/Win 键，菜单应在约 15ms 首个抓帧即显示完整固定项与全部应用/分类真实图标，不再经历黑帧、彩色首字母占位块或图标逐个替换。任务管理器/Alt-Tab 中不应出现可见的空白“开始”窗口。
- **再次打开与搜索**：关闭后再次打开复用同一托盘进程并保持 5–15ms 热显示；搜索按钮与登录后立即点击不丢失、不暗开主页顶替搜索页。
- **缓存与隔离**：默认缓存位于 `%LOCALAPPDATA%\win-shell-rs\start-cache`；应用增删/快捷方式或目标图标更新后后台重扫与 mtime 键自动刷新。可用 `WIN_SHELL_START_PREWARM=0` 关闭预热、`WIN_SHELL_START_CACHE_DISABLE=1` 关闭缓存做对照。
- **自动化**：`cargo test --workspace --no-fail-fast` **340 passed + 1 ignored / 0 failed**（`target\test-start-warm.log`），Clippy 0 源码警告（`target\clippy-start-warm.log`）；探针 `warm-hidden-probe.ps1` 空缓存 7s、磁盘缓存 1s/1.5s 与生产参数 `--tray --no-tray-icon --hidden` 均在 `WM_TOGGLE_START_AT` 后 15ms 抓帧完整。
- **产物与边界**：`dist\WinShell-Installer.exe` **123,213,329 字节** / SHA-256 `EFDC898F70BF56411EEB018754B0791CA791BC3B44BB8EAAB8888E035A47B109`（`--list` 13/13），版本副本 `WinShell-Installer-189.exe`。独立直接启动未预热仍会短暂显示占位约 1.2s；安装后需覆盖安装并重登录验证宿主确实拉起隐藏预热进程，当前未在活动桌面强制执行。


## 42. 2026-12-24 托盘 Tauri/tray-icon 应用打开与右键菜单验收（#190）

- **Microsoft Rewards / Tauri 托盘**：在 WinShell 托盘中左键点击 Microsoft Rewards（或任何使用 tray-icon legacy v0、回调内调用 `Shell_NotifyIconGetRect` 的应用），应能打开其主窗口；右键应弹出其原生上下文菜单，位置靠近图标上方。
- **溢出区与可见区**：图标无论固定在任务栏托盘区还是位于 `^` 溢出层，点击前已记录屏幕锚点，关闭溢出层后异步回调仍可拿到有效 GetRect 矩形；未知图标查询仍返回失败而不是伪造矩形。
- **自动化证据**：GetRect 探针 `hr=0x00000000 rect=-12,-12,12,12`；`verification/tauri-tray-fixture.exe` + release 宿主隐藏桌面：左键 `CALLBACK raw=0x0201/0x0202` → `OPEN visible=True`；右键 `0x0204/0x0205` → `MENU_SHOWN visible=True`；新增 2 项单测；全工作区 **342 passed + 1 ignored / 0 failed**（`target\test-190.log`），Clippy 0 源码警告（`target\clippy-190.log`）。
- **产物与边界**：`dist\WinShell-Installer.exe` **123,231,249 字节** / SHA-256 `A9F7923F2E5E944E9EEE751675D5F3245F80CD076B7563CBA721495D5D5853BE`（`--list` 13/13），版本副本 `dist\WinShell-Installer-190.exe`。需覆盖安装/重新登录后生效；真实 Rewards 单实例与运行中桌面冲突，由等价 legacy v0 fixture 端到端验证。


## 43. 2026-12-24 安装器不弹出原版开始菜单验收（#191）

- **安装过程**：点击安装后进度到“正在检查原版开始菜单固定布局...”时，不应自动弹出 Windows 原版开始菜单、不应出现输入法/焦点跳变；若用户原本已打开原生开始菜单，可静默读取其固定磁贴且安装器不会主动发送 Esc 关闭它。
- **异常处理**：开始菜单未打开时立即跳过并继续接管；PowerShell 脚本异常、超时（>6s）或冲突时只记录日志并继续安装，不阻塞、不覆盖已有有效原版布局快照。
- **自动化证据**：脚本 Windows PowerShell 5.1 实测 562ms 返回 `SKIP=shell_tray_owner_is_win-shell-host`，预置 Sentinel 快照保持不变；新增 `native_start_capture_never_injects_keyboard_or_opens_start` 单测；win-installer **54 passed**，全工作区 **343 passed + 1 ignored / 0 failed**（`target\test-191.log`），Clippy 0 源码警告（`target\clippy-191.log`）；隔离目录静默安装与卸载退出码 0。
- **产物与边界**：`dist\WinShell-Installer.exe` **123,231,995 字节** / SHA-256 `59DE9A0DF9B29BFDCE0059235FCC06FCF924562463AD4F7C634C908984B9F61F`（`--list` 13/13），版本副本 `dist\WinShell-Installer-191.exe`。原生 Explorer 未打开开始菜单时不再探测原版固定顺序，改由 win-start 默认或既有列表回退。

## 44. 2026-12-24 开始菜单拼音分组与资源管理器可选导航验收（#192–#194）

- **开始菜单首页**：打开开始菜单，顶部为已固定；下方“全部”区的中文应用应按拼音首字母分组，`A/B/C/…/H/J/…` 各占一段并按 8 列网格（或单列列表）向下排布，不再把所有中文应用堆在 `#`。自动化：`group_apps_by_initial_uses_pinyin_and_native_order` 断言 `HUAWEI, 画图, 火绒安全实验室` 与 `计算器, 记事本, 嘉立创下单助手, 截图工具` 顺序；`target/start-26h2/home-release.png`/`view-list.png` 实拍核对。
- **无 WSL 机器**：资源管理器/此电脑左栏不应出现 `Linux` 行或空白白色占位，只保留主文件夹、图库、快速访问目录、此电脑、网络；`target/nav-193/release-no-wsl.png` 验证。
- **有 WSL 机器**：`Linux` 行显示企鹅图标，展开列出已注册发行版，点击发行版进入对应 `\\wsl.localhost\<发行版>`/`\\wsl$\<发行版>`；`target/nav-193/with-wsl.png` 与 `with-wsl-expanded.png`（夹具 `Ubuntu-24.04`）验证。
- **Windows 10 兼容**：Build < 22000 不显示主文件夹/图库；Build < 22621 不显示图库；无 Home/Gallery 时顶部分隔线隐藏；`target/nav-193/win10-no-wsl.png`（`WIN_SHELL_FILES_NAV_BUILD=19045`）验证。
- **门禁与产物**：全工作区 **346 passed + 1 ignored / 0 failed**（`target/test-192.log`），Clippy 0 源码警告（`target/clippy-192.log`）；`dist/WinShell-Installer.exe` **123,200,365 字节** / SHA-256 `5C66B2D2406B7CA9B35AFC0CDEAC740A3579B0E82FBCEDAF80DDBD3DF61249AA`（`--list` 13/13），版本副本 `dist/WinShell-Installer-192.exe`（`<已移除的下载链接>`）；隔离目录安装/卸载 tools 均退出码 0。边界：远端 Win10 离线未实机复测；WSL 子项真实路径打开需在装有发行版的机器人工复核；`#94` 保留。

## 45. 2026-12-24 远端 Win10 实测与 WSL 图标验收（#195）

- **开始菜单分栏（Win10）**：在真实 Win10 build 20348 隐藏桌面运行 `win-start.exe --stay-open`（隔离 Start Menu 中文夹具），首页“已固定”下方“全部”应按 `#`、`A`、`B`、`C`、`D` 分栏向下排列；远端截图 `verification/win10-195/start-home.png` 已核对。
- **资源管理器无 WSL（Win10）**：真实 Win10 且无 Lxss 注册时，左栏不应出现 `主文件夹`、`图库`、`Linux`；仅显示快速访问（桌面/下载/文档/图片/音乐/视频）、此电脑、网络。远端截图 `verification/win10-195/files-nix0-win10.png` 已核对。
- **资源管理器有 WSL 夹具（Win10）**：`WIN_SHELL_WSL_DISTROS=Ubuntu-24.04` 时 Linux 行显示企鹅图标，展开后发行版子项同样显示企鹅图标，不出现空白页/通用文件夹占位；远端截图 `verification/win10-195/files-wsl-win10.png`、`files-wsl-expanded-win10.png` 已核对。
- **门禁与产物**：全工作区 **347 passed + 1 ignored / 0 failed**（`target/test-195.log`），`win-files` 7 passed；`dist/WinShell-Installer.exe` **123,200,852 字节** / SHA-256 `41C4C86E67E3F67EC1FC3F4CCE38098AEAB9DAD84343F1E326D2150F854BD1B7`（`--list` 13/13），版本副本 `dist/WinShell-Installer-195.exe`（`<已移除的下载链接>`）；隔离 tools 安装/卸载退出码 0。
- **边界**：远端 Server 2022 无真实 Lxss 发行版，发行版子项路径打开需在有 WSL 的机器复核；中文拼音分组以中文 `.lnk` 夹具实测；Clippy 本轮未重跑。

## 46. 2026-12-24 Windows 原生通知中心验收（#196）

- **真实 Toast 横幅**：使用 Windows PowerShell 5.1 WinRT `ToastNotificationManager.CreateToastNotifier("WinShell.NotifyTest").Show()` 发出 `ToastGeneric` 通知，WinShell 隐藏桌面应在右下角显示 382×118 圆角横幅（来源、时间、标题、两行正文、右上角 `×`），约 220ms 自右向左滑入并淡入；真实探针 `target\notifications-196\real-banner.png` 已核对。
- **通知中心列表**：任务栏时钟/铃铛打开“通知与日历”，通知行应显示应用图标、来源、时间、标题、正文与单条 `×`，标题栏显示总通知数、勿扰与清除全部；超过 3 行时列表可滚动查看更早通知。截图 `target\notifications-196\panel-with-native.png`、`real-panel.png` 已核对。
- **交互**：点击横幅正文应激活/打开对应应用并移除通知；点击右上角 `×` 仅移除不激活（日志 `dismiss id=win:... activate=false`）且写入 dismissed 状态，重启后不复现；勿扰开启时新 Toast 不弹横幅但通知中心仍可见（`panel-dnd.png`）；全屏或系统通知关闭时同样抑制横幅。夹具探针 `RESULT_NOTIFICATIONS_196_OK=True`，真实 WinRT 探针 `RESULT_NOTIFICATIONS_196_REAL_OK=True`，验证后真实 WPN 测试行已清理。
- **门禁与产物**：`win-sysinfo` 通知单测 6 passed；全工作区 **353 passed + 1 ignored / 0 failed**（`target\test-196-workspace.log`）；`dist/WinShell-Installer.exe` **123,409,361 字节** / SHA-256 `811F45F4A5C1177254711D8A9F77022BB19DFCCE19B9D47E540075AB4F841CE8`（`--list` 13/13），版本副本 `dist/WinShell-Installer-196.exe`（`<已移除的下载链接>`）；隔离 tools 安装/卸载退出码 0（`target\installer-196-smoke-*.log`）。
- **边界**：本轮远端 `TEST-VM` 离线，未在远端 Win10/Server 2022 复测；Toast `<action>` 按钮已解析未在横幅/面板渲染；`activationType=background` 回退按 AUMID/协议打开；“清除全部”标记 WinShell 本地已清除状态，不删除系统 WPN 数据库行；Clippy 未重跑。

## 47. 2026-12-24 0.1.96 发布前复核与版本命名验收（#197）

- **版本一致性**：`Cargo.toml`、`tools/*`、`Cargo.lock` 均为 `0.1.96`；安装器清单为 `0.1.96.0`；任务管理器关于页显示 `0.1.96`；安装器标题显示 `WinShell-RS 安装器 v0.1.96`。
- **版本化产物**：`dist\WinShell-Installer-0.1.96.exe`、`dist\WinShell-0.1.96.exe` 与最新别名 `dist\WinShell-Installer.exe` 均存在且 SHA-256 相同：`4D0B9C5B13AD52F181776F31EFFAF4F8D4A67840CE6E7B880FAA1A986BB74094`（123,411,474 字节）。
- **正确性门禁**：`cargo test --workspace` 353 passed + 1 ignored / 0 failed；`cargo check --workspace --all-targets` 通过；`cargo clippy --workspace --all-targets -- -D warnings` 0 警告（已修复 `toast_log` `collapsible_if`）。
- **安全复核**：通知模块只读 WPN 数据库、仅写自身 HKCU 通知键和本地 dismissed 文件；发布代码无网络下载/自更新；安装器清单白名单校验、卸载只删 SHA-256 匹配文件；接管有备份与恢复。
- **安装器与功能烟测**：`--list` 显示 13/13；隔离目录 tools 静默安装/卸载退出码均为 0；通知夹具隐藏探针 `RESULT_NOTIFICATIONS_196_OK=True`。
- **边界**：当前无在线远端 Win10，未做远端实机回归；PE 未嵌入 Win32 `VERSIONINFO`；历史未实现项维持原记录。

## 48. 2026-12-24 0.1.96 最终交付版：原创应用图标与界面清理验收（#198）

- **图标**：9 个业务程序 + 安装器共 10 个 release exe 均嵌入独立原创多尺寸图标；`verify-icons-198.ps1` 结果 `ICON_CHECK=PASS`、图标组 1、可提取 256/48/16px；隐藏桌面启动 `win-taskmgr.exe --page settings` 截图确认标题栏左侧显示专属任务管理器小图标。
- **托盘/任务栏**：`win-start` 托盘窗口通过自身资源 ID 1 加载图标；WinShell 任务栏、进程列表按 exe 路径提取各自图标，避免默认空白/通用图标。
- **任务管理器清理**：侧栏无 `Rust · Win11 26H2 基线`；设置页“外观/行为/关于”仅保留用户可理解信息，关于仅版本 `0.1.96`；性能/启动/用户/服务/应用历史提示去除采样毫秒、WTS/SCM/Win32/ETW/SRUM/IFEO 等实现细节与调试环境变量提示。
- **残留文本**：全源码非测试字符串扫描通过；`win-start`、`win-shell-watchdog` 帮助文本去除 P3/自动化测试/调试用字样；仅保留需显式测试环境变量才触发的安装器测试模式内部日志与未打包的 spike 子工程。
- **测试与构建**：全工作区 353 passed + 0 failed + 1 ignored；Clippy 0 警告；`verify-icons-198.ps1` PASS；`taskmgr-clean-198-probe.ps1` 截图成功；安装器 `--list` 13/13、隔离 tools 安装/卸载退出码 0、目录清理。
- **交付产物**：版本 `0.1.96`，三份产物同哈希，**124,641,753 字节** / SHA-256 `F97FF6090810ED5EE6EC8116CC04E0F24C84F1C685629F5AEBA5CAECCE1796C9`。
- **边界**：PE 未嵌入 Win32 `VERSIONINFO`；历史未实现项不变。

## 49. 2026-12-24 0.1.97 任务栏预览防闪烁与最小化预览验收（#200）

- **版本一致性**：`Cargo.toml`、`tools/*`、`Cargo.lock` 均为 `0.1.97`；`installer.manifest` 为 `0.1.97.0`；构建脚本校验通过。
- **闪烁修复**：`PreviewImageCache` 保留三代图像并叠放渲染，最老一代在第三帧到来后释放；持续刷新窗口新帧异步解码期间旧帧持续可见；三层轮转单测通过。
- **最小化预览**：`hidden-preview-minimized-test.ps1` 连续 3 次 `RESULT_MINIMIZED_PREVIEW=True`：最小化后悬停 `capture ... minimized=true`，抓取帧 280×133 / 源 420×200；亮点 34005/35604，与实时帧 `diff_px=0`；抓帧期间约 1.2s 采样 `IsIconic=True`、正常位置 320,220,740,420 与前台窗口不变；恢复窗口后出现 `live_resume` 且预览保持可见；原窗口保持最小化不反复闪现。
- **普通预览回归**：`hidden-preview-test.ps1` `RESULT_PREVIEW_HOVER_CLOSE_END=True`（悬停显示、移入保持、移出隐藏、关闭窗口、结束应用）。
- **门禁**：全工作区 356 passed + 1 ignored / 0 failed；Clippy `--all-targets -D warnings` 0 警告；安装器 `--list` 13/13，隔离 tools 静默安装/卸载退出码 0 且目录清理。
- **产物**：`dist\WinShell-Installer-0.1.97.exe`、`dist\WinShell-0.1.97.exe`、`dist\WinShell-Installer.exe` 同哈希，**124,639,693 字节** / SHA-256 `B2CE1E01C54C317C88F9CA8D063198615A260599517872B5EA3EB1901FB4B125`。
- **边界**：本轮无在线 Win10 远端实机复测；隐藏桌面无法用 `CopyFromScreen`，通过 `WIN_SHELL_PREVIEW_DUMP_DIR` 抓帧落盘核对像素；同应用 >4 窗口预览上限未改；历史边界不变。

## 50. 2026-12-24 0.1.98 任务栏底部细线修复与无边框窗口客户区对齐验收（#201）

- **版本一致性**：`Cargo.toml`、`tools/*`、`Cargo.lock` 均为 `0.1.98`；`installer.manifest` 为 `0.1.98.0`；构建脚本校验通过。
- **修复内容**：`own_window_metrics` 用 `ClientToScreen` 实测客户区偏移；新增 `align_own_window_client`；任务栏与桌面窗口创建后按物理客户区矩形对齐，四向停靠及高 DPI 单测 `taskbar_physical_rect_flushes_to_each_monitor_edge_including_high_dpi` 通过。
- **边缘覆盖验证**：`hidden-edge-coverage-test.ps1` 在隐藏桌面对 debug/release 宿主依次测试 bottom/top/left/right：四向 `DESKTOP_OK=True TASKBAR_OK=True`、`RESULT_EDGE_COVERAGE=True`；bottom 任务栏 client `(0,1392)+2560×48` 底边 1440、desktop client `(0,0)+2560×1440`，屏幕最末行不再留空；证据 `target\edge-201\edge-coverage.log` 与 `edge-coverage-release.log`。
- **门禁**：全工作区 357 passed + 1 ignored / 0 failed；Clippy `--all-targets -D warnings` 0 警告；安装器 `--list` 13/13，隔离 tools 静默安装/卸载退出码 0 且目录清理。
- **交付产物**：`dist\WinShell-Installer-0.1.98.exe`、`dist\WinShell-0.1.98.exe`、`dist\WinShell-Installer.exe` 同哈希，**124,642,241 字节** / SHA-256 `ECA51CEF580B8A0EF1F828BE6B0982A9315928FED5B6B10FEAC7B67E0CC9AF68`。
- **边界**：隐藏桌面无 `CopyFromScreen`，以实测客户区边界为直接证据；未覆盖当前运行中的旧版桌面进程；远端 Win10 本轮不在线；历史边界不变。

## 51. 2026-12-25 0.1.99 右键连点、回收站空态图标与最小化动画锚点验收（#202–#204）

- **版本一致性**：`Cargo.toml`、`tools/*`、`Cargo.lock` 均为 `0.1.99`；`installer.manifest` 为 `0.1.99.0`。
- **右键菜单连点**：任务栏/桌面/Win+X 与 Shell `IContextMenu` 统一接入 `track_popup_menu_following_right_click`；外部右键关闭返回 0 且右键仍按下 → 等待释放 → 新位置重开同一菜单；`PopupMenuOwner` 取消标记阻止旧菜单与新请求竞态。
- **回收站空态**：`recycle_bin_is_empty` 仅以 `$I*` 项记录判定空/满；孤立 `$R*` 负载不再让桌面图标保持满态；`recycle_bin_is_empty_ignores_orphan_payload_without_item_record` 通过；空/满切换与清空完成会清空图标缓存。
- **最小化/还原**：`TransitionGuard` 在 `ShowWindow(SW_MINIMIZE/SW_RESTORE)` 与 overlay 动画全程保持 DWM 过渡禁用并 flush；隐藏桌面 release 探针验证 `MINIMIZED=True`、`RESTORED=True`、正常位置 `320,220,740,420` 不变、结束后无残留 `WinShellAnimOverlay`（`target\anim-probe-099\run.log`）。真实桌面 DWM 视觉效果待人工复核。
- **门禁**：全工作区 358 passed + 1 ignored / 0 failed；`check --workspace --all-targets` 通过；Clippy 0 警告；安装器 `--list` 13/13，tools 隔离安装退出码 0，默认目录已重新全组件全接管安装为 0.1.99（系统还原点 #53，宿主 PID 31908）。
- **交付产物**：`dist\WinShell-Installer-0.1.99.exe`、`dist\WinShell-0.1.99.exe`、`dist\WinShell-Installer.exe` 同哈希，**124,672,884 字节** / SHA-256 `7DC50BCC9C4A43F44E9943247E3176F322F5B3102376E2269D904857E29C3F11`。
- **边界**：隐藏桌面无交互前景/屏幕 DC，不能模拟真实物理连续右键与 DWM 合成过渡；PE 未嵌 `VERSIONINFO`；历史边界不变。

## 52. 2026-12-25 0.1.100 桌面右键“显示设置/个性化”路由修复验收（#204）

- **版本一致性**：`Cargo.toml`、`tools/*`、`Cargo.lock` 均为 `0.1.100`；`installer.manifest` 为 `0.1.100.0`；构建脚本校验通过。
- **根因与修复**：桌面背景原生 Shell 菜单“显示设置”“个性化”通过 `IContextMenu::InvokeCommand` 调 `ms-settings:`，无 Explorer 时阻塞约 45 秒后报无关联应用。`prepare_background_menu` 仅在桌面背景按本地化标签（显示设置/顯示設定/Display settings、个性化/個人化/Personalize/Personalise）把对应顶层项命令 ID 改写为宿主 ID `0x7D41`/`0x7D42`；`ShellBackgroundAction` 新增 `DisplaySettings`/`Personalize`，host `apply_shell_background_action` 复用 `open_uri` → `settings_launcher::open_settings_uri` 即时打开 WinShell 设置页；`win-files` 同理；文件夹背景和第三方 ID 不改写。
- **单测与门禁**：新增 `desktop_background_host_command_matches_localized_settings_entries` 与 `prepare_background_menu_rewrites_desktop_settings_commands`；全工作区 **360 passed + 1 ignored / 0 failed**（`target\test-0.1.100-workspace-rerun.log`；首轮 clipboard 并发偶发 0x80070005，单独与次轮通过）；`check --workspace --all-targets` 通过（`target\check-0.1.100-workspace.log`）；Clippy 0 源码警告（`target\clippy-0.1.100-workspace.log`）。
- **隐藏桌面 release 探针**：`verification\hidden-desktop-settings-menu-probe.ps1` 真实弹出 0.1.100 release 桌面右键菜单，菜单树中显示设置 id=32065、个性化 id=32066；键盘选中后分别 484ms、261ms 记录 `action=settings label=显示设置 dry_run=true uri=ms-settings:display` 与 `action=settings label=个性化 dry_run=true uri=ms-settings:personalization`，`D204_PROBE_OK`（`verification\hidden-desktop-settings-probe.log`）。
- **安装器与默认升级**：`--list` 13/13（`target\installer-0.1.100-list.log`）；隔离目录 tools 静默安装/卸载退出码 0、空目录清理（`target\installer-0.1.100-{install,uninstall}.log`，还原点 #54）；默认目录在线升级至 0.1.100 全组件全接管（`target\installer-0.1.100-default-upgrade.log`，还原点 #55，宿主 PID 30948，安装主机 hash 与 release 一致）。
- **交付产物**：`dist\WinShell-Installer-0.1.100.exe`、`dist\WinShell-0.1.100.exe`、`dist\WinShell-Installer.exe` 同哈希，**124,682,672 字节** / SHA-256 `602A7C5B16F91B20F6BBC5F4CF018EB7C4BC8C0665E2FBAEE5D39E06E8A8DAEC`。
- **边界**：隐藏探针用 `--dry-run-open` 验证路由日志而非创建真实设置窗口；英文/繁体标签仅单测；未改写“显示管理”等未报告项；PE 未嵌 `VERSIONINFO`；远端 Win10 本轮不在线；历史边界不变。

## 53. 2026-12-25 0.1.101 托盘残影/重复图标清理与剪贴板访问加固验收（#205）

- **版本一致性**：`Cargo.toml`、`tools/*`、`Cargo.lock` 均为 `0.1.101`；`installer.manifest` 为 `0.1.101.0`；构建脚本校验通过。
- **托盘残影/重复**：`prune_stale_icons` 以 `IsWindow(owner_hwnd)` 清理应用被强制结束后的幽灵条目（`owner_hwnd == 0` 保留），接入 `handle_payload` 前、`TrayIconServer::snapshot` 与 host 三处托盘快照；新增 `prune_stale_icons_drops_dead_owner_windows`。隐藏桌面 release 探针 `hidden-tray-prune-probe.ps1` 发送 3 条不同已销毁 owner HWND 的 `NIM_ADD`，每次日志 `icons=1`（`1,1,1`），`D205_TRAY_PRUNE_PROBE_OK`（`target\tray-prune-probe\probe.log`）。
- **剪贴板卡死根因**：`GetOpenClipboardWindow()` 实测为 `GameViewer.exe` PID 25240（网易 UU 远程，`UURemoteClipboard`）持有约 150 秒（10:22:55–10:25:21），期间剪贴板序列号停在 90，任何应用粘贴卡死；WinShell 无持续剪贴板轮询或监听，无法从外部强制其它进程 `CloseClipboard`。WinShell 侧 `win-island` 改为 `GetClipboardSequenceNumber` 门控 + `CF_UNICODETEXT` 格式预检，图片/文件剪贴板不打开、序列号仅在成功读取后消费、开关/点击复制同步重置；设置说明同步更新。后台监控对主动设置位图记录 `open=0`。需用户在 UU 远程关闭剪贴板同步或退出后复测粘贴。
- **门禁**：全工作区 **361 passed + 1 ignored / 0 failed**（`target\test-0.1.101-workspace.log`）；`check --workspace --all-targets` 通过（`target\check-0.1.101-workspace.log`）；Clippy 0 源码警告（`target\clippy-0.1.101-workspace.log`）；安装器 `--list` 13/13（`target\installer-0.1.101-list.log`），隔离 tools 静默安装/卸载退出码 0 且空目录清理（还原点 #56）；默认目录升级至 0.1.101 全组件全接管（`target\installer-0.1.101-default-upgrade.log`，还原点 #57，宿主 PID 31332，安装主机 hash 与 release 一致）。
- **交付产物**：`dist\WinShell-Installer-0.1.101.exe`、`dist\WinShell-0.1.101.exe`、`dist\WinShell-Installer.exe` 同哈希，**124,690,939 字节** / SHA-256 `D3A6D99ADA992C76900C45E24DD866369D0120AD5EBF8B1ABE017023805F8269`。
- **边界**：剪贴板卡死主因为外部 UU 远程进程持锁，WinShell 无法强制释放；未改动或退出用户远程会话；灵动岛窗口未在隐藏桌面整体启动验证；PE 未嵌 `VERSIONINFO`；远端 Win10 本轮未复测；`#94` 保持。

## 54. 2026-12-25 0.1.102 资源管理器右键菜单动作闭环与属性修复验收（#206）

- **版本一致性**：`Cargo.toml`、`tools/*`、`Cargo.lock` 均为 `0.1.102`；`installer.manifest` 为 `0.1.102.0`；构建脚本校验通过。
- **菜单动作闭环**：`win-files` 背景菜单查看（列表/大图标）、自动排列、对齐网格、按大小/递减排序、刷新、属性、自定义文件夹、授予访问权限、新建文件夹/文本文档、两次“撤消 新建”、在 WinShell 中打开、条目单选/多选删除与背景“撤消 删除”均有真实结果；`hidden-files-menu-actions-probe.ps1` 修正“撤消”首字编码后通过。
- **属性修复**：条目右键“属性”原弹“此项目的属性未知”，新增 `ShellItemAction::Properties` 与 `ITEM_CMD_PROPERTIES=0x7D52`，规范动词优先并在两条原生菜单路径拦截为宿主动作（单选 `win_sysinfo::show_properties`、多选 `win_fs::show_multi_properties`）。多选属性无窗口修复 COM 父目录指针误判与 STA 线程过早退出，消息泵保活至合并属性 `#32770` 关闭（上限 600 秒）。
- **隐藏桌面实测**：`hidden-files-menu-actions-probe.ps1`、`hidden-files-item-undo-probe.ps1`、`hidden-files-multiselect-undo-probe.ps1`、`hidden-files-item-actions-probe.ps1` 全部通过，单选属性 474×648、多选合并属性（2 个文件，0 个文件夹）425×648、删除快捷方式恢复与多选删除撤消（已还原 2 个项目）均有窗口截图。0.1.102 release 下 `hidden-desktop-settings-menu-probe.ps1` 重跑 `D204_PROBE_OK`。
- **远端 TEST-PC**：包 SHA-256 一致；隔离 `files` 组件（不接管）隐藏桌面通过单选删除/撤消、框选多选删除/撤消、单选属性、创建快捷方式与聚焦多选属性（425×648）；背景菜单动作全通过，“在 WinShell 中打开”因隔离安装未注册 Shell 动词按预期不出现；整段 item-actions 在远端慢 Shell 下与“外部立即删除快捷方式”竞态，聚焦多选属性后通过。完成后卸载并删除测试目录。
- **门禁**：全工作区 **364 passed + 1 ignored / 0 failed**（`target\test-0.1.102-workspace.log`）；`check --workspace --all-targets` 通过（`target\check-0.1.102-workspace.log`）；`win-fs` 42 passed / 1 ignored；release 无新增 warning；安装器 `--list` 13/13（`target\installer-0.1.102-list.log`），隔离 tools 安装/卸载退出码 0 且空目录清理（还原点 #59）。
- **交付产物**：`dist\WinShell-Installer-0.1.102.exe`、`dist\WinShell-0.1.102.exe`、`dist\WinShell-Installer.exe` 同哈希，**124,770,101 字节** / SHA-256 `18F494FDE106A4C3B510CDA9568097DC617C76C609639A5FD422C39ED14047A7`。
- **边界**：远端 TEST-PC 当前实际为 Windows 11 26300 而非 Win10/Server 2022；本机活动桌面未覆盖安装；第三方原生动词（复制文件地址/打开方式/发送到/压缩等）仅核对菜单结构，未点击剪贴板类；`show_multi_properties` 依赖 `#32770` 且上限 600 秒，跨父目录多选未专门处理；桌面宿主“撤消”仍为空；PE 未嵌 `VERSIONINFO`；`#94` 保持。

## 55. 2026-12-25 0.1.102 文件夹/文件拖入回收站删除修复验收（#207）

- **版本一致性**：按用户要求版本号保持 `0.1.102` 未递增；`Cargo.toml`、`tools/*`、`Cargo.lock`、`installer.manifest` `0.1.102.0` 均未修改并通过构建脚本校验。
- **修复范围**：① `win-shell-host` 桌面图标释放命中回收站图标边界时调用 `win_fs::delete_to_recycle_bin`，同步桌面条目、选中、图标缓存与回收站空/满状态；② 桌面根元素 `.on_drop::<ExternalPaths>` 对外部 OLE 落点命中回收站图标执行同一删除，其它桌面位置忽略；③ `win-files` 已打开回收站页面接收外部拖入删除刷新，`begin_external_drag` 的 COPY 分支观察文件系统，来源消失提示“已移动 N 个项目”；④ `win-fs::is_recycle_payload` 防止重复回收载荷并新增单测。
- **本地隐藏桌面实测（0.1.102 release）**：`hidden-desktop-recycle-drag-probe.ps1`（`DESKTOP_RECYCLE_DRAG_PROBE_OK`：桌面拖文件夹与文件到回收站，隔离回收站生成两组 `$R/$I` 且 `inside.txt` 保留）；`hidden-files-to-recycle-ole-probe.ps1`（`FILES_TO_RECYCLE_OLE_PROBE_OK`：`win-files` 经物理 OLE 拖 `a-ext-folder` 到桌面回收站图标，来源清空，桌面日志 `on_recycle_bin=true`、`source=external-ole count=1 failed=0 ok=true`）；`hidden-files-to-recycle-page-probe.ps1`（`FILES_TO_RECYCLE_PAGE_PROBE_OK`：源窗口拖 `c-recycle-page-folder` 到 `win-files --recycle-bin` 页面，回收站生成载荷且目标页显示条目与“已移到回收站 1 个项目”）。三项探针均支持 `-BinDir` 指定 release 或安装目录。
- **远端 TEST-PC 实测**：下载包 SHA-256 与交付一致；隔离目录静默安装 `files,host`（`--takeover none --disable-services none`，自动还原点 #17）后用同一组探针在隐藏桌面跑通三条路径；`--uninstall --dir` 退出码 0，移除 9 个文件、删除安装清单与空目录，随后删除测试目录和临时安装包；无残留 WinShell 进程。远端系统为 Windows 11 专业版 26300。
- **门禁**：全工作区 **365 passed + 1 ignored / 0 failed**（`target\test-0.1.102-workspace-drop.log`）；`check --workspace --all-targets` 通过（`target\check-0.1.102-drop-workspace.log`）；`win-fs` 43 passed / 1 ignored；release 编译通过无新增 warning；安装器 `--list` 13/13（`target\installer-0.1.102-drop-list.log`）。
- **交付产物**：`dist\WinShell-Installer-0.1.102.exe`、`dist\WinShell-0.1.102.exe`、`dist\WinShell-Installer.exe` 同哈希覆盖重建，**124,779,772 字节** / SHA-256 `048EEB60D7329314F35297C7AFACB24993BC686E4DFA9630B16358C13997DA14`。
- **边界**：桌面图标拖出到其它应用窗口（跨进程 OLE 源）未实现；拖到桌面非回收站区域的外部 OLE 当前忽略，来源 `win-files` 可能仍提示已复制；本机活动桌面未覆盖安装；PE 未嵌 `VERSIONINFO`；`#94` 保持。

## 56. 2026-12-25 0.1.102 中文文件夹拖入回收站崩溃与 Rewards 静默自启动修复验收（#208）

- **版本一致性**：按用户要求版本号保持 `0.1.102` 未递增；`Cargo.toml`、`tools/*`、`Cargo.lock`、`installer.manifest` `0.1.102.0` 均未改。
- **修复一**：`win-fs::strip_recycle_prefix` 不再按字节直接切片 UTF-8 名称，而是 ASCII 前缀字节比较 + `str::get` 取后缀；“新建文件夹”拖入回收站时 `is_recycle_payload` 不再 panic。新增单测 `recycle_prefix_handles_non_ascii_names_without_panicking`。
- **修复二**：`win-sysinfo::startup` 的 `StartupSource::Packaged` 保存 `uap10:Parameters`，`activate_packaged_startup` 将参数传入 `ActivateApplication`，AUMID 失败回退清单命令也保留参数；Microsoft Rewards 登录自启动以 `--hidden` 后台运行，不再弹出主窗口。
- **本地门禁**：全工作区 **366 passed + 1 ignored / 0 failed**；`check --workspace --all-targets` 通过；本地 release 隐藏桌面中文“新建文件夹”隔离回收站拖放 `DESKTOP_RECYCLE_DRAG_PROBE_OK`。
- **远端 TEST-PC 实测**：下载包 SHA-256 与交付一致；隔离安装 `files,host`（`--takeover none --disable-services none`，还原点 #18）后：`STARTUP_REWARDS_PROBE_OK`（命令行含 `--hidden`、Tauri Window `visible=False`）；`DESKTOP_RECYCLE_DRAG_PROBE_OK`（隔离回收站与 `-RealRecycle` 真实 D 盘回收站均成功，`REAL_RECYCLE_AFTER_FOLDER entries=2 payloads=2`、`REAL_RECYCLE_AFTER_FILE entries=3 payloads=3`）；`FILES_TO_RECYCLE_OLE_PROBE_OK`（中文“新建文件夹”OLE 拖到桌面回收站，宿主日志 `on_recycle_bin=true`、`source=external-ole name=新建文件夹 ok=true`）；`FILES_TO_RECYCLE_PAGE_PROBE_OK`（拖到已打开回收站页成功）。探针修复：移除 `SwitchDesktop` 后多余的 `ShowWindow(SW_SHOW)`（会让 GPUI 窗口隐藏并吞掉拖拽）；真实回收站路径按夹具卷根解析；Rewards 探针等待放宽至 45 秒并轮询窗口。
- **远端收尾**：`--uninstall --dir` 退出码 0，移除 9 个文件、安装清单与空目录；`<test-root>\verify-208` 已删除；无残留 WinShell/Rewards 进程。D 盘回收站残留 300 项 `verify-208` 测试产物（远端删除重入回收站且系统清空 API 挂起，原始路径已逐项核对均为测试目录）。
- **交付产物**：`dist\WinShell-Installer-0.1.102.exe`、`dist\WinShell-0.1.102.exe`、`dist\WinShell-Installer.exe` 同哈希，**124,776,757 字节** / SHA-256 `08AE60A4CD6FCA1129CA5EDD52875CC43FDAE9A2CB5C56E16AE11A01523AB7F6`（`<已移除的下载链接>`）。
- **边界**：本机活动桌面未覆盖安装；远端实际为 Windows 11 专业版 26300；PE 未嵌 `VERSIONINFO`；`#94` 保持。

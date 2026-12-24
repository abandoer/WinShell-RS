# Shell 宿主兼容矩阵（win-shell-host / win-start / setup）

| 能力 | 原版协议/行为 | Rust 实现状态 | 证据 |
|---|---|---|---|
| 桌面图标层 | 壁纸 + 图标网格、框选、拖拽、内联重命名、右键、删除确认、新建文件夹、位置持久化；默认系统图标此电脑/回收站 | 已实现；虚拟系统图标按注册表可见性、48px 图标 + YaHei UI 12px 标签、双击路由 win-files 此电脑/回收站、右键原生属性，回收站清空确认/进度模态（隔离夹具验证） | `shell-desktop-icons.png`、`shell-desktop-marquee.png`、`shell-desktop-icon-menu.png`、`shell-desktop-delete-modal.png`、`shell-desktop-bg-menu.png`、`target\fix-ui-desktop.png`、`target\fix-ui-interact-04-recyclebin-open-1.png` |
| 任务栏 | 居中 5 图标（开始/搜索/任务视图/固定 File Explorer/Edge）、图标-only 窗口按钮与同应用合并、活动指示取强调色、悬停缩略图预览、底部/顶部停靠、托盘秒数/输入法/电池、无通知不显示铃铛 | 已实现（`--dock bottom|top`）；有透明效果时 GPUI `Blurred` + 中性深色遮罩 `#1c1c1cd6`，关闭透明时 `#202020`；多窗口仅代表窗口、固定区无跳转列表/拖动排序、Task View 依赖系统 factory | `target\taskbar-initial-taskbar.png`、`target\taskbar-initial-desktop.png`、`target\taskbar-zoom-center.png`、`target\p4-host-preview-01-popup.png`、`../00-execution-plan.md` §12 |
| 托盘协议 | `Shell_TrayWnd` 监听 `Shell_NotifyIconW(NIM_ADD/MODIFY/DELETE)`、`TaskbarCreated` 后重注册、HICON→PNG、左/右键回调 | 已实现；交互桌面真实注册 `Shell_NotifyIconGetRect` 返回溢出按钮与实际图标矩形 | `shell-tray-host.png`、`shell-tray-icon-flyout.png` |
| 通知/快速设置 | `NIF_INFO` 捕获、面板显隐、清除全部、铃铛徽标 | 已实现 | `shell-quicksettings-notifications.png` |
| AppBar | `SHAppBarMessage(ABM_*)` 工作区预留、顶部/底部停靠 | 已实现；无 Shell 时自动降级 | `shell-desktop-taskbar.png`、`shell-dock-top.png` |
| 开始菜单 | Acrylic 表面、固定磁贴/拖拽排序、全部应用字母分组、搜索最佳匹配、UWP/Win32 启动、电源/账户弹层、Win 键与托盘常驻 | 已实现；物理 `Win` 键三次切换显示/隐藏/显示通过 | `start-home.png`、`start-acrylic.png`、`start-all-apps.png`、`start-power-menu.png`、`start-account-menu.png`、`start-winkey-interactive.png` |
| 电源/锁定 | 锁定/睡眠/关机/重启真实 Win32 API | 已实现；`WIN_START_POWER_DRY_RUN=1` 演练；真实 `LockWorkStation` 实机通过，真实睡眠/关机/重启未执行（仅 dry-run） | `start-power-menu.png` |
| 文件夹打开路由 | IFEO 接管 `explorer.exe` 无参 → `win-shell-host`、带路径/`/select,` → `win-files` | 已实现并经管理员 UAC 实机验证与恢复 | `shell-ifeo-winfiles.png`、`shell-ifeo-host.png`、`shell-restored-explorer.png` |
| 整壳恢复 | 10 项注册表目标备份/恢复、`restore-shell.ps1`、`win-shell-watchdog` 崩溃恢复 | 已实现；真实提升 watchdog `already_running` 与 `launched` 两支恢复均通过且备份清理 | `../00-execution-plan.md` 记录 |
| 登录 Shell | `Policies\System\Shell` 作为真实登录 Shell | 已实现并经真实注销/重登验证通过（`P4_REAL_LOGON_RESULT=PASS`，注册表/计划任务/备份清理，Explorer 恢复）；登录截图暴露的图标模糊/缺系统图标已由默认“此电脑/回收站”与 48px 图标/标签修复 | `target\p4-real-logon.log`、`target\p4-logon-shell-screen.png`、`target\fix-ui-desktop.png`、`../00-execution-plan.md` |

## 兼容/降级说明

- 材质：`DWMWA_SYSTEMBACKDROP_TYPE` 在 26H2 上接受 Mica(2)/Mica Alt(4)/Desktop Acrylic(3)；当前远程/虚拟显示会话 DWM 对所有应用统一降级为纯色。
- Windows 10 22H2：仅为尽力兼容目标，当前无 Win10 环境，未实机验证。
- 多显示器：每个显示器独立任务栏未实现（主显示器时钟/托盘）；单显示器已验收。
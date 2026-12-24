# 任务管理器（win-taskmgr）基线：快捷键与页面清单

采集环境：Windows 11 26H2 Build 26300.10253，深色主题，2560×1440（显示缩放 100% / 96 DPI，工作区 2560×1392；此前误记 150% 已由 DPI 探针更正），`Segoe UI Variable` / `Segoe Fluent Icons` 已安装。

## 快捷键

| 快捷键 | 原版行为 | Rust 实现 |
|---|---|---|
| `Ctrl+1..8` | 切换 进程 / 性能 / 应用历史记录 / 启动应用 / 用户 / 详细信息 / 服务 / 设置 | 已实现 |
| `Ctrl+F` | 聚焦搜索框 | 已实现 |
| `Delete` | 结束所选任务（弹出确认） | 已实现 |
| `Alt+E` | 结束所选任务 | 已实现 |
| `Shift+Delete` | 跳过确认直接结束 | 已实现 |
| `Ctrl+Tab` | 下一页（循环） | 已实现 |
| `Enter` | 双击行 / 进入详细信息定位 | 已实现 |
| `Ctrl+Shift+Esc` | 全局唤起任务管理器 | 通过低层键盘钩子 + IFEO 主机实机验证（`taskmgr-hotkey-foreground.png`、`taskmgr-ifeo-redirect.png`） |

## 页面与证据

| 页面 | 关键对齐点 | 证据 |
|---|---|---|
| 进程 | 应用/后台分区、真实系统图标、整表头排序、操作列、右键菜单、效率模式、运行新任务、搜索过滤 | `taskmgr-processes.png` |
| 性能 | 左侧资源列表、CPU 8×4 逻辑处理器网格、内存/磁盘/网络/GPU 60 秒折线图与规格列 | `taskmgr-perf-cpu.png`、`taskmgr-perf-mem.png`、`taskmgr-perf-gpu0.png` |
| 应用历史记录 | 本地 TSV 持久化、6 列、排序、显示所有进程、删除使用历史确认 | `taskmgr-app-history.png` |
| 启动应用 | Run/启动文件夹/MSIX StartupTask 三来源合并、名称/发布者/状态/启动影响、启停读写 StartupApproved | `taskmgr-startup.png`、`taskmgr-startup-disabled.png`、`taskmgr-startup-hklm-error.png` |
| 用户 | 会话聚合展开、行内/会话确认条、终止进程 | `taskmgr-users.png` |
| 详细信息 | 9 列含路径/提交大小/句柄、双击跳转进程页定位 PID | `taskmgr-details.png` |
| 服务 | SCM 枚举、状态/PID、启动/停止/重启与错误码中文提示 | `taskmgr-services.png` |
| 设置 | 材质诊断、版本、快捷键/IFEO 与恢复提示、关于 | `taskmgr-settings.png` |

## 已知环境限制

- 当前会话为虚拟显示适配器（GameViewer 1920×1080）+ 物理输出 2560×1440，DWM 对 Mica 一律降级为纯色（与应用属性无关）；证据 `material-taskmgr-red.png` 与官方应用对照 `material-official-explorer-red.png`。
- 浅色主题、高对比度主题、150%/200% 系统缩放对比未在当前用户会话中切换采集（当前实测 100% / 96 DPI，避免改动用户当前主题与缩放），保留为后续显式基线采集项。
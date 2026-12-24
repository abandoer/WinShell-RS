# 文件资源管理器（win-files）基线：快捷键与视图

采集环境：Windows 11 26H2 Build 26300.10253，深色主题，2560×1440。

## 快捷键

| 快捷键 | 原版行为 | Rust 实现 |
|---|---|---|
| `Ctrl+N` / `Ctrl+T` | 新窗口 / 新标签页 | 已实现（`Ctrl+T` 基于当前目录） |
| `Ctrl+W` | 关闭当前标签；仅剩一个标签时关闭窗口 | 已实现 |
| `Ctrl+L` / `Alt+D` | 聚焦并全选地址栏 | 已实现 |
| `Alt+←/→/↑`、`Backspace` | 后退 / 前进 / 上一级 / 后退 | 已实现；鼠标侧键 XBUTTON1/2 同样映射 |
| `F2` | 重命名选中项 | 已实现（内联编辑） |
| `F5` | 刷新 | 已实现 |
| `Delete` | 删除到回收站（模态确认） | 已实现 |
| `Shift+Delete` | 永久删除（模态确认） | 已实现 |
| `Ctrl+Shift+N` | 新建文件夹 | 已实现 |
| `Ctrl+A` | 全选 | 已实现 |
| `Ctrl+C/X/V` | 复制/剪切/粘贴（系统 `CF_HDROP` 互通） | 已实现 |
| `Ctrl+E` / `Ctrl+F` | 聚焦搜索框 | 已实现 |
| `Ctrl+Shift+C` | 复制为路径 | 通过“显示更多选项”系统 Shell 菜单/右键项提供 |
| `Ctrl+滚轮` | 缩放图标/列表密度 | 已实现（五种视图同步缩放） |
| 方向键 / `Shift`+方向 / `PgUp/PgDn/Home/End` | 列表导航与区间选择 | 已实现 |

## 视图与页面

| 项 | 对齐点 | 证据 |
|---|---|---|
| 详细信息 | 名称/修改日期/类型/大小列、排序箭头、列宽拖拽、列头右键显隐 | `explorer-details.png` |
| 此电脑 | 独立页面（6 个文件夹 + 本地磁盘）、左侧可折叠驱动器树、原始盘符名称 | `explorer-thispc.png`、`explorer-thispc-expanded.png` |
| 图标/列表/平铺/内容 | 五种视图、列表横向滚动条与拖拽 | `explorer-view-icons.png`、`explorer-view-list.png`、`explorer-view-tiles.png`、`explorer-view-content.png`、`explorer-list-hscroll.png` |
| 标签页/115% 缩放 | 标签拖拽重排、统一 DPI 缩放（115% 验证图） | `explorer-tabs-reordered.png`、`explorer-115pct.png` |
| 删除确认 | 模态弹窗（取消/删除），确认后进入回收站 | `explorer-delete-modal.png` |
| 回收站 | 后台解析 `$I`、缓存、加载进度、清空模态与“已运行 N 秒”、空态 | `explorer-recycle-loading.png`、`explorer-recycle-progress.png`、`explorer-recycle-emptied.png` |
| 对比 | 原版 Explorer 与本项目并排对照 | `explorer-official-side-by-side.png` |

## 已知差异 / 环境限制

- 当前 DWM 会话降级，Mica Alt 仅能验证 `DWMWA_SYSTEMBACKDROP_TYPE=4` 属性与中性灰降级表面；对照见 `material-winfiles-red.png`、`material-official-explorer-red.png`。
- 浅色/高对比度、150%/200% 系统缩放截图未切换采集（当前实测为 100% / 96 DPI）；115% 应用内缩放在 `explorer-115pct.png` 验证。
- 真实回收站严格保持只读，未执行清空/永久删除；相关操作在隔离回收站根中验证。
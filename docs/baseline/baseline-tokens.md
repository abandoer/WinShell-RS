# 设计 token 实测记录（本机）

采集日期：2026-12-18；系统：Windows 11 26H2 Build 26300.10253；语言 zh-CN；当前用户主题：深色。

| 项 | 实测值 | 说明/证据 |
|---|---|---|
| 主显示器 | 2560×1440，工作区 2560×1392（任务栏 48px） | `System.Windows.Forms.Screen`；同时存在 GameViewer Virtual Display Adapter 1920×1080 虚拟适配器 |
| 字体 | `Segoe UI Variable`（`SegUIVar.ttf`）、`Segoe Fluent Icons`（`SegoeIcons.ttf`）、`Segoe MDL2 Assets`（`segmdl2.ttf`） | 注册表 `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts` 存在；界面使用同名字体族 |
| 深色主题 | `AppsUseLightTheme=0`、`SystemUsesLightTheme=0` | `HKCU\...\Themes\Personalize` |
| 透明效果 | `EnableTransparency=1` | 同上 |
| 强调色着色 | `ColorPrevalence=0`（强调色仅用于控件，不染标题栏/任务栏） | 同上 |
| DWM 材质属性 | 起始 Mica / Mica Alt / Desktop Acrylic API 均返回 `hr=0`；`win-files` 的 `DWMWA_SYSTEMBACKDROP_TYPE=4`、`DWMWA_USE_IMMERSIVE_DARK_MODE=1` | `material-winfiles-red.png` 等；DWM 当前会话全局降级为中性灰 |
| 系统缩放 | 100%（96 DPI；`GetDpiForSystem=96`、`GetDpiForMonitor=96×96`、`AppliedDPI=96`、`Win8DpiScaling=0`） | 2026-12-18 DPI 探针复核（`target\p0-dpi-probe.ps1`）；界面字体实际为 Microsoft YaHei UI 12px（桌面图标标题）/任务栏 12px，此前误记 150% 已更正 |
| 窗口度量 | `CaptionHeight=-330`、`BorderWidth=-20`、`PaddedBorderWidth=-60`（负值为按 DPI 缩放逻辑单位） | `HKCU\Control Panel\Desktop\WindowMetrics` |
| 界面圆角/描边/间距 | 8px 圆角、1px 描边、4px 间距网格 | 实现侧 token（`winui-core`），对齐 26H2 视觉；详见 `../00-execution-plan.md` 2.2/2.3 |

## 未在当前会话采集的变体

- 浅色主题、高对比度主题、自定义强调色；
- 150% / 200% 系统缩放截图（当前实测为 100% / 96 DPI，主环境截图已采集；另有应用内 115% 缩放证据）；
- 多显示器双任务栏；
- Windows 10 22H2 对照。

原因：切换主题/缩放/多屏会影响用户正在使用的桌面会话，且当前环境无 Win10 与第二物理显示器。以上作为后续显式基线变体保持待办记录，不伪造数据；当前 100% DPI 已由探针实测并更正旧记录。

## 2026-12-19 任务栏/桌面复测补充

| 项 | 实测值 | 说明/证据 |
|---|---|---|
| 桌面壁纸 | Spotlight `image_1.jpg`（3840×2160，Ronda 桥/蓝天崖壁） | `SPI_GETDESKWALLPAPER`；`WallpaperStyle=10`、`TileWallpaper=0`；参考 `../baseline/p4-logon-shell-restored.png`、`target/inspect-native-desktop-tl.png` |
| 桌面图标网格 | 75px 列距（`IconSpacing=-1130` twips）、92px 行距 + 4px 间距，首列“此电脑/回收站” | 原生截图 `target/inspect-native-tl-3x.png`、`inspect-native-desktop-tl.png`；实现 `target/taskbar-desktop-tl.png` |
| 任务栏材质/色 | 透明效果开、`ColorPrevalence=0`；中性深色 Acrylic 遮罩 `#1c1c1cd6`（关闭透明 `#202020`），活动指示取强调色 | `EnableTransparency=1`；原生截图为壁纸透色暗褐，无红色背景；隐藏 PrintWindow 不体现 DWM 合成，待真实桌面复核 |
| 任务栏居中按钮 | 5 项：开始/搜索/任务视图/File Explorer/Edge；24px 图标-only，40×48 点击区，40×40 hover 区；同 exe 固定应用合并窗口按钮 | 原生 `target/p4-zoom-native-taskbar-center.png`；实现 `target/taskbar-zoom-center.png` |
| 托盘 | chevron、输入法（中/英）、音量、电池 96% 充电、时钟按 `ShowSecondsInSystemClock=1` 含秒、日期 `YYYY/MM/DD`；无通知时不显示铃铛 | `taskbar-zoom-native-tray.png`、`taskbar-zoom-native-right120.png`（原生无铃铛）、`taskbar-initial-taskbar.png`（实现） |
| 任务栏窗口按钮 | 图标-only，无标题文字；活动指示底部 16×3px / 8×3px 圆角条，非活动灰色 | 原生参考及 `target/taskbar-after-folder-taskbar.png` |
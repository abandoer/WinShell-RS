//! Component catalog shared by the installer UI, silent CLI and tests.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComponentId {
    Files,
    Taskmgr,
    Start,
    Host,
    Tools,
}

#[derive(Clone, Copy, Debug)]
pub struct ShortcutDef {
    pub name: &'static str,
    pub target: &'static str,
    #[allow(dead_code)]
    pub description: &'static str,
}

pub const ALL_COMPONENTS: [ComponentId; 5] = [
    ComponentId::Files,
    ComponentId::Taskmgr,
    ComponentId::Start,
    ComponentId::Host,
    ComponentId::Tools,
];

/// GUI executables shipped by pre-0.2.2 manifests and cleaned up on upgrade.
pub const LEGACY_GUI_FILES: &[&str] = &[
    "win-files.exe",
    "win-taskmgr.exe",
    "win-start.exe",
    "win-shell-host.exe",
    "win-island.exe",
];

/// Deterministic install/copy order. Contains current files plus legacy GUI
/// names kept only so old manifests and legacy shortcuts still validate.
pub const FILE_ORDER: &[&str] = &[
    "win-files.exe",
    "win-taskmgr.exe",
    "win-start.exe",
    "win-shell-host.exe",
    "win-island.exe",
    "win-shell.exe",
    "win_shellhook.dll",
    "win-shellhook32.exe",
    "win_shellhook32.dll",
    "win-shell-install.exe",
    "win-shell-launcher.exe",
    "win-shell-watchdog.exe",
    "win-taskmgr-install.exe",
    "restore-shell.ps1",
    "restore-shell.cmd",
    "restore-taskmgr.ps1",
    "restore-taskmgr.cmd",
];

fn legacy_component_files(id: ComponentId) -> &'static [&'static str] {
    match id {
        ComponentId::Files => &["win-files.exe"],
        ComponentId::Taskmgr => &["win-taskmgr.exe"],
        ComponentId::Start => &["win-start.exe"],
        ComponentId::Host => &[
            "win-shell-host.exe",
            "win_shellhook.dll",
            "win-shellhook32.exe",
            "win_shellhook32.dll",
            "win-files.exe",
            "win-start.exe",
            "win-shell-install.exe",
            "win-shell-launcher.exe",
            "win-shell-watchdog.exe",
            "win-island.exe",
            "restore-shell.ps1",
            "restore-shell.cmd",
        ],
        ComponentId::Tools => &[
            "win-taskmgr-install.exe",
            "win-shell-install.exe",
            "win-shell-launcher.exe",
            "win-shell-watchdog.exe",
            "restore-shell.ps1",
            "restore-shell.cmd",
            "restore-taskmgr.ps1",
            "restore-taskmgr.cmd",
        ],
    }
}

impl ComponentId {
    pub fn id(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Taskmgr => "taskmgr",
            Self::Start => "start",
            Self::Host => "host",
            Self::Tools => "tools",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Files => win_locale::tr("文件资源管理器（win-shell files）"),
            Self::Taskmgr => win_locale::tr("任务管理器（win-shell taskmgr）"),
            Self::Start => win_locale::tr("开始菜单（win-shell start）"),
            Self::Host => win_locale::tr(
                "桌面与任务栏外壳（win-shell host，自动包含文件资源管理器、开始菜单和灵动岛）",
            ),
            Self::Tools => {
                win_locale::tr("高级接管与恢复工具（任务管理器接管 / Shell 分流 / 一键恢复脚本）")
            }
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Files => {
                win_locale::tr("独立文件管理器：此电脑、回收站、多标签、详细信息、文件操作。")
            }
            Self::Taskmgr => {
                win_locale::tr("任务管理器 8 个页面：进程、性能、启动应用、用户、服务等。")
            }
            Self::Start => {
                win_locale::tr("开始菜单：搜索、固定磁贴、推荐、全部应用、Win 键唤起与托盘常驻。")
            }
            Self::Host => win_locale::tr(
                "桌面图标层、任务栏、通知/快速设置与窗口预览；不自动修改系统默认 Shell。",
            ),
            Self::Tools => {
                win_locale::tr("仅复制辅助程序和恢复脚本，不修改系统设置；高级接管由用户自行运行。")
            }
        }
    }

    pub fn files(self) -> &'static [&'static str] {
        match self {
            // All GUI modes share one statically-linked win-shell.exe; the mode
            // token selects files / taskmgr / start / island / host at startup.
            // Taskmgr also ships the small launcher so the per-user
            // `App Paths\taskmgr.exe` entry has a no-argument mode entry.
            Self::Files | Self::Start => &["win-shell.exe"],
            Self::Taskmgr => &["win-shell.exe", "win-shell-launcher.exe"],
            Self::Host => &[
                "win-shell.exe",
                "win_shellhook.dll",
                "win-shellhook32.exe",
                "win_shellhook32.dll",
                "win-shell-install.exe",
                "win-shell-launcher.exe",
                "win-shell-watchdog.exe",
                "restore-shell.ps1",
                "restore-shell.cmd",
            ],
            Self::Tools => &[
                "win-taskmgr-install.exe",
                "win-shell-install.exe",
                "win-shell-launcher.exe",
                "win-shell-watchdog.exe",
                "restore-shell.ps1",
                "restore-shell.cmd",
                "restore-taskmgr.ps1",
                "restore-taskmgr.cmd",
            ],
        }
    }

    /// Legacy shortcuts that older installer versions created. New installs
    /// intentionally create no Desktop/Start Menu shortcuts; this catalog is
    /// kept only to validate old manifests and clean up those shortcuts.
    pub fn legacy_shortcuts(self) -> &'static [ShortcutDef] {
        match self {
            Self::Files => &[ShortcutDef {
                name: "WinShell 文件资源管理器.lnk",
                target: "win-files.exe",
                description: "WinShell 文件资源管理器",
            }],
            Self::Taskmgr => &[ShortcutDef {
                name: "WinShell 任务管理器.lnk",
                target: "win-taskmgr.exe",
                description: "WinShell 任务管理器",
            }],
            Self::Start => &[ShortcutDef {
                name: "WinShell 开始菜单.lnk",
                target: "win-start.exe",
                description: "WinShell 开始菜单",
            }],
            Self::Host => &[ShortcutDef {
                name: "WinShell 桌面与任务栏.lnk",
                target: "win-shell-host.exe",
                description: "WinShell 桌面与任务栏外壳（预览体验）",
            }],
            Self::Tools => &[],
        }
    }

    /// Legacy shortcuts shipped by older installers (deduplicated, stable order).
    pub fn all_legacy_shortcuts() -> &'static [ShortcutDef] {
        &[
            ShortcutDef {
                name: "WinShell 文件资源管理器.lnk",
                target: "win-files.exe",
                description: "WinShell 文件资源管理器",
            },
            ShortcutDef {
                name: "WinShell 任务管理器.lnk",
                target: "win-taskmgr.exe",
                description: "WinShell 任务管理器",
            },
            ShortcutDef {
                name: "WinShell 开始菜单.lnk",
                target: "win-start.exe",
                description: "WinShell 开始菜单",
            },
            ShortcutDef {
                name: "WinShell 桌面与任务栏.lnk",
                target: "win-shell-host.exe",
                description: "WinShell 桌面与任务栏外壳（预览体验）",
            },
        ]
    }

    pub fn default_selected(self) -> bool {
        // Matches the default takeover selection: Shell (host bundles files +
        // start), File Manager, and Task Manager are checked out of the box.
        matches!(self, Self::Files | Self::Taskmgr | Self::Host)
    }
}

pub fn parse_component(value: &str) -> Option<ComponentId> {
    match value.trim().to_ascii_lowercase().as_str() {
        "files" | "explorer" | "win-files" => Some(ComponentId::Files),
        "taskmgr" | "task-manager" | "win-taskmgr" => Some(ComponentId::Taskmgr),
        "start" | "start-menu" | "win-start" => Some(ComponentId::Start),
        "host" | "shell" | "win-shell-host" => Some(ComponentId::Host),
        "tools" | "advanced" | "helpers" => Some(ComponentId::Tools),
        _ => None,
    }
}

pub fn selected_from_csv(csv: &str) -> Result<Vec<ComponentId>, String> {
    let mut selected = Vec::new();
    for token in csv.split(',') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        if token.eq_ignore_ascii_case("all") {
            for id in ALL_COMPONENTS {
                if !selected.contains(&id) {
                    selected.push(id);
                }
            }
            continue;
        }
        if token.eq_ignore_ascii_case("none") {
            continue;
        }
        let Some(id) = parse_component(token) else {
            return Err(win_locale::tr_format!("未知组件：{token}"));
        };
        if !selected.contains(&id) {
            selected.push(id);
        }
    }
    Ok(selected)
}

/// Files needed for a selection in deterministic install order, deduplicated.
pub fn needed_files(selected: &[ComponentId]) -> Vec<&'static str> {
    FILE_ORDER
        .iter()
        .copied()
        .filter(|file| selected.iter().any(|id| id.files().contains(file)))
        .collect()
}

/// Pre-single-exe file layout, retained only to read/uninstall legacy
/// manifests that still reference the separate GUI executables.
pub fn needed_files_legacy(selected: &[ComponentId]) -> Vec<&'static str> {
    FILE_ORDER
        .iter()
        .copied()
        .filter(|file| {
            selected
                .iter()
                .any(|id| legacy_component_files(*id).contains(file))
        })
        .collect()
}

/// True when `(name, target)` is a legacy shortcut belonging to one of
/// `components`. Used only for loading/cleaning manifests written by older
/// installer versions.
pub fn legacy_shortcut_allowed(name: &str, target: &str, components: &[ComponentId]) -> bool {
    components.iter().any(|id| {
        id.legacy_shortcuts()
            .iter()
            .any(|shortcut| shortcut.name == name && shortcut.target == target)
    })
}

pub fn is_known_legacy_shortcut(name: &str, target: &str) -> bool {
    ALL_COMPONENTS
        .iter()
        .flat_map(|id| id.legacy_shortcuts())
        .any(|shortcut| shortcut.name == name && shortcut.target == target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_selection_contains_runtime_dependencies() {
        let files = needed_files(&[ComponentId::Host]);
        for required in [
            "win-shell.exe",
            "win_shellhook.dll",
            "win-shellhook32.exe",
            "win_shellhook32.dll",
            "win-shell-install.exe",
            "win-shell-launcher.exe",
            "win-shell-watchdog.exe",
        ] {
            assert!(files.contains(&required), "missing {required}");
        }
        assert!(!files.contains(&"win-taskmgr.exe"));
        assert!(!files.contains(&"win-files.exe"));
    }

    #[test]
    fn files_only_does_not_install_unselected_components() {
        let files = needed_files(&[ComponentId::Files]);
        assert_eq!(files, vec!["win-shell.exe"]);
        assert!(legacy_shortcut_allowed(
            "WinShell 文件资源管理器.lnk",
            "win-files.exe",
            &[ComponentId::Files]
        ));
        assert!(!legacy_shortcut_allowed(
            "WinShell 任务管理器.lnk",
            "win-taskmgr.exe",
            &[ComponentId::Files]
        ));
    }

    #[test]
    fn selection_is_deduplicated_and_ordered() {
        let parsed = selected_from_csv("start, files ,start").unwrap();
        assert_eq!(parsed, vec![ComponentId::Start, ComponentId::Files]);
        let files = needed_files(&parsed);
        assert_eq!(files, vec!["win-shell.exe"]);
        // Legacy manifest layout still expects the original two executables.
        assert_eq!(
            needed_files_legacy(&parsed),
            vec!["win-files.exe", "win-start.exe"]
        );
        assert_eq!(ComponentId::all_legacy_shortcuts().len(), 4);
    }

    #[test]
    fn all_and_unknown_tokens() {
        assert_eq!(selected_from_csv("all").unwrap().len(), 5);
        assert!(selected_from_csv("nope").is_err());
    }
}

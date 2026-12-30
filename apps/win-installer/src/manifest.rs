//! Install manifest: records exactly which components, files (with SHA-256) and
//! shortcuts the installer created so they can be safely uninstalled later.
//!
//! The manifest is a small UTF-8 TSV file stored next to the installed
//! executables. Every line is validated on load; unknown/corrupt entries fail
//! closed instead of guessing what to delete.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::components::{
    ALL_COMPONENTS, ComponentId, FILE_ORDER, LEGACY_GUI_FILES, is_known_legacy_shortcut,
    legacy_shortcut_allowed, needed_files, needed_files_legacy, parse_component,
};
use crate::takeover::{
    OptionalService, TakeoverFeature, TakeoverRecord, UninstallTakeoverPlan, plan_uninstall_restore,
};

pub const MANIFEST_FILE_NAME: &str = ".winshell-install-manifest.tsv";
const HEADER: &str = "WINSHELL_INSTALL_MANIFEST_V2";
const HEADER_LEGACY: &str = "WINSHELL_INSTALL_MANIFEST_V1";

/// V1 manifests describe the old five-executable layout; V2 records the
/// single `win-shell.exe` layout. Keeping the distinction lets upgrades,
/// partial uninstalls and legacy shortcut cleanup recognize both safely.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ManifestLayout {
    Legacy,
    #[default]
    SingleExe,
}

impl ManifestLayout {
    fn header(self) -> &'static str {
        match self {
            Self::Legacy => HEADER_LEGACY,
            Self::SingleExe => HEADER,
        }
    }

    fn required_files(self, components: &[ComponentId]) -> Vec<&'static str> {
        match self {
            Self::Legacy => needed_files_legacy(components),
            Self::SingleExe => needed_files(components),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ShortcutRootKind {
    Desktop,
    StartMenu,
}

impl ShortcutRootKind {
    pub fn id(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::StartMenu => "startmenu",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "desktop" => Some(Self::Desktop),
            "startmenu" => Some(Self::StartMenu),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Desktop => win_locale::tr("桌面"),
            Self::StartMenu => win_locale::tr("开始菜单"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledFile {
    pub name: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledShortcut {
    pub root: ShortcutRootKind,
    pub name: String,
    pub target: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InstallManifest {
    pub layout: ManifestLayout,
    pub components: Vec<ComponentId>,
    pub files: Vec<InstalledFile>,
    pub shortcuts: Vec<InstalledShortcut>,
    /// Active post-install takeover items. Older manifests without these lines
    /// parse as an empty record (no takeover to restore).
    pub takeover: TakeoverRecord,
}

pub fn manifest_path(install_dir: &Path) -> PathBuf {
    install_dir.join(MANIFEST_FILE_NAME)
}

pub fn canonical_components(components: &[ComponentId]) -> Vec<ComponentId> {
    ALL_COMPONENTS
        .iter()
        .copied()
        .filter(|id| components.contains(id))
        .collect()
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn validate_shortcut_name(name: &str) -> bool {
    !name.is_empty()
        && name.ends_with(".lnk")
        && !name.contains(['\\', '/', '\t', '\r', '\n'])
        && !name.contains("..")
}

fn is_known_shortcut(name: &str, target: &str) -> bool {
    is_known_legacy_shortcut(name, target)
}

pub fn sha256_file(path: &Path) -> Result<(String, u64), String> {
    let mut file = fs::File::open(path)
        .map_err(|err| win_locale::tr_format!("读取文件 {} 失败：{err}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|err| win_locale::tr_format!("读取文件 {} 失败：{err}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok((hex, size))
}

fn parse_manifest(text: &str) -> Result<InstallManifest, String> {
    let mut components: Vec<ComponentId> = Vec::new();
    let mut files: BTreeMap<String, InstalledFile> = BTreeMap::new();
    let mut shortcuts: BTreeMap<(ShortcutRootKind, String), String> = BTreeMap::new();
    let mut takeover_features: Vec<TakeoverFeature> = Vec::new();
    let mut takeover_services: Vec<OptionalService> = Vec::new();
    let mut saw_header = false;
    let mut layout = ManifestLayout::SingleExe;

    for (index, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim_end_matches('\r');
        let line_number = index + 1;
        if !saw_header {
            if line.trim().is_empty() {
                continue;
            }
            layout = match line {
                HEADER => ManifestLayout::SingleExe,
                HEADER_LEGACY => ManifestLayout::Legacy,
                _ => return Err(win_locale::tr("缺少或无法识别清单头").to_string()),
            };
            saw_header = true;
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        if let Some(value) = line.strip_prefix("component=") {
            let Some(id) = parse_component(value) else {
                return Err(win_locale::tr_format!(
                    "第 {line_number} 行未知组件：{value}"
                ));
            };
            if !components.contains(&id) {
                components.push(id);
            }
        } else if let Some(value) = line.strip_prefix("file=") {
            let parts: Vec<&str> = value.split('\t').collect();
            if parts.len() != 3 {
                return Err(win_locale::tr_format!(
                    "第 {line_number} 行文件记录格式错误"
                ));
            }
            let (name, sha256, size_text) = (parts[0], parts[1], parts[2]);
            if !FILE_ORDER.contains(&name) {
                return Err(win_locale::tr_format!(
                    "第 {line_number} 行包含未知文件：{name}"
                ));
            }
            if !is_sha256_hex(sha256) {
                return Err(win_locale::tr_format!(
                    "第 {line_number} 行文件哈希格式错误：{name}"
                ));
            }
            let size = size_text.parse::<u64>().map_err(|_| {
                win_locale::tr_format!("第 {line_number} 行文件大小格式错误：{name}")
            })?;
            if files.contains_key(name) {
                return Err(win_locale::tr_format!(
                    "第 {line_number} 行重复文件记录：{name}"
                ));
            }
            files.insert(
                name.to_string(),
                InstalledFile {
                    name: name.to_string(),
                    sha256: sha256.to_ascii_lowercase(),
                    size,
                },
            );
        } else if let Some(value) = line.strip_prefix("shortcut=") {
            let parts: Vec<&str> = value.split('\t').collect();
            if parts.len() != 3 {
                return Err(win_locale::tr_format!(
                    "第 {line_number} 行快捷方式记录格式错误"
                ));
            }
            let (root_text, name, target) = (parts[0], parts[1], parts[2]);
            let Some(root) = ShortcutRootKind::parse(root_text) else {
                return Err(win_locale::tr_format!(
                    "第 {line_number} 行快捷方式位置未知：{root_text}"
                ));
            };
            if !validate_shortcut_name(name) || !FILE_ORDER.contains(&target) {
                return Err(win_locale::tr_format!(
                    "第 {line_number} 行快捷方式名称或目标无效"
                ));
            }
            if !is_known_shortcut(name, target) {
                return Err(win_locale::tr_format!(
                    "第 {line_number} 行快捷方式不属于已知组件：{name}"
                ));
            }
            let key = (root, name.to_string());
            if shortcuts.insert(key, target.to_string()).is_some() {
                return Err(win_locale::tr_format!(
                    "第 {line_number} 行重复快捷方式记录：{} / {name}",
                    root.id()
                ));
            }
        } else if let Some(value) = line.strip_prefix("takeover=") {
            if value.eq_ignore_ascii_case("none") {
                continue;
            }
            let Some(feature) = TakeoverFeature::parse(value) else {
                return Err(win_locale::tr_format!(
                    "第 {line_number} 行未知系统接管项：{value}"
                ));
            };
            if !takeover_features.contains(&feature) {
                takeover_features.push(feature);
            }
        } else if let Some(value) = line.strip_prefix("service=") {
            if value.eq_ignore_ascii_case("none") {
                continue;
            }
            let Some(service) = OptionalService::parse(value) else {
                return Err(win_locale::tr_format!(
                    "第 {line_number} 行未知停用服务：{value}"
                ));
            };
            if !takeover_services.contains(&service) {
                takeover_services.push(service);
            }
        } else {
            return Err(win_locale::tr_format!("第 {line_number} 行无法识别"));
        }
    }

    if !saw_header {
        return Err(win_locale::tr("清单文件为空").to_string());
    }
    if components.is_empty() {
        return Err(win_locale::tr("未记录任何已安装组件").to_string());
    }
    let components = canonical_components(&components);
    let required_files = layout.required_files(&components);
    // Older releases wrote manifests before newer component files existed
    // (for example win-island.exe was added to Host after the first public
    // installer). Treat absent records as untracked legacy files instead of a
    // corrupt manifest: every recorded entry is still validated strictly, and
    // uninstall only deletes files that have a matching recorded hash. New
    // installers reconcile/hash existing disk files on the next upgrade.
    for name in files.keys() {
        if !required_files.contains(&name.as_str()) {
            return Err(win_locale::tr_format!("文件记录不属于已安装组件：{name}"));
        }
    }
    // Manifests written by older installers may still contain legacy shortcut
    // records. Accept them only when they belong to an installed component so
    // upgrades/uninstalls can load and clean them up safely.
    for ((_, name), target) in &shortcuts {
        if !legacy_shortcut_allowed(name, target, &components) {
            return Err(win_locale::tr_format!(
                "快捷方式记录不属于已安装组件：{name}"
            ));
        }
    }

    let ordered_files = required_files
        .iter()
        .filter_map(|name| files.get(*name).cloned())
        .collect();
    let ordered_shortcuts = shortcuts
        .into_iter()
        .map(|((root, name), target)| InstalledShortcut { root, name, target })
        .collect();
    let takeover = TakeoverRecord {
        features: takeover_features,
        services: takeover_services,
    }
    .canonical();
    if takeover.has_feature(TakeoverFeature::Shell) && !components.contains(&ComponentId::Host) {
        return Err(
            win_locale::tr("清单记录了 Shell 接管，但未安装桌面与任务栏外壳组件").to_string(),
        );
    }
    if takeover.has_feature(TakeoverFeature::FileManager)
        && !components.contains(&ComponentId::Files)
        && !components.contains(&ComponentId::Host)
    {
        return Err(win_locale::tr(
            "清单记录了文件管理器接管，但未安装文件资源管理器或桌面与任务栏外壳组件",
        )
        .to_string());
    }
    if takeover.has_feature(TakeoverFeature::TaskManager)
        && !components.contains(&ComponentId::Taskmgr)
    {
        return Err(win_locale::tr("清单记录了任务管理器接管，但未安装任务管理器组件").to_string());
    }

    Ok(InstallManifest {
        layout,
        components,
        files: ordered_files,
        shortcuts: ordered_shortcuts,
        takeover,
    })
}

fn serialize_manifest(manifest: &InstallManifest) -> String {
    let components = canonical_components(&manifest.components);
    let mut output = String::new();
    output.push_str(manifest.layout.header());
    output.push('\n');
    for component in &components {
        output.push_str("component=");
        output.push_str(component.id());
        output.push('\n');
    }
    let required_files = manifest.layout.required_files(&components);
    for name in &required_files {
        if let Some(file) = manifest.files.iter().find(|entry| entry.name == *name) {
            use std::fmt::Write as _;
            let _ = writeln!(
                &mut output,
                "file={}\t{}\t{}",
                file.name, file.sha256, file.size
            );
        }
    }
    let mut shortcuts: Vec<&InstalledShortcut> = manifest.shortcuts.iter().collect();
    shortcuts.sort_by(|left, right| {
        (left.root, left.name.as_str()).cmp(&(right.root, right.name.as_str()))
    });
    for shortcut in shortcuts {
        use std::fmt::Write as _;
        let _ = writeln!(
            &mut output,
            "shortcut={}\t{}\t{}",
            shortcut.root.id(),
            shortcut.name,
            shortcut.target
        );
    }
    let takeover = manifest.takeover.canonical();
    for feature in &takeover.features {
        output.push_str("takeover=");
        output.push_str(feature.id());
        output.push('\n');
    }
    for service in &takeover.services {
        output.push_str("service=");
        output.push_str(service.name());
        output.push('\n');
    }
    output
}

pub fn load_manifest(install_dir: &Path) -> Result<Option<InstallManifest>, String> {
    let path = manifest_path(install_dir);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(win_locale::tr_format!(
                "读取安装清单 {} 失败：{err}",
                path.display()
            ));
        }
    };
    let text = String::from_utf8(bytes)
        .map_err(|_| win_locale::tr_format!("安装清单 {} 不是有效的 UTF-8 文本", path.display()))?;
    let text = text.trim_start_matches('\u{feff}');
    parse_manifest(text).map(Some).map_err(|err| {
        win_locale::tr_format!(
            "安装目录中的安装清单 {} 损坏或无法识别：{err}。为避免误删文件，已中止操作",
            path.display()
        )
    })
}

pub fn save_manifest(install_dir: &Path, manifest: &InstallManifest) -> Result<(), String> {
    if manifest.components.is_empty() {
        return Err(
            win_locale::tr("安装清单不能为空；最后一个组件卸载时应删除清单文件").to_string(),
        );
    }
    let text = serialize_manifest(manifest);
    // Round-trip validation guarantees we never persist a manifest that
    // `load_manifest` would reject.
    parse_manifest(&text)
        .map_err(|err| win_locale::tr_format!("内部错误：生成的安装清单无效：{err}"))?;
    fs::create_dir_all(install_dir).map_err(|err| {
        win_locale::tr_format!("创建安装目录 {} 失败：{err}", install_dir.display())
    })?;
    let path = manifest_path(install_dir);
    let temp = install_dir.join(format!("{MANIFEST_FILE_NAME}.{}.tmp", std::process::id()));
    let write_result = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&temp)?;
        file.write_all(text.as_bytes())?;
        file.flush()
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&temp);
        return Err(win_locale::tr_format!(
            "写入安装清单 {} 失败：{err}",
            path.display()
        ));
    }
    if let Err(err) = fs::rename(&temp, &path) {
        let _ = fs::remove_file(&temp);
        return Err(win_locale::tr_format!(
            "保存安装清单 {} 失败：{err}",
            path.display()
        ));
    }
    Ok(())
}

/// Builds the merged manifest after installing `selected` and writing
/// `written_files`. `existing` is merged so incremental component installs
/// accumulate; file hashes are read back from the files actually on disk.
/// New-format manifests never record shortcuts: installations no longer create
/// Desktop/Start Menu icons, and upgrade installs remove legacy ones first.
pub fn build_after_install(
    install_dir: &Path,
    existing: Option<&InstallManifest>,
    selected: &[ComponentId],
    written_files: &[String],
    takeover: TakeoverRecord,
) -> Result<InstallManifest, String> {
    let mut all_components: Vec<ComponentId> = Vec::new();
    if let Some(existing) = existing {
        all_components.extend_from_slice(&existing.components);
    }
    all_components.extend_from_slice(selected);
    let components = canonical_components(&all_components);
    let switching_to_single_exe = written_files.iter().any(|name| name == "win-shell.exe");
    let layout = if switching_to_single_exe {
        ManifestLayout::SingleExe
    } else {
        existing
            .map(|manifest| manifest.layout)
            .unwrap_or(ManifestLayout::SingleExe)
    };

    let required_files = layout.required_files(&components);
    let mut file_map: BTreeMap<String, InstalledFile> = BTreeMap::new();
    if let Some(existing) = existing {
        for file in &existing.files {
            // Switching from the legacy five-exe layout to single-exe drops
            // every old GUI executable record; the caller deletes those files
            // after verifying their recorded hashes.
            if layout == ManifestLayout::SingleExe && LEGACY_GUI_FILES.contains(&file.name.as_str())
            {
                continue;
            }
            file_map.insert(file.name.clone(), file.clone());
        }
    }
    for name in written_files {
        if !required_files.contains(&name.as_str()) {
            return Err(win_locale::tr_format!("文件 {name} 不属于本次安装的组件"));
        }
        let path = install_dir.join(name);
        let (sha256, size) = sha256_file(&path)?;
        file_map.insert(
            name.clone(),
            InstalledFile {
                name: name.clone(),
                sha256,
                size,
            },
        );
    }
    let mut files = Vec::new();
    for name in &required_files {
        if let Some(file) = file_map.remove(*name) {
            files.push(file);
            continue;
        }
        // Compatibility with manifests written before this component file was
        // introduced. If the file is already on disk (for example an older
        // component was not selected again during a partial upgrade), hash and
        // adopt it now so the rewritten manifest can uninstall it later. If it
        // is absent, leave it untracked/absent instead of failing the upgrade.
        let path = install_dir.join(name);
        if path.is_file() {
            let (sha256, size) = sha256_file(&path)?;
            files.push(InstalledFile {
                name: (*name).to_string(),
                sha256,
                size,
            });
        }
    }

    let shortcuts = Vec::new();

    let takeover = takeover.canonical();
    validate_takeover_components(&components, &takeover)?;

    Ok(InstallManifest {
        layout,
        components,
        files,
        shortcuts,
        takeover,
    })
}

fn validate_takeover_components(
    components: &[ComponentId],
    takeover: &TakeoverRecord,
) -> Result<(), String> {
    if takeover.has_feature(TakeoverFeature::Shell) && !components.contains(&ComponentId::Host) {
        return Err(
            win_locale::tr("接管桌面与任务栏外壳需要同时安装桌面与任务栏外壳组件").to_string(),
        );
    }
    if takeover.has_feature(TakeoverFeature::FileManager)
        && !components.contains(&ComponentId::Files)
        && !components.contains(&ComponentId::Host)
    {
        return Err(
            win_locale::tr("接管文件管理器需要安装文件资源管理器或桌面与任务栏外壳组件")
                .to_string(),
        );
    }
    if takeover.has_feature(TakeoverFeature::TaskManager)
        && !components.contains(&ComponentId::Taskmgr)
    {
        return Err(win_locale::tr("接管任务管理器需要安装任务管理器组件").to_string());
    }
    Ok(())
}

/// Legacy GUI executables recorded by `manifest` that must be removed after a
/// safe hash check when upgrading to the single-executable layout.
pub fn legacy_gui_files_to_cleanup(manifest: &InstallManifest) -> Vec<InstalledFile> {
    if manifest.layout != ManifestLayout::Legacy {
        return Vec::new();
    }
    manifest
        .files
        .iter()
        .filter(|file| LEGACY_GUI_FILES.contains(&file.name.as_str()))
        .cloned()
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallPlan {
    pub target_components: Vec<ComponentId>,
    pub remaining_components: Vec<ComponentId>,
    pub files_to_remove: Vec<InstalledFile>,
    pub shortcuts_to_remove: Vec<InstalledShortcut>,
    pub updated_manifest: Option<InstallManifest>,
    pub takeover_plan: UninstallTakeoverPlan,
}

pub fn plan_uninstall(
    manifest: &InstallManifest,
    requested: &[ComponentId],
    remove_all: bool,
) -> Result<UninstallPlan, String> {
    let targets = if remove_all {
        canonical_components(&manifest.components)
    } else {
        let mut missing = Vec::new();
        for id in requested {
            if !manifest.components.contains(id) {
                missing.push(id.id());
            }
        }
        if !missing.is_empty() {
            missing.sort_unstable();
            missing.dedup();
            return Err(win_locale::tr_format!(
                "以下组件未安装，无法卸载：{}",
                missing.join("、")
            ));
        }
        canonical_components(requested)
    };
    if targets.is_empty() {
        return Err(win_locale::tr("请至少指定一个要卸载的组件").to_string());
    }

    let remaining_components: Vec<ComponentId> = manifest
        .components
        .iter()
        .copied()
        .filter(|id| !targets.contains(id))
        .collect();
    let remaining_files = manifest.layout.required_files(&remaining_components);
    let files_to_remove: Vec<InstalledFile> = manifest
        .files
        .iter()
        .filter(|file| !remaining_files.contains(&file.name.as_str()))
        .cloned()
        .collect();
    // Legacy shortcuts are never kept by new installs. Remove every shortcut
    // recorded by an older manifest whenever any uninstall/cleanup runs, and
    // write the updated manifest with no shortcut records.
    let shortcuts_to_remove: Vec<InstalledShortcut> = manifest.shortcuts.clone();

    let takeover_plan = plan_uninstall_restore(&manifest.takeover, &remaining_components);
    let updated_manifest = if remaining_components.is_empty() {
        None
    } else {
        let mut files = Vec::new();
        for name in &remaining_files {
            // Legacy manifests may predate a file that a component now ships.
            // Keep the remaining component installed and simply leave that
            // untracked/absent file out of the rewritten manifest instead of
            // failing the whole uninstall.
            if let Some(file) = manifest.files.iter().find(|entry| entry.name == *name) {
                files.push(file.clone());
            }
        }
        Some(InstallManifest {
            layout: manifest.layout,
            components: remaining_components.clone(),
            files,
            shortcuts: Vec::new(),
            takeover: takeover_plan.updated_record.clone(),
        })
    };

    Ok(UninstallPlan {
        target_components: targets,
        remaining_components,
        files_to_remove,
        shortcuts_to_remove,
        updated_manifest,
        takeover_plan,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "winshell-installer-manifest-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_manifest(dir: &Path, components: &[ComponentId]) -> InstallManifest {
        for name in needed_files(components) {
            fs::write(dir.join(name), format!("payload-{name}")).unwrap();
        }
        let written: Vec<String> = needed_files(components)
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        build_after_install(dir, None, components, &written, TakeoverRecord::default()).unwrap()
    }

    fn sample_legacy_manifest(dir: &Path, components: &[ComponentId]) -> InstallManifest {
        let mut files = Vec::new();
        for name in needed_files_legacy(components) {
            fs::write(dir.join(name), format!("legacy-{name}")).unwrap();
            let (sha256, size) = sha256_file(&dir.join(name)).unwrap();
            files.push(InstalledFile {
                name: name.to_string(),
                sha256,
                size,
            });
        }
        let manifest = InstallManifest {
            layout: ManifestLayout::Legacy,
            components: canonical_components(components),
            files,
            shortcuts: Vec::new(),
            takeover: TakeoverRecord::default(),
        };
        save_manifest(dir, &manifest).unwrap();
        load_manifest(dir).unwrap().expect("legacy manifest loads")
    }

    fn legacy_manifest_text(
        components: &[ComponentId],
        shortcuts: &[(&str, &str, &str)],
    ) -> String {
        let mut out = format!("{HEADER_LEGACY}\n");
        for id in canonical_components(components) {
            out.push_str(&format!("component={}\n", id.id()));
        }
        for name in needed_files_legacy(components) {
            out.push_str(&format!("file={name}\t{}\t{}\n", "0".repeat(64), 1));
        }
        for (root, name, target) in shortcuts {
            out.push_str(&format!("shortcut={root}\t{name}\t{target}\n"));
        }
        out
    }

    #[test]
    fn manifest_round_trip_and_hash() {
        let dir = temp_dir("roundtrip");
        let manifest = sample_manifest(&dir, &[ComponentId::Files, ComponentId::Taskmgr]);
        save_manifest(&dir, &manifest).unwrap();
        let loaded = load_manifest(&dir).unwrap().expect("manifest exists");
        assert_eq!(loaded, manifest);
        assert_eq!(
            loaded.components,
            vec![ComponentId::Files, ComponentId::Taskmgr]
        );
        assert_eq!(loaded.files.len(), 2);
        assert_eq!(loaded.files[0].name, "win-shell.exe");
        assert_eq!(loaded.files[1].name, "win-shell-launcher.exe");
        assert!(
            loaded.shortcuts.is_empty(),
            "new installs create no shortcuts"
        );
        let (hash, size) = sha256_file(&dir.join("win-shell.exe")).unwrap();
        assert_eq!(hash.len(), 64);
        assert_eq!(size, "payload-win-shell.exe".len() as u64);
        assert_eq!(manifest.layout, ManifestLayout::SingleExe);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_manifest_with_shortcuts_loads_and_uninstalls_cleanly() {
        let dir = temp_dir("legacy-shortcuts");
        let text = legacy_manifest_text(
            &[ComponentId::Files, ComponentId::Host],
            &[
                ("desktop", "WinShell 文件资源管理器.lnk", "win-files.exe"),
                ("desktop", "WinShell 桌面与任务栏.lnk", "win-shell-host.exe"),
                ("startmenu", "WinShell 文件资源管理器.lnk", "win-files.exe"),
            ],
        );
        let manifest = parse_manifest(&text).expect("legacy manifest should load");
        assert_eq!(manifest.layout, ManifestLayout::Legacy);
        assert_eq!(manifest.shortcuts.len(), 3);
        let plan = plan_uninstall(&manifest, &[ComponentId::Files], false).unwrap();
        assert_eq!(plan.shortcuts_to_remove.len(), 3);
        assert!(plan.shortcuts_to_remove.iter().any(
            |s| s.root == ShortcutRootKind::Desktop && s.name == "WinShell 文件资源管理器.lnk"
        ));
        let updated = plan.updated_manifest.unwrap();
        assert!(updated.shortcuts.is_empty());

        // Shortcuts belonging to components not installed in the manifest are rejected.
        let bad = legacy_manifest_text(
            &[ComponentId::Files],
            &[("desktop", "WinShell 任务管理器.lnk", "win-taskmgr.exe")],
        );
        assert!(parse_manifest(&bad).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_manifest_is_none() {
        let dir = temp_dir("missing");
        assert!(load_manifest(&dir).unwrap().is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_manifest_is_rejected() {
        let dir = temp_dir("corrupt");
        let manifest = sample_manifest(&dir, &[ComponentId::Files]);
        save_manifest(&dir, &manifest).unwrap();
        let path = manifest_path(&dir);
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replace("win-shell.exe", "..\\evil.exe")).unwrap();
        assert!(load_manifest(&dir).is_err());

        // A V2 manifest cannot smuggle legacy GUI file records back in.
        let bad_legacy_file = format!(
            "{HEADER}\ncomponent=files\nfile=win-files.exe\t{}\t1\n",
            "0".repeat(64)
        );
        assert!(parse_manifest(&bad_legacy_file).is_err());

        fs::write(&path, "garbage").unwrap();
        assert!(load_manifest(&dir).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn takeover_manifest_round_trip_and_validation() {
        let dir = temp_dir("takeover");
        let components = [ComponentId::Host, ComponentId::Files, ComponentId::Taskmgr];
        for name in needed_files(&components) {
            fs::write(dir.join(name), format!("payload-{name}")).unwrap();
        }
        let written: Vec<String> = needed_files(&components)
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let record = TakeoverRecord {
            features: vec![
                TakeoverFeature::TaskManager,
                TakeoverFeature::Shell,
                TakeoverFeature::FileManager,
            ],
            services: vec![OptionalService::WerSvc, OptionalService::WSearch],
        };
        let manifest =
            build_after_install(&dir, None, &components, &written, record.clone()).unwrap();
        assert_eq!(manifest.takeover, record.canonical());
        save_manifest(&dir, &manifest).unwrap();
        let loaded = load_manifest(&dir).unwrap().expect("manifest exists");
        assert_eq!(loaded, manifest);
        assert_eq!(
            loaded.takeover.features,
            vec![
                TakeoverFeature::Shell,
                TakeoverFeature::FileManager,
                TakeoverFeature::TaskManager
            ]
        );
        assert_eq!(
            loaded.takeover.services,
            vec![OptionalService::WSearch, OptionalService::WerSvc]
        );

        // A manifest claiming Shell takeover without the Host component must
        // fail closed.
        let path = manifest_path(&dir);
        let original = fs::read_to_string(&path).unwrap();
        fs::write(&path, format!("{original}takeover=evil\n")).unwrap();
        assert!(load_manifest(&dir).is_err());
        fs::write(&path, format!("{original}service=EvilSvc\n")).unwrap();
        assert!(load_manifest(&dir).is_err());

        // Files-only manifest with Shell takeover must be rejected.
        let files_dir = temp_dir("takeover-mismatch");
        fs::write(files_dir.join("win-shell.exe"), "payload").unwrap();
        let files_only = build_after_install(
            &files_dir,
            None,
            &[ComponentId::Files],
            &["win-shell.exe".to_string()],
            TakeoverRecord {
                features: vec![TakeoverFeature::Shell],
                services: Vec::new(),
            },
        );
        assert!(files_only.is_err());
        // Shared win-shell.exe does not let Files claim Task Manager takeover.
        let taskmgr_mismatch = build_after_install(
            &files_dir,
            None,
            &[ComponentId::Files],
            &["win-shell.exe".to_string()],
            TakeoverRecord {
                features: vec![TakeoverFeature::TaskManager],
                services: Vec::new(),
            },
        );
        assert!(taskmgr_mismatch.is_err());
        let _ = fs::remove_dir_all(&files_dir);

        // Uninstall Host while Files remains restores the Shell snapshot and
        // clears Shell+FileManager from the updated manifest.
        let plan = plan_uninstall(&manifest, &[ComponentId::Host], false).unwrap();
        assert_eq!(
            plan.takeover_plan.actions,
            vec![crate::takeover::RestoreAction::Shell]
        );
        let updated = plan.updated_manifest.unwrap();
        assert_eq!(
            updated.takeover.features,
            vec![TakeoverFeature::TaskManager]
        );
        assert_eq!(updated.takeover.services, manifest.takeover.services);

        // Full uninstall restores everything.
        let final_plan = plan_uninstall(&manifest, &[], true).unwrap();
        assert_eq!(
            final_plan.takeover_plan.actions,
            vec![
                crate::takeover::RestoreAction::Shell,
                crate::takeover::RestoreAction::TaskManager,
                crate::takeover::RestoreAction::Services
            ]
        );
        assert!(final_plan.takeover_plan.updated_record.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn uninstall_keeps_shared_files() {
        let dir = temp_dir("shared");
        let manifest = sample_manifest(&dir, &[ComponentId::Files, ComponentId::Host]);
        let plan = plan_uninstall(&manifest, &[ComponentId::Host], false).unwrap();
        assert_eq!(plan.target_components, vec![ComponentId::Host]);
        assert_eq!(plan.remaining_components, vec![ComponentId::Files]);
        // Host and files share win-shell.exe; only host-only files are removed.
        assert!(
            !plan
                .files_to_remove
                .iter()
                .any(|f| f.name == "win-shell.exe")
        );
        assert!(
            plan.files_to_remove
                .iter()
                .any(|f| f.name == "win-shell-launcher.exe")
        );
        assert!(
            plan.files_to_remove
                .iter()
                .any(|f| f.name == "win_shellhook.dll")
        );
        assert!(
            plan.files_to_remove
                .iter()
                .any(|f| f.name == "restore-shell.ps1")
        );
        let updated = plan.updated_manifest.unwrap();
        assert_eq!(updated.components, vec![ComponentId::Files]);
        assert_eq!(updated.files.len(), 1);
        assert!(updated.shortcuts.is_empty());

        let final_plan = plan_uninstall(&updated, &[], true).unwrap();
        assert!(final_plan.remaining_components.is_empty());
        assert!(final_plan.updated_manifest.is_none());
        assert_eq!(final_plan.files_to_remove.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn uninstall_rejects_uninstalled_component() {
        let dir = temp_dir("missing-component");
        let manifest = sample_manifest(&dir, &[ComponentId::Files]);
        let err = plan_uninstall(&manifest, &[ComponentId::Start], false).unwrap_err();
        assert!(err.contains("未安装"));
        assert!(plan_uninstall(&manifest, &[], false).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_manifest_missing_newer_component_file_loads_uninstalls_and_upgrades() {
        let dir = temp_dir("legacy-missing-newer-file");
        let all = [
            ComponentId::Host,
            ComponentId::Files,
            ComponentId::Taskmgr,
            ComponentId::Start,
            ComponentId::Tools,
        ];
        let full = sample_legacy_manifest(&dir, &all);
        assert_eq!(full.layout, ManifestLayout::Legacy);
        // Reproduce the real pre-island manifest: every old record is valid,
        // win-island.exe simply did not exist yet (neither on disk nor in the
        // manifest).
        let mut legacy = full.clone();
        legacy.files.retain(|file| file.name != "win-island.exe");
        fs::remove_file(dir.join("win-island.exe")).unwrap();
        save_manifest(&dir, &legacy).unwrap();
        let loaded = load_manifest(&dir)
            .unwrap()
            .expect("legacy manifest must load");
        assert_eq!(loaded.layout, ManifestLayout::Legacy);
        assert_eq!(loaded.files.len(), full.files.len() - 1);
        assert!(
            !loaded
                .files
                .iter()
                .any(|file| file.name == "win-island.exe")
        );

        // Partial uninstall keeping Host must not fail because the legacy
        // manifest lacks the newly introduced Host file record.
        let plan = plan_uninstall(&loaded, &[ComponentId::Files], false).unwrap();
        let updated = plan.updated_manifest.expect("remaining host manifest");
        assert_eq!(updated.layout, ManifestLayout::Legacy);
        assert!(
            !updated
                .files
                .iter()
                .any(|file| file.name == "win-island.exe")
        );

        // Partial upgrade that still writes a legacy exe (no win-shell.exe)
        // keeps legacy layout and leaves missing records untracked/absent.
        let written_taskmgr = vec!["win-taskmgr.exe".to_string()];
        fs::write(dir.join("win-taskmgr.exe"), "new-taskmgr-payload").unwrap();
        let partial = build_after_install(
            &dir,
            Some(&loaded),
            &[ComponentId::Taskmgr],
            &written_taskmgr,
            TakeoverRecord::default(),
        )
        .unwrap();
        assert_eq!(partial.layout, ManifestLayout::Legacy);
        assert!(
            !partial
                .files
                .iter()
                .any(|file| file.name == "win-island.exe")
        );
        save_manifest(&dir, &partial).unwrap();
        assert_eq!(
            load_manifest(&dir).unwrap().unwrap().components,
            partial.components
        );

        // If the missing legacy file is already present on disk (partial
        // upgrade not touching Host), the builder adopts and hashes it.
        fs::write(dir.join("win-island.exe"), "island-payload").unwrap();
        let written_tools: Vec<String> = needed_files(&[ComponentId::Tools])
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        let adopted = build_after_install(
            &dir,
            Some(&loaded),
            &[ComponentId::Tools],
            &written_tools,
            TakeoverRecord::default(),
        )
        .unwrap();
        assert_eq!(adopted.layout, ManifestLayout::Legacy);
        assert!(
            adopted
                .files
                .iter()
                .any(|file| file.name == "win-island.exe")
        );

        // Full upgrade writes win-shell.exe + helpers and switches to V2:
        // legacy GUI records are dropped and the manifest reloads as SingleExe.
        for name in needed_files(&all) {
            fs::write(dir.join(name), format!("new-{name}-payload")).unwrap();
        }
        let written_all: Vec<String> = needed_files(&all)
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        let upgraded = build_after_install(
            &dir,
            Some(&loaded),
            &all,
            &written_all,
            TakeoverRecord::default(),
        )
        .unwrap();
        assert_eq!(upgraded.layout, ManifestLayout::SingleExe);
        assert!(
            upgraded
                .files
                .iter()
                .any(|file| file.name == "win-shell.exe")
        );
        assert!(
            !upgraded
                .files
                .iter()
                .any(|file| LEGACY_GUI_FILES.contains(&file.name.as_str()))
        );
        save_manifest(&dir, &upgraded).unwrap();
        let reloaded = load_manifest(&dir).unwrap().expect("upgraded manifest");
        assert_eq!(reloaded.layout, ManifestLayout::SingleExe);
        assert_eq!(reloaded.files.len(), needed_files(&all).len());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_gui_cleanup_only_lists_legacy_manifests() {
        let dir = temp_dir("legacy-cleanup");
        let legacy = sample_legacy_manifest(&dir, &[ComponentId::Host]);
        let cleanup = legacy_gui_files_to_cleanup(&legacy);
        let names: Vec<&str> = cleanup.iter().map(|file| file.name.as_str()).collect();
        assert!(names.contains(&"win-shell-host.exe"));
        assert!(names.contains(&"win-files.exe"));
        assert!(names.contains(&"win-island.exe"));
        assert!(!names.contains(&"win-shell-install.exe"));

        let new = sample_manifest(&dir, &[ComponentId::Host]);
        assert!(legacy_gui_files_to_cleanup(&new).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}

//! Backup snapshots of registry values touched by shell integration.
//!
//! The on-disk format is a small, strictly validated line format with hex
//! encoded UTF-8/bytes so arbitrary paths, quotes and non-ASCII labels round
//! trip without escaping bugs. A corrupt backup is rejected as a whole; we
//! never restore partially parsed data.

use std::collections::HashSet;
use std::fmt;
use std::path::Path;

use crate::plan::is_planned_target;
use crate::registry::{Hive, RegValueData};

const HEADER: &str = "WIN_SHELL_SETUP_BACKUP_V2";

/// Prior state of one logical registry value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedValue {
    /// Logical hive (`HKLM` entries are remapped to the drill base in drill mode).
    pub hive: Hive,
    /// Logical subkey (without hive or drill prefix).
    pub subkey: String,
    /// Value name; empty string means the key's default value.
    pub name: String,
    /// Whether the value existed before installation.
    pub existed: bool,
    pub value: Option<RegValueData>,
    /// Whether the target subkey itself existed before installation (even if
    /// the value did not). Preserves pre-existing empty keys on restore.
    pub key_existed: bool,
}

impl SavedValue {
    pub fn capture(hive: Hive, subkey: &str, name: &str, value: Option<RegValueData>) -> Self {
        Self {
            hive,
            subkey: subkey.to_string(),
            name: name.to_string(),
            existed: value.is_some(),
            key_existed: value.is_some(),
            value,
        }
    }

    /// Captures a value together with whether its subkey existed beforehand.
    pub fn capture_with_key_state(
        hive: Hive,
        subkey: &str,
        name: &str,
        key_existed: bool,
        value: Option<RegValueData>,
    ) -> Self {
        Self {
            hive,
            subkey: subkey.to_string(),
            name: name.to_string(),
            existed: value.is_some(),
            key_existed,
            value,
        }
    }
}

/// All prior values captured before installation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackupSnapshot {
    pub entries: Vec<SavedValue>,
}

impl BackupSnapshot {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn existing_count(&self) -> usize {
        self.entries.iter().filter(|entry| entry.existed).count()
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

fn hex_decode(text: &str) -> Result<Vec<u8>, String> {
    if !text.len().is_multiple_of(2) {
        return Err(win_locale::tr("十六进制长度为奇数").to_string());
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let nibble = |b: u8| -> Result<u8, String> {
        match b {
            b'0'..=b'9' => Ok(b - b'0'),
            b'a'..=b'f' => Ok(b - b'a' + 10),
            b'A'..=b'F' => Ok(b - b'A' + 10),
            _ => Err(win_locale::tr("包含非法十六进制字符").to_string()),
        }
    };
    for pair in bytes.as_chunks::<2>().0 {
        out.push((nibble(pair[0])? << 4) | nibble(pair[1])?);
    }
    Ok(out)
}

fn encode_data(value: &RegValueData) -> (String, Vec<u8>) {
    match value {
        RegValueData::Sz(text) => ("sz".to_string(), text.as_bytes().to_vec()),
        RegValueData::ExpandSz(text) => ("expand_sz".to_string(), text.as_bytes().to_vec()),
        RegValueData::Dword(number) => ("dword".to_string(), number.to_le_bytes().to_vec()),
        RegValueData::Binary { kind, bytes } => (format!("binary:{kind}"), bytes.clone()),
    }
}

fn decode_data(kind: &str, bytes: &[u8]) -> Result<RegValueData, String> {
    match kind {
        "sz" => String::from_utf8(bytes.to_vec())
            .map(RegValueData::Sz)
            .map_err(|_| win_locale::tr("REG_SZ 数据不是合法 UTF-8").to_string()),
        "expand_sz" => String::from_utf8(bytes.to_vec())
            .map(RegValueData::ExpandSz)
            .map_err(|_| win_locale::tr("REG_EXPAND_SZ 数据不是合法 UTF-8").to_string()),
        "dword" => {
            if bytes.len() != 4 {
                return Err(win_locale::tr("REG_DWORD 数据长度不是 4 字节").to_string());
            }
            Ok(RegValueData::Dword(u32::from_le_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3],
            ])))
        }
        other => {
            let kind = other
                .strip_prefix("binary:")
                .ok_or_else(|| win_locale::tr_format!("未知的数据类型描述: {other}"))?
                .parse::<u32>()
                .map_err(|_| win_locale::tr_format!("非法二进制类型号: {other}"))?;
            Ok(RegValueData::Binary {
                kind,
                bytes: bytes.to_vec(),
            })
        }
    }
}

/// Encodes a snapshot into the text format.
pub fn encode_snapshot(snapshot: &BackupSnapshot) -> String {
    let mut out = String::new();
    out.push_str(HEADER);
    out.push('\n');
    for entry in &snapshot.entries {
        let (kind, data) = match (&entry.value, entry.existed) {
            (Some(value), true) => {
                let (kind, bytes) = encode_data(value);
                (kind, hex_encode(&bytes))
            }
            _ => ("none".to_string(), String::new()),
        };
        out.push_str("entry\t");
        out.push_str(entry.hive.label());
        out.push('\t');
        out.push(if entry.existed { '1' } else { '0' });
        out.push('\t');
        out.push_str(&kind);
        out.push('\t');
        out.push_str(&hex_encode(entry.subkey.as_bytes()));
        out.push('\t');
        out.push_str(&hex_encode(entry.name.as_bytes()));
        out.push('\t');
        out.push_str(&data);
        out.push('\t');
        out.push(if entry.key_existed { '1' } else { '0' });
        out.push('\n');
    }
    out
}

/// Decodes and strictly validates the text format.
pub fn decode_snapshot(text: &str) -> Result<BackupSnapshot, String> {
    let mut lines = text.lines();
    match lines.next() {
        Some(line) if line == HEADER => {}
        Some(_) => return Err(win_locale::tr("备份文件头不匹配").to_string()),
        None => return Err(win_locale::tr("备份文件为空").to_string()),
    }
    let mut entries = Vec::new();
    let mut seen: HashSet<(Hive, String, String)> = HashSet::new();
    for (index, line) in lines.enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() != 8 || parts[0] != "entry" {
            return Err(win_locale::tr_format!("第 {} 行格式错误", index + 2));
        }
        let hive = Hive::from_label(parts[1])
            .ok_or_else(|| win_locale::tr_format!("第 {} 行 hive 非法", index + 2))?;
        let existed = match parts[2] {
            "1" => true,
            "0" => false,
            _ => {
                return Err(win_locale::tr_format!(
                    "第 {} 行 existed 标志非法",
                    index + 2
                ));
            }
        };
        let subkey = String::from_utf8(hex_decode(parts[4])?)
            .map_err(|_| win_locale::tr_format!("第 {} 行 subkey 不是合法 UTF-8", index + 2))?;
        if subkey.trim().is_empty() {
            return Err(win_locale::tr_format!("第 {} 行 subkey 为空", index + 2));
        }
        let name = String::from_utf8(hex_decode(parts[5])?)
            .map_err(|_| win_locale::tr_format!("第 {} 行 name 不是合法 UTF-8", index + 2))?;
        let data = hex_decode(parts[6])?;
        let value = if existed {
            if parts[3] == "none" {
                return Err(win_locale::tr_format!("第 {} 行缺少数据类型", index + 2));
            }
            Some(decode_data(parts[3], &data)?)
        } else {
            if parts[3] != "none" || !data.is_empty() {
                return Err(win_locale::tr_format!(
                    "第 {} 行未存在值却携带数据",
                    index + 2
                ));
            }
            None
        };
        let key_existed = match parts[7] {
            "1" => true,
            "0" => false,
            _ => {
                return Err(win_locale::tr_format!(
                    "第 {} 行 key_existed 标志非法",
                    index + 2
                ));
            }
        };
        if !seen.insert((hive, subkey.clone(), name.clone())) {
            return Err(win_locale::tr_format!("第 {} 行是重复目标", index + 2));
        }
        entries.push(SavedValue {
            hive,
            subkey,
            name,
            existed,
            value,
            key_existed,
        });
    }
    if entries.is_empty() {
        return Err(win_locale::tr("备份文件没有任何条目").to_string());
    }
    Ok(BackupSnapshot { entries })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadBackupError {
    NotFound,
    Io(String),
    Corrupt(String),
}

impl fmt::Display for LoadBackupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadBackupError::NotFound => write!(f, "{}", win_locale::tr_format!("未找到备份文件")),
            LoadBackupError::Io(message) => write!(
                f,
                "{}",
                win_locale::tr_format!("读取备份文件失败：{message}")
            ),
            LoadBackupError::Corrupt(message) => {
                write!(f, "{}", win_locale::tr_format!("备份文件损坏：{message}"))
            }
        }
    }
}

/// Creates a brand-new snapshot file and syncs it. Never overwrites an existing
/// path (even if one appears after the caller's existence check), so a repeated
/// or concurrent install can never destroy the original backup.
pub fn save_snapshot(path: &Path, snapshot: &BackupSnapshot) -> std::io::Result<()> {
    use std::io::Write as _;

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    if let Err(error) = file
        .write_all(encode_snapshot(snapshot).as_bytes())
        .and_then(|_| file.sync_all())
    {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

/// Loads and validates a snapshot.
pub fn load_snapshot(path: &Path) -> Result<BackupSnapshot, LoadBackupError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(LoadBackupError::NotFound);
        }
        Err(error) => return Err(LoadBackupError::Io(error.to_string())),
    };
    decode_snapshot(&text).map_err(LoadBackupError::Corrupt)
}

/// Refuses to restore machine-wide values from backups unless they are the
/// stock Windows defaults this shell may legitimately restore:
/// - Winlogon `Shell` may be absent or `explorer.exe` (never an arbitrary command);
/// - IFEO `explorer.exe\Debugger` may only be absent (never an arbitrary command).
///
/// Per-user HKCU entries remain allowed because the user can already edit them.
pub fn validate_shell_snapshot_safety(snapshot: &BackupSnapshot) -> Result<(), String> {
    for entry in &snapshot.entries {
        if !is_planned_target(entry.hive, &entry.subkey, &entry.name) {
            return Err(win_locale::tr_format!(
                "备份包含计划外的注册表目标（{}\\{}\\{}），已拒绝恢复",
                match entry.hive {
                    Hive::Hkcu => "HKCU",
                    Hive::Hklm => "HKLM",
                },
                entry.subkey,
                entry.name
            ));
        }
        if entry.hive != Hive::Hklm {
            continue;
        }
        let is_winlogon_shell = entry
            .subkey
            .eq_ignore_ascii_case(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon")
            && entry.name.eq_ignore_ascii_case("Shell");
        let is_explorer_ifoe = entry
            .subkey
            .eq_ignore_ascii_case(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\explorer.exe")
            && entry.name.eq_ignore_ascii_case("Debugger");
        if is_winlogon_shell {
            if !entry.key_existed {
                return Err(win_locale::tr_format!(
                    "备份中的 HKLM Winlogon 键状态异常（{}\\{}），已拒绝恢复",
                    entry.subkey,
                    entry.name
                ));
            }
            if entry.existed {
                let stock = match entry.value.as_ref() {
                    Some(RegValueData::Sz(text)) | Some(RegValueData::ExpandSz(text)) => text
                        .trim()
                        .trim_matches('"')
                        .eq_ignore_ascii_case("explorer.exe"),
                    _ => false,
                };
                if !stock {
                    return Err(win_locale::tr_format!(
                        "备份包含非默认的 HKLM Winlogon Shell 原值（{}\\{}），为避免篡改风险已拒绝自动恢复",
                        entry.subkey,
                        entry.name
                    ));
                }
            }
        } else if is_explorer_ifoe {
            if entry.existed {
                return Err(win_locale::tr_format!(
                    "备份包含非默认的 HKLM IFEO Debugger 原值（{}\\{}），为避免篡改风险已拒绝自动恢复",
                    entry.subkey,
                    entry.name
                ));
            }
        } else {
            return Err(win_locale::tr_format!(
                "备份包含不受支持的 HKLM 目标（{}\\{}），已拒绝恢复",
                entry.subkey,
                entry.name
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_text_round_trips_all_value_types() {
        let snapshot = BackupSnapshot {
            entries: vec![
                SavedValue::capture(
                    Hive::Hkcu,
                    r"Software\Classes\Directory\shell",
                    "",
                    Some(RegValueData::Sz(r#""C:\Windows\explorer.exe" "%1""#.into())),
                ),
                SavedValue::capture(
                    Hive::Hklm,
                    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\explorer.exe",
                    "Debugger",
                    Some(RegValueData::ExpandSz(r"%SystemRoot%\debug.exe".into())),
                ),
                SavedValue::capture(
                    Hive::Hkcu,
                    r"Software\Demo",
                    "Num",
                    Some(RegValueData::Dword(7)),
                ),
                SavedValue::capture(
                    Hive::Hkcu,
                    r"Software\Demo",
                    "Bin",
                    Some(RegValueData::Binary {
                        kind: 3,
                        bytes: vec![0, 1, 255],
                    }),
                ),
                SavedValue::capture(Hive::Hkcu, r"Software\Demo", "Missing", None),
                SavedValue::capture_with_key_state(
                    Hive::Hkcu,
                    r"Software\Classes\EmptyKey",
                    "",
                    true,
                    None,
                ),
            ],
        };
        let encoded = encode_snapshot(&snapshot);
        assert!(encoded.starts_with(HEADER));
        assert_eq!(decode_snapshot(&encoded), Ok(snapshot));
    }

    #[test]
    fn corrupt_or_truncated_backups_are_rejected() {
        assert!(decode_snapshot("").is_err());
        assert!(decode_snapshot("WRONG\n").is_err());
        assert!(decode_snapshot(&format!("{HEADER}\nentry\tHKCU\t1\tzz\t00\t\t\t0\n")).is_err());
        assert!(decode_snapshot(&format!("{HEADER}\nentry\tHKCU\t0\tsz\t00\t\t00\t0\n")).is_err());
        assert!(decode_snapshot(&format!("{HEADER}\nentry\tBOGUS\t0\tnone\t00\t\t\t0\n")).is_err());
        // Missing/extra fields and bad key_existed flags fail cleanly.
        assert!(decode_snapshot(&format!("{HEADER}\nentry\tHKCU\t0\tnone\t00\t\t\n")).is_err());
        assert!(decode_snapshot(&format!("{HEADER}\nentry\tHKCU\t0\tnone\t00\t\t\t2\n")).is_err());
        // Odd hex digits must fail cleanly.
        assert!(decode_snapshot(&format!("{HEADER}\nentry\tHKCU\t0\tnone\t0\t\t\t0\n")).is_err());
        // A header-only (truncated) backup must never be accepted as an empty restore.
        assert!(decode_snapshot(&format!("{HEADER}\n")).is_err());
        assert!(decode_snapshot(&format!("{HEADER}\n\n")).is_err());
        // Duplicate targets are rejected instead of silently overwriting twice.
        let dup_line = "entry\tHKCU\t0\tnone\t536f6674776172655c44656d6f\t\t\t0";
        assert!(decode_snapshot(&format!("{HEADER}\n{dup_line}\n{dup_line}\n")).is_err());
        // Old V1 backups must be rejected with a header mismatch, not half-parsed.
        assert!(
            decode_snapshot("WIN_SHELL_SETUP_BACKUP_V1\nentry\tHKCU\t0\tnone\t00\t\t\n").is_err()
        );
    }

    #[test]
    fn save_and_load_snapshot_round_trip() {
        let path =
            std::env::temp_dir().join(format!("win-shell-setup-ut-{}.bak", std::process::id()));
        let _ = std::fs::remove_file(&path);
        assert_eq!(load_snapshot(&path), Err(LoadBackupError::NotFound));
        let snapshot = BackupSnapshot {
            entries: vec![SavedValue::capture(
                Hive::Hkcu,
                r"Software\Demo",
                "Shell",
                Some(RegValueData::Sz("值".into())),
            )],
        };
        save_snapshot(&path, &snapshot).unwrap();
        assert_eq!(load_snapshot(&path), Ok(snapshot));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn save_snapshot_refuses_to_overwrite_existing_file() {
        let path = std::env::temp_dir().join(format!(
            "win-shell-setup-overwrite-{}.bak",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let first = BackupSnapshot {
            entries: vec![SavedValue::capture(
                Hive::Hkcu,
                r"Software\Demo",
                "Shell",
                Some(RegValueData::Sz("original".into())),
            )],
        };
        let second = BackupSnapshot {
            entries: vec![SavedValue::capture(
                Hive::Hkcu,
                r"Software\Demo",
                "Shell",
                Some(RegValueData::Sz("replacement".into())),
            )],
        };
        save_snapshot(&path, &first).unwrap();
        let before = std::fs::read_to_string(&path).unwrap();
        let error = save_snapshot(&path, &second).expect_err("must not overwrite");
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        assert_eq!(load_snapshot(&path), Ok(first));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn snapshot_safety_rejects_malicious_hklm_and_accepts_stock_values() {
        let winlogon = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
        let ifeo = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\explorer.exe";
        let malicious = BackupSnapshot {
            entries: vec![SavedValue::capture(
                Hive::Hklm,
                winlogon,
                "Shell",
                Some(RegValueData::Sz(r"C:\evil.exe".into())),
            )],
        };
        assert!(validate_shell_snapshot_safety(&malicious).is_err());

        let stock = BackupSnapshot {
            entries: vec![SavedValue::capture(
                Hive::Hklm,
                winlogon,
                "Shell",
                Some(RegValueData::Sz("explorer.exe".into())),
            )],
        };
        assert!(validate_shell_snapshot_safety(&stock).is_ok());

        let ifeo_present = BackupSnapshot {
            entries: vec![SavedValue::capture(
                Hive::Hklm,
                ifeo,
                "Debugger",
                Some(RegValueData::Sz(r"C:\evil.exe".into())),
            )],
        };
        assert!(validate_shell_snapshot_safety(&ifeo_present).is_err());

        let hkcu = BackupSnapshot {
            entries: vec![SavedValue::capture(
                Hive::Hkcu,
                r"Software\Classes\Directory\shell",
                "",
                Some(RegValueData::Sz("OpenInWinShell".into())),
            )],
        };
        assert!(validate_shell_snapshot_safety(&hkcu).is_ok());
    }
}

//! Minimal safe-ish registry wrappers built on documented Win32 registry APIs.
//!
//! All handles are wrapped in RAII guards; every function propagates raw Win32
//! error codes (the caller renders friendly messages).

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_CREATE_SUB_KEY, KEY_READ, KEY_SET_VALUE,
    REG_DWORD, REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
    RegCreateKeyExW, RegDeleteKeyW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW,
    RegQueryInfoKeyW, RegQueryValueExW, RegSetValueExW,
};

/// Registry hive used by a logical target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hive {
    Hkcu,
    Hklm,
}

impl Hive {
    pub fn label(self) -> &'static str {
        match self {
            Hive::Hkcu => "HKCU",
            Hive::Hklm => "HKLM",
        }
    }

    pub fn from_label(text: &str) -> Option<Self> {
        match text.trim().to_ascii_uppercase().as_str() {
            "HKCU" => Some(Hive::Hkcu),
            "HKLM" => Some(Hive::Hklm),
            _ => None,
        }
    }

    pub fn raw(self) -> HKEY {
        match self {
            Hive::Hkcu => HKEY_CURRENT_USER,
            Hive::Hklm => HKEY_LOCAL_MACHINE,
        }
    }
}

/// A registry value in a lossless-enough form for backup and restore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegValueData {
    Sz(String),
    ExpandSz(String),
    Dword(u32),
    /// Any other value type is preserved byte-for-byte together with its type.
    Binary {
        kind: u32,
        bytes: Vec<u8>,
    },
}

impl RegValueData {
    /// Human-readable rendering for plan/status output.
    pub fn display(&self) -> String {
        match self {
            RegValueData::Sz(text) => format!("REG_SZ \"{text}\""),
            RegValueData::ExpandSz(text) => format!("REG_EXPAND_SZ \"{text}\""),
            RegValueData::Dword(value) => format!("REG_DWORD 0x{value:08X} ({value})"),
            RegValueData::Binary { kind, bytes } => {
                format!("REG_TYPE_{kind} ({} bytes)", bytes.len())
            }
        }
    }
}

struct RegKey(HKEY);

impl Drop for RegKey {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn win32_error(rc: windows::Win32::Foundation::WIN32_ERROR) -> u32 {
    rc.0
}

fn decode(ty: REG_VALUE_TYPE, bytes: &[u8]) -> RegValueData {
    let utf16_text = || {
        let mut units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        while units.last() == Some(&0) {
            units.pop();
        }
        String::from_utf16_lossy(&units)
    };
    if ty == REG_SZ {
        RegValueData::Sz(utf16_text())
    } else if ty == REG_EXPAND_SZ {
        RegValueData::ExpandSz(utf16_text())
    } else if ty == REG_DWORD && bytes.len() >= 4 {
        RegValueData::Dword(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    } else {
        RegValueData::Binary {
            kind: ty.0,
            bytes: bytes.to_vec(),
        }
    }
}

fn encode(value: &RegValueData) -> (REG_VALUE_TYPE, Vec<u8>) {
    fn utf16_bytes(text: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(text.len() * 2 + 2);
        for unit in text.encode_utf16().chain(std::iter::once(0)) {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out
    }
    match value {
        RegValueData::Sz(text) => (REG_SZ, utf16_bytes(text)),
        RegValueData::ExpandSz(text) => (REG_EXPAND_SZ, utf16_bytes(text)),
        RegValueData::Dword(number) => (REG_DWORD, number.to_le_bytes().to_vec()),
        RegValueData::Binary { kind, bytes } => (REG_VALUE_TYPE(*kind), bytes.clone()),
    }
}

/// Reads a value; returns `Ok(None)` when either the key or the value is absent.
pub fn read_value(hive: HKEY, subkey: &str, name: &str) -> Result<Option<RegValueData>, u32> {
    let subkey_w = wide(subkey);
    let mut raw = HKEY::default();
    let rc = unsafe {
        RegOpenKeyExW(
            hive,
            windows::core::PCWSTR(subkey_w.as_ptr()),
            None,
            KEY_READ,
            &mut raw,
        )
    };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if rc != ERROR_SUCCESS {
        return Err(win32_error(rc));
    }
    let key = RegKey(raw);
    let name_w = wide(name);
    let mut value_type = REG_VALUE_TYPE(0);
    let mut size = 0u32;
    let rc = unsafe {
        RegQueryValueExW(
            key.0,
            windows::core::PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut value_type),
            None,
            Some(&mut size),
        )
    };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if rc != ERROR_SUCCESS {
        return Err(win32_error(rc));
    }
    let mut buffer = vec![0u8; size as usize];
    if size > 0 {
        let mut written = size;
        let rc = unsafe {
            RegQueryValueExW(
                key.0,
                windows::core::PCWSTR(name_w.as_ptr()),
                None,
                Some(&mut value_type),
                Some(buffer.as_mut_ptr()),
                Some(&mut written),
            )
        };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if rc != ERROR_SUCCESS {
            return Err(win32_error(rc));
        }
        buffer.truncate(written as usize);
    }
    Ok(Some(decode(value_type, &buffer)))
}

/// Creates `subkey` under `hive`, retrying the documented transient
/// `ERROR_KEY_DELETED (1018)` failure. That error can surface when another
/// drill session concurrently prunes the shared `win-shell-rs-drill` parent
/// between deleting its own id key and a sibling recreating its path; the
/// next attempt recreates the pruned parent and succeeds.
fn create_key_with_retry(hive: HKEY, subkey_w: &[u16]) -> (WIN32_ERROR, HKEY) {
    const ERROR_KEY_DELETED: u32 = 1018;
    let mut rc = WIN32_ERROR(ERROR_KEY_DELETED);
    for attempt in 0..8 {
        let mut raw = HKEY::default();
        rc = unsafe {
            RegCreateKeyExW(
                hive,
                windows::core::PCWSTR(subkey_w.as_ptr()),
                None,
                windows::core::PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE | KEY_CREATE_SUB_KEY,
                None,
                &mut raw,
                None,
            )
        };
        if rc.0 != ERROR_KEY_DELETED {
            return (rc, raw);
        }
        if attempt < 7 {
            std::thread::yield_now();
        }
    }
    (rc, HKEY::default())
}

/// Opens (creating if necessary) a key with write access without touching values.
pub fn ensure_writable(hive: HKEY, subkey: &str) -> Result<(), u32> {
    let subkey_w = wide(subkey);
    let (rc, raw) = create_key_with_retry(hive, &subkey_w);
    if rc == ERROR_SUCCESS {
        drop(RegKey(raw));
        Ok(())
    } else {
        Err(win32_error(rc))
    }
}

/// Creates the key if needed and writes a value.
pub fn write_value(hive: HKEY, subkey: &str, name: &str, value: &RegValueData) -> Result<(), u32> {
    let subkey_w = wide(subkey);
    let (rc, raw) = create_key_with_retry(hive, &subkey_w);
    if rc != ERROR_SUCCESS {
        return Err(win32_error(rc));
    }
    let key = RegKey(raw);
    let name_w = wide(name);
    let (ty, bytes) = encode(value);
    let rc = unsafe {
        RegSetValueExW(
            key.0,
            windows::core::PCWSTR(name_w.as_ptr()),
            None,
            ty,
            Some(&bytes),
        )
    };
    if rc == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(win32_error(rc))
    }
}

/// Deletes a value; returns `Ok(true)` if it existed, `Ok(false)` if absent.
pub fn delete_value(hive: HKEY, subkey: &str, name: &str) -> Result<bool, u32> {
    let subkey_w = wide(subkey);
    let mut raw = HKEY::default();
    let rc = unsafe {
        RegOpenKeyExW(
            hive,
            windows::core::PCWSTR(subkey_w.as_ptr()),
            None,
            KEY_SET_VALUE,
            &mut raw,
        )
    };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    if rc != ERROR_SUCCESS {
        return Err(win32_error(rc));
    }
    let key = RegKey(raw);
    let name_w = wide(name);
    let rc = unsafe { RegDeleteValueW(key.0, windows::core::PCWSTR(name_w.as_ptr())) };
    if rc == ERROR_SUCCESS {
        Ok(true)
    } else if rc == ERROR_FILE_NOT_FOUND {
        Ok(false)
    } else {
        Err(win32_error(rc))
    }
}

/// Deletes `subkey` only when it has no subkeys **and no values** left.
///
/// `RegDeleteKeyW` alone would remove a key together with its values even if
/// sibling values still exist, so check counts first (best effort).
pub fn delete_key_if_empty(hive: HKEY, subkey: &str) {
    let subkey_w = wide(subkey);
    let mut raw = HKEY::default();
    let rc = unsafe {
        RegOpenKeyExW(
            hive,
            windows::core::PCWSTR(subkey_w.as_ptr()),
            None,
            KEY_READ,
            &mut raw,
        )
    };
    if rc != ERROR_SUCCESS {
        return;
    }
    let key = RegKey(raw);
    let mut subkeys = 0u32;
    let mut values = 0u32;
    let rc = unsafe {
        RegQueryInfoKeyW(
            key.0,
            None,
            None,
            None,
            Some(&mut subkeys),
            None,
            None,
            Some(&mut values),
            None,
            None,
            None,
            None,
        )
    };
    drop(key);
    if rc == ERROR_SUCCESS && subkeys == 0 && values == 0 {
        unsafe {
            let _ = RegDeleteKeyW(hive, windows::core::PCWSTR(subkey_w.as_ptr()));
        }
    }
}

/// Recursively deletes a key tree. Only used for throwaway drill prefixes.
pub fn delete_tree(hive: HKEY, subkey: &str) -> Result<(), u32> {
    let subkey_w = wide(subkey);
    let rc = unsafe { RegDeleteTreeW(hive, windows::core::PCWSTR(subkey_w.as_ptr())) };
    if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(win32_error(rc))
    }
}

/// A registry base: either a real hive (empty prefix) or a drill prefix that
/// remaps every logical subkey under `HKCU\Software\win-shell-rs-drill\<id>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegistryBase {
    pub hive: Hive,
    pub prefix: String,
}

impl RegistryBase {
    pub fn hkcu() -> Self {
        Self {
            hive: Hive::Hkcu,
            prefix: String::new(),
        }
    }

    pub fn hklm() -> Self {
        Self {
            hive: Hive::Hklm,
            prefix: String::new(),
        }
    }

    /// Builds an isolated HKCU drill base. The id is restricted to ASCII
    /// alphanumerics, `_` and `-` so it cannot escape the drill container.
    pub fn hkcu_drill(id: &str) -> Result<Self, String> {
        if id.is_empty() || id.len() > 64 {
            return Err(win_locale::tr("演练标识必须为 1..=64 个字符").to_string());
        }
        if !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(
                win_locale::tr("演练标识只能包含 ASCII 字母、数字、下划线和连字符").to_string(),
            );
        }
        Ok(Self {
            hive: Hive::Hkcu,
            prefix: format!(r"Software\win-shell-rs-drill\{id}"),
        })
    }

    pub fn is_drill(&self) -> bool {
        !self.prefix.is_empty()
    }

    /// Full subkey path for a logical subkey.
    pub fn full(&self, logical: &str) -> String {
        let logical = logical.trim_start_matches('\\');
        if self.prefix.is_empty() {
            logical.to_string()
        } else if logical.is_empty() {
            self.prefix.clone()
        } else {
            format!(r"{}\{}", self.prefix.trim_end_matches('\\'), logical)
        }
    }

    pub fn read(&self, subkey: &str, name: &str) -> Result<Option<RegValueData>, u32> {
        read_value(self.hive.raw(), &self.full(subkey), name)
    }

    pub fn write(&self, subkey: &str, name: &str, value: &RegValueData) -> Result<(), u32> {
        write_value(self.hive.raw(), &self.full(subkey), name, value)
    }

    /// Creates `subkey` (and missing parents) if absent, without touching values.
    pub fn ensure_key(&self, subkey: &str) -> Result<(), u32> {
        ensure_writable(self.hive.raw(), &self.full(subkey))
    }

    pub fn delete_value(&self, subkey: &str, name: &str) -> Result<bool, u32> {
        delete_value(self.hive.raw(), &self.full(subkey), name)
    }

    pub fn delete_key_if_empty(&self, subkey: &str) {
        delete_key_if_empty(self.hive.raw(), &self.full(subkey));
    }

    /// Returns whether `subkey` currently exists under this base hive.
    pub fn key_exists(&self, subkey: &str) -> bool {
        let full = wide(&self.full(subkey));
        let mut raw = HKEY::default();
        let rc = unsafe {
            RegOpenKeyExW(
                self.hive.raw(),
                windows::core::PCWSTR(full.as_ptr()),
                None,
                KEY_READ,
                &mut raw,
            )
        };
        if rc == ERROR_SUCCESS {
            drop(RegKey(raw));
            true
        } else {
            false
        }
    }

    /// Removes the whole drill container. Refuses to run on a real hive.
    ///
    /// `RegDeleteTreeW` recursively removes descendants and values but keeps
    /// the target key itself, so the now-empty `<id>` key is deleted explicitly
    /// and the shared `Software\win-shell-rs-drill` parent is pruned when it
    /// became empty.
    pub fn cleanup_drill_tree(&self) -> Result<(), u32> {
        if !self.is_drill() {
            return Err(87);
        }
        delete_tree(self.hive.raw(), &self.prefix)?;
        let prefix_w = wide(&self.prefix);
        let rc =
            unsafe { RegDeleteKeyW(self.hive.raw(), windows::core::PCWSTR(prefix_w.as_ptr())) };
        if rc != ERROR_SUCCESS && rc != ERROR_FILE_NOT_FOUND {
            return Err(win32_error(rc));
        }
        if let Some((parent, _)) = self.prefix.rsplit_once('\\') {
            delete_key_if_empty(self.hive.raw(), parent);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_id(tag: &str) -> String {
        format!("ut-{tag}-{}", std::process::id())
    }

    #[test]
    fn drill_base_rejects_unsafe_ids() {
        assert!(RegistryBase::hkcu_drill("").is_err());
        assert!(RegistryBase::hkcu_drill("a\\b").is_err());
        assert!(RegistryBase::hkcu_drill("a/b").is_err());
        assert!(RegistryBase::hkcu_drill("ok_id-1").is_ok());
        let base = RegistryBase::hkcu_drill("ok_id-1").unwrap();
        assert_eq!(
            base.full(r"Software\Classes\Directory"),
            r"Software\win-shell-rs-drill\ok_id-1\Software\Classes\Directory"
        );
        assert_eq!(RegistryBase::hkcu().full(r"Software\X"), r"Software\X");
    }

    #[test]
    fn values_round_trip_under_drill_key() {
        let base = RegistryBase::hkcu_drill(&unique_id("reg")).unwrap();
        let _ = base.cleanup_drill_tree();
        let subkey = r"Software\Classes\Demo";
        assert_eq!(base.read(subkey, "").unwrap(), None);
        // Reading a missing value under an existing key is also None.
        base.write(subkey, "sz", &RegValueData::Sz("值 with space".into()))
            .unwrap();
        assert_eq!(
            base.read(subkey, "sz").unwrap(),
            Some(RegValueData::Sz("值 with space".into()))
        );
        base.write(subkey, "", &RegValueData::Sz("default".into()))
            .unwrap();
        base.write(
            subkey,
            "expand",
            &RegValueData::ExpandSz(r"%TEMP%\x".into()),
        )
        .unwrap();
        base.write(subkey, "num", &RegValueData::Dword(42)).unwrap();
        base.write(
            subkey,
            "bin",
            &RegValueData::Binary {
                kind: 3,
                bytes: vec![1, 2, 3, 4],
            },
        )
        .unwrap();
        assert_eq!(
            base.read(subkey, "").unwrap(),
            Some(RegValueData::Sz("default".into()))
        );
        assert_eq!(
            base.read(subkey, "expand").unwrap(),
            Some(RegValueData::ExpandSz(r"%TEMP%\x".into()))
        );
        assert_eq!(
            base.read(subkey, "num").unwrap(),
            Some(RegValueData::Dword(42))
        );
        assert_eq!(
            base.read(subkey, "bin").unwrap(),
            Some(RegValueData::Binary {
                kind: 3,
                bytes: vec![1, 2, 3, 4]
            })
        );
        assert!(base.delete_value(subkey, "num").unwrap());
        assert!(!base.delete_value(subkey, "num").unwrap());
        assert_eq!(base.read(subkey, "num").unwrap(), None);
        // Pruning must not delete a key that still holds sibling values.
        base.delete_key_if_empty(subkey);
        assert_eq!(
            base.read(subkey, "").unwrap(),
            Some(RegValueData::Sz("default".into()))
        );
        base.cleanup_drill_tree().unwrap();
        assert_eq!(base.read(subkey, "").unwrap(), None);
        // The drill id key itself is removed as well (RegDeleteTreeW keeps it).
        assert!(!drill_key_exists(&base.prefix));
    }

    fn drill_key_exists(subkey: &str) -> bool {
        let subkey_w = wide(subkey);
        let mut raw = HKEY::default();
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                windows::core::PCWSTR(subkey_w.as_ptr()),
                None,
                KEY_READ,
                &mut raw,
            )
        };
        if rc == ERROR_SUCCESS {
            let _ = RegKey(raw);
            true
        } else {
            false
        }
    }
}

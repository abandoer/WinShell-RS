//! Optional Explorer "Linux" navigation entries. Windows shows the Linux/WSL
//! node only when the current user has at least one registered distribution;
//! on machines without one the namespace resolves to a blank entry, so the
//! caller must hide it instead of rendering a white placeholder row.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegEnumKeyExW,
    RegOpenKeyExW, RegQueryValueExW,
};
use windows::core::PCWSTR;

const LXSS_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Lxss";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct OwnedKey(HKEY);

impl Drop for OwnedKey {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn read_reg_sz(key: HKEY, name: &str) -> Option<String> {
    let name_w = wide(name);
    let mut value_type = REG_VALUE_TYPE(0);
    let mut size = 0u32;
    let rc = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut value_type),
            None,
            Some(&mut size),
        )
    };
    if rc != ERROR_SUCCESS || value_type != REG_SZ || size < 2 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let mut actual = size;
    let rc = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut value_type),
            Some(buf.as_mut_ptr()),
            Some(&mut actual),
        )
    };
    if rc != ERROR_SUCCESS || value_type != REG_SZ {
        return None;
    }
    let bytes = &buf[..(actual as usize).min(buf.len())];
    let mut units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    while units.last() == Some(&0) {
        units.pop();
    }
    let value = String::from_utf16_lossy(&units);
    (!value.trim().is_empty()).then(|| value.trim().to_string())
}

/// Parses the `WIN_SHELL_WSL_DISTROS` verification override (`;`/`,`/newline
/// separated distribution names).
fn parse_override(raw: &str) -> Vec<String> {
    let mut names: Vec<String> = raw
        .split([';', ',', '\n', '\r'])
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

fn registry_distributions() -> Vec<String> {
    let subkey = wide(LXSS_KEY);
    let mut root = HKEY::default();
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            KEY_READ,
            &mut root,
        )
    };
    if rc != ERROR_SUCCESS {
        return Vec::new();
    }
    let root = OwnedKey(root);
    let mut names = Vec::new();
    let mut index = 0u32;
    loop {
        let mut key_name = [0u16; 256];
        let mut key_len = key_name.len() as u32;
        let rc = unsafe {
            RegEnumKeyExW(
                root.0,
                index,
                Some(windows::core::PWSTR(key_name.as_mut_ptr())),
                &mut key_len,
                None,
                None,
                None,
                None,
            )
        };
        if rc != ERROR_SUCCESS {
            break;
        }
        index += 1;
        let sub_name = String::from_utf16_lossy(&key_name[..key_len as usize]);
        if sub_name.is_empty() {
            continue;
        }
        let sub_w = wide(&sub_name);
        let mut child = HKEY::default();
        let rc =
            unsafe { RegOpenKeyExW(root.0, PCWSTR(sub_w.as_ptr()), None, KEY_READ, &mut child) };
        if rc != ERROR_SUCCESS {
            continue;
        }
        let child = OwnedKey(child);
        if let Some(dist) = read_reg_sz(child.0, "DistributionName") {
            names.push(dist);
        }
    }
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

/// Distribution names registered for the current Windows user under
/// `HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss`.
/// `WIN_SHELL_WSL_DISTROS` is a verification-only override.
pub fn registered_distributions() -> Vec<String> {
    if let Some(raw) = std::env::var_os("WIN_SHELL_WSL_DISTROS") {
        return parse_override(&raw.to_string_lossy());
    }
    registry_distributions()
}

/// True only when at least one WSL distribution is registered; an installed
/// `wsl.exe` stub or Windows optional feature with no distro returns false.
pub fn wsl_available() -> bool {
    !registered_distributions().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_parsing_trims_sorts_and_deduplicates() {
        assert!(parse_override("  ").is_empty());
        assert_eq!(
            parse_override("Ubuntu-24.04; debian ,Ubuntu-24.04\r\nDocker-Desktop"),
            vec!["debian", "Docker-Desktop", "Ubuntu-24.04"]
        );
    }
}

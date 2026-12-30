//! Build-time embedded payload support.
//!
//! `build.rs` gzip-compresses the staged component files from
//! `target/installer-payload` and writes a generated index into `OUT_DIR`.

use std::io::Read;

use flate2::read::GzDecoder;

include!(concat!(env!("OUT_DIR"), "/payload_generated.rs"));

pub fn payload_count() -> usize {
    PAYLOAD.len()
}

pub fn has_payload(name: &str) -> bool {
    PAYLOAD.iter().any(|file| file.name == name)
}

pub fn decode(name: &str) -> Result<Vec<u8>, String> {
    let Some(entry) = PAYLOAD.iter().find(|file| file.name == name) else {
        return Err(win_locale::tr_format!(
            "安装包未嵌入 {name}（请使用 scripts/build-installer.ps1 完整构建安装器）"
        ));
    };
    let mut decoder = GzDecoder::new(entry.gz);
    let mut bytes = Vec::new();
    decoder
        .read_to_end(&mut bytes)
        .map_err(|err| win_locale::tr_format!("解压 {name} 失败：{err}"))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_entries_are_unique() {
        let mut names: Vec<&str> = PAYLOAD.iter().map(|file| file.name).collect();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total);
    }

    #[test]
    fn missing_payload_file_is_reported() {
        let err = decode("__missing__.exe").unwrap_err();
        assert!(err.contains("__missing__.exe"));
    }
}

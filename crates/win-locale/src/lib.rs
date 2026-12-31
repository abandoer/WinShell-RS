//! Follows Windows' own language configuration.
//!
//! Language order comes from `GetUserPreferredUILanguages` (the same list as
//! Settings > Time & language > Language & region), with `GetUserDefaultUILanguage`
//! as a fallback. An optional per-user override lives in
//! `HKCU\Software\WinShell-RS\Language\AppLanguage` (`auto` or any supported
//! language code such as `zh-CN`, `en-US`, `ja-JP`, ...).
//! Fonts are never bundled: the active Windows UI font is read from
//! `SPI_GETICONTITLELOGFONT`, and installed language fonts are used as fallbacks.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Foundation::{ERROR_SUCCESS, LPARAM};
use windows::Win32::Globalization::{
    GetUserDefaultLocaleName, GetUserDefaultUILanguage, GetUserPreferredUILanguages,
    MUI_LANGUAGE_NAME,
};
use windows::Win32::Graphics::Gdi::{
    DEFAULT_CHARSET, EnumFontFamiliesExW, GetDC, LOGFONTW, ReleaseDC, TEXTMETRICW,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegGetValueW, RegSetValueExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETICONTITLELOGFONT, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::{PCWSTR, PWSTR};

mod catalog;
pub use win_locale_macros::tr_format;

const PREF_KEY: &str = r"Software\WinShell-RS\Language";
const PREF_VALUE: &str = "AppLanguage";
pub const PREF_AUTO: &str = "auto";
pub const PREF_ZH_CN: &str = "zh-CN";
pub const PREF_EN_US: &str = "en-US";
pub const PREF_JA_JP: &str = "ja-JP";
pub const PREF_KO_KR: &str = "ko-KR";
pub const PREF_DE_DE: &str = "de-DE";
pub const PREF_FR_FR: &str = "fr-FR";
pub const PREF_ES_ES: &str = "es-ES";
pub const PREF_RU_RU: &str = "ru-RU";
pub const PREF_PT_BR: &str = "pt-BR";
pub const PREF_IT_IT: &str = "it-IT";

/// Supported UI languages. The first variant is the source language; the
/// remaining variants map one-to-one onto the nine translated columns in the
/// generated catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    ZhCn,
    EnUs,
    JaJp,
    KoKr,
    DeDe,
    FrFr,
    EsEs,
    RuRu,
    PtBr,
    ItIt,
}

impl Language {
    pub const ALL: [Language; 10] = [
        Self::ZhCn,
        Self::EnUs,
        Self::JaJp,
        Self::KoKr,
        Self::DeDe,
        Self::FrFr,
        Self::EsEs,
        Self::RuRu,
        Self::PtBr,
        Self::ItIt,
    ];

    /// Supported translations in catalog column order.
    pub const TRANSLATED: [Language; 9] = [
        Self::EnUs,
        Self::JaJp,
        Self::KoKr,
        Self::DeDe,
        Self::FrFr,
        Self::EsEs,
        Self::RuRu,
        Self::PtBr,
        Self::ItIt,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::ZhCn => PREF_ZH_CN,
            Self::EnUs => PREF_EN_US,
            Self::JaJp => PREF_JA_JP,
            Self::KoKr => PREF_KO_KR,
            Self::DeDe => PREF_DE_DE,
            Self::FrFr => PREF_FR_FR,
            Self::EsEs => PREF_ES_ES,
            Self::RuRu => PREF_RU_RU,
            Self::PtBr => PREF_PT_BR,
            Self::ItIt => PREF_IT_IT,
        }
    }

    /// Native name shown in the Windows language list and in WinShell settings.
    pub fn autonym(self) -> &'static str {
        match self {
            Self::ZhCn => "简体中文",
            Self::EnUs => "English",
            Self::JaJp => "日本語",
            Self::KoKr => "한국어",
            Self::DeDe => "Deutsch",
            Self::FrFr => "Français",
            Self::EsEs => "Español",
            Self::RuRu => "Русский",
            Self::PtBr => "Português (Brasil)",
            Self::ItIt => "Italiano",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::ZhCn => "简体中文（中国大陆）",
            Self::EnUs => "English (United States)",
            Self::JaJp => "日本語 (日本)",
            Self::KoKr => "한국어 (대한민국)",
            Self::DeDe => "Deutsch (Deutschland)",
            Self::FrFr => "Français (France)",
            Self::EsEs => "Español (España)",
            Self::RuRu => "Русский (Россия)",
            Self::PtBr => "Português (Brasil)",
            Self::ItIt => "Italiano (Italia)",
        }
    }

    /// Index into the translated columns (only valid for non-source variants).
    pub fn catalog_index(self) -> usize {
        match self {
            Self::ZhCn => 0,
            Self::EnUs => 0,
            Self::JaJp => 1,
            Self::KoKr => 2,
            Self::DeDe => 3,
            Self::FrFr => 4,
            Self::EsEs => 5,
            Self::RuRu => 6,
            Self::PtBr => 7,
            Self::ItIt => 8,
        }
    }
}

/// Parses the double-NUL terminated list returned by `GetUserPreferredUILanguages`.
pub fn parse_preferred_languages(buf: &[u16]) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (i, &ch) in buf.iter().enumerate() {
        if ch == 0 {
            if i > start {
                out.push(String::from_utf16_lossy(&buf[start..i]));
            }
            start = i + 1;
            if start >= buf.len() || buf[start] == 0 {
                break;
            }
        }
    }
    out
}

pub fn windows_preferred_languages() -> Vec<String> {
    unsafe {
        let mut count = 0u32;
        let mut len = 0u32;
        if GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, None, &mut len).is_err()
            || len == 0
        {
            return Vec::new();
        }
        let mut buf = vec![0u16; len as usize];
        if GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            Some(PWSTR(buf.as_mut_ptr())),
            &mut len,
        )
        .is_err()
        {
            return Vec::new();
        }
        parse_preferred_languages(&buf)
    }
}

fn windows_default_locale() -> String {
    let mut buf = [0u16; 85];
    let n = unsafe { GetUserDefaultLocaleName(&mut buf) };
    if n > 0 {
        String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1)])
    } else {
        String::new()
    }
}

fn windows_default_ui_langid() -> u16 {
    unsafe { GetUserDefaultUILanguage() }
}

fn language_from_tag(tag: &str) -> Option<Language> {
    let lower = tag.trim().replace('_', "-").to_ascii_lowercase();
    let primary = lower.split('-').next().unwrap_or("");
    match primary {
        "zh" => Some(Language::ZhCn),
        "en" => Some(Language::EnUs),
        "ja" => Some(Language::JaJp),
        "ko" => Some(Language::KoKr),
        "de" => Some(Language::DeDe),
        "fr" => Some(Language::FrFr),
        "es" => Some(Language::EsEs),
        "ru" => Some(Language::RuRu),
        "pt" => Some(Language::PtBr),
        "it" => Some(Language::ItIt),
        _ => None,
    }
}

fn language_from_langid(langid: u16) -> Option<Language> {
    match langid & 0x03FF {
        0x04 => Some(Language::ZhCn),
        0x09 => Some(Language::EnUs),
        0x11 => Some(Language::JaJp),
        0x12 => Some(Language::KoKr),
        0x07 => Some(Language::DeDe),
        0x0c => Some(Language::FrFr),
        0x0a => Some(Language::EsEs),
        0x19 => Some(Language::RuRu),
        0x16 => Some(Language::PtBr),
        0x10 => Some(Language::ItIt),
        _ => None,
    }
}

/// Pure resolution used by `current` and unit tests.
///
/// * `override_pref`: `auto` (or empty) follows Windows; otherwise explicit app language.
/// * Preferred Windows UI languages are checked in order, skipping unsupported ones.
/// * When none of the preferred languages is supported, the Windows default UI
///   language, then locale name decide; unsupported systems fall back to English.
pub fn resolve_language(
    preferred: &[String],
    override_pref: Option<&str>,
    default_ui_langid: u16,
    default_locale: &str,
) -> Language {
    if let Some(pref) = override_pref {
        let pref = pref.trim();
        if !pref.is_empty()
            && !pref.eq_ignore_ascii_case(PREF_AUTO)
            && let Some(lang) = language_from_tag(pref)
        {
            return lang;
        }
    }
    if let Some(lang) = preferred.iter().find_map(|tag| language_from_tag(tag)) {
        return lang;
    }
    if let Some(lang) = language_from_langid(default_ui_langid) {
        return lang;
    }
    language_from_tag(default_locale).unwrap_or(Language::EnUs)
}

pub fn preference() -> String {
    let subkey: Vec<u16> = PREF_KEY.encode_utf16().chain(Some(0)).collect();
    let value: Vec<u16> = PREF_VALUE.encode_utf16().chain(Some(0)).collect();
    let mut buf = [0u16; 64];
    let mut size = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    };
    if status == ERROR_SUCCESS {
        let chars = (size as usize / 2).min(buf.len());
        let text = String::from_utf16_lossy(&buf[..chars]);
        let trimmed = text.trim_matches(char::from(0)).trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    PREF_AUTO.to_string()
}

pub fn set_preference(pref: &str) -> Result<(), u32> {
    let normalized = if pref.trim().is_empty() || pref.trim().eq_ignore_ascii_case(PREF_AUTO) {
        PREF_AUTO
    } else if let Some(lang) = Language::ALL
        .iter()
        .copied()
        .find(|lang| lang.code().eq_ignore_ascii_case(pref.trim()))
    {
        lang.code()
    } else {
        return Err(87);
    };
    let subkey: Vec<u16> = PREF_KEY.encode_utf16().chain(Some(0)).collect();
    let value: Vec<u16> = PREF_VALUE.encode_utf16().chain(Some(0)).collect();
    let data: Vec<u16> = normalized.encode_utf16().chain(Some(0)).collect();
    let mut key = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(status.0);
    }
    let mut bytes = Vec::with_capacity(data.len() * 2);
    for unit in &data {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let status = unsafe {
        RegSetValueExW(
            key,
            PCWSTR(value.as_ptr()),
            Some(0),
            REG_SZ,
            Some(bytes.as_slice()),
        )
    };
    let _ = unsafe { RegCloseKey(key) };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(status.0)
    }
}

/// Active app language. `WIN_SHELL_LANG` overrides everything for testing.
pub fn current() -> Language {
    static CURRENT: OnceLock<Language> = OnceLock::new();
    *CURRENT.get_or_init(|| {
        if let Ok(env) = std::env::var("WIN_SHELL_LANG")
            && let Some(lang) = language_from_tag(&env)
        {
            return lang;
        }
        let pref = preference();
        resolve_language(
            &windows_preferred_languages(),
            Some(&pref),
            windows_default_ui_langid(),
            &windows_default_locale(),
        )
    })
}

fn catalog_lookup(zh: &'static str) -> Option<&'static [&'static str; 9]> {
    catalog::CATALOG
        .binary_search_by(|(key, _)| key.as_bytes().cmp(zh.as_bytes()))
        .ok()
        .map(|index| &catalog::CATALOG[index].1)
}

/// Localizes a source (Simplified Chinese) string using the generated catalog.
/// Falls back to the source string when no translation is available.
pub fn tr(zh: &'static str) -> &'static str {
    let lang = current();
    if lang == Language::ZhCn {
        return zh;
    }
    tr_for(zh, lang)
}

pub fn tr_for(zh: &'static str, lang: Language) -> &'static str {
    if lang == Language::ZhCn {
        return zh;
    }
    let Some(columns) = catalog_lookup(zh) else {
        return zh;
    };
    let value = columns[lang.catalog_index()];
    if value.is_empty() { zh } else { value }
}

/// Picks the string for the active language. Existing call sites pass a manual
/// English fallback; the other eight languages come from the generated catalog,
/// falling back to English if a translation is unavailable.
pub fn t(zh: &'static str, en: &'static str) -> &'static str {
    let lang = current();
    match lang {
        Language::ZhCn => zh,
        Language::EnUs => en,
        _ => {
            let value = tr_for(zh, lang);
            if value == zh { en } else { value }
        }
    }
}

/// Sequential `{}` substitution for localized format strings.
pub fn fill_placeholders(template: &str, args: &[&str]) -> String {
    let mut out = String::with_capacity(template.len() + args.len() * 8);
    let mut rest = template;
    let mut index = 0usize;
    while let Some(pos) = rest.find("{}") {
        out.push_str(&rest[..pos]);
        if let Some(arg) = args.get(index) {
            out.push_str(arg);
            index += 1;
        } else {
            out.push_str("{}");
        }
        rest = &rest[pos + 2..];
    }
    out.push_str(rest);
    out
}

/// Formats one of a zh/en pair with sequential `{}` placeholders.
pub fn tf(zh: &'static str, en: &'static str, args: &[&str]) -> String {
    fill_placeholders(t(zh, en), args)
}

/// Returns installed font family names (deduplicated) using GDI family enumeration.
pub fn installed_font_families() -> Vec<String> {
    static FONTS: OnceLock<Vec<String>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            unsafe extern "system" fn callback(
                logfont: *const LOGFONTW,
                _metric: *const TEXTMETRICW,
                _font_type: u32,
                lparam: LPARAM,
            ) -> i32 {
                if logfont.is_null() || lparam.0 == 0 {
                    return 1;
                }
                unsafe {
                    let out = &mut *(lparam.0 as *mut Vec<String>);
                    let lf = &*logfont;
                    let len = lf
                        .lfFaceName
                        .iter()
                        .position(|&ch| ch == 0)
                        .unwrap_or(lf.lfFaceName.len());
                    if len > 0 {
                        let name = String::from_utf16_lossy(&lf.lfFaceName[..len]);
                        if !out.iter().any(|existing| existing == &name) {
                            out.push(name);
                        }
                    }
                }
                1
            }
            let mut fonts = Vec::new();
            unsafe {
                let hdc = GetDC(None);
                if !hdc.0.is_null() {
                    let mut lf: LOGFONTW = std::mem::zeroed();
                    lf.lfCharSet = DEFAULT_CHARSET;
                    let _ = EnumFontFamiliesExW(
                        hdc,
                        &lf,
                        Some(callback),
                        LPARAM((&mut fonts as *mut Vec<String>) as isize),
                        0,
                    );
                    let _ = ReleaseDC(None, hdc);
                }
            }
            fonts
        })
        .clone()
}

fn font_installed(fonts: &[String], family: &str) -> bool {
    fonts.iter().any(|name| name.eq_ignore_ascii_case(family))
}

fn language_font_candidates(lang: Language) -> &'static [&'static str] {
    match lang {
        Language::ZhCn => &[
            "Microsoft YaHei UI",
            "Microsoft YaHei",
            "DengXian",
            "SimSun",
        ],
        Language::EnUs
        | Language::DeDe
        | Language::FrFr
        | Language::EsEs
        | Language::PtBr
        | Language::ItIt => &["Segoe UI Variable Text", "Segoe UI", "Arial", "Tahoma"],
        Language::JaJp => &[
            "Yu Gothic UI",
            "Meiryo UI",
            "Yu Gothic",
            "MS UI Gothic",
            "Meiryo",
            "BIZ UDGothic",
        ],
        Language::KoKr => &["Malgun Gothic", "Gulim", "Batang", "Dotum"],
        Language::RuRu => &[
            "Segoe UI Variable Text",
            "Segoe UI",
            "Tahoma",
            "Arial",
            "Microsoft Sans Serif",
        ],
    }
}

/// Windows' active UI font from "Icon / window title" font settings
/// (`SPI_GETICONTITLELOGFONT`), preferring an installed font for the active
/// WinShell language so installed language packs render natively.
pub fn ui_font_family() -> String {
    static FAMILY: OnceLock<String> = OnceLock::new();
    FAMILY
        .get_or_init(|| {
            let fonts = installed_font_families();
            for candidate in language_font_candidates(current()) {
                if font_installed(&fonts, candidate) {
                    return (*candidate).to_string();
                }
            }
            let mut lf: LOGFONTW = unsafe { std::mem::zeroed() };
            let ok = unsafe {
                SystemParametersInfoW(
                    SPI_GETICONTITLELOGFONT,
                    std::mem::size_of::<LOGFONTW>() as u32,
                    Some(&mut lf as *mut _ as *mut c_void),
                    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
                )
            }
            .is_ok();
            if ok {
                let len = lf
                    .lfFaceName
                    .iter()
                    .position(|&ch| ch == 0)
                    .unwrap_or(lf.lfFaceName.len());
                if len > 0 {
                    let name = String::from_utf16_lossy(&lf.lfFaceName[..len]);
                    let trimmed = name.trim();
                    if !trimmed.is_empty() {
                        return trimmed.to_string();
                    }
                }
            }
            "Segoe UI".to_string()
        })
        .clone()
}

/// Installed UI fonts for the current app language plus common Windows language
/// fonts, so installed language packs render without bundling any font files.
pub fn ui_font_fallbacks() -> Vec<String> {
    let fonts = installed_font_families();
    let mut preferred: Vec<&str> = Vec::new();
    preferred.extend(language_font_candidates(current()));
    preferred.extend([
        "Segoe UI Variable Text",
        "Segoe UI",
        "Microsoft YaHei UI",
        "Microsoft YaHei",
        "Yu Gothic UI",
        "Meiryo UI",
        "MS UI Gothic",
        "Malgun Gothic",
        "Gulim",
        "Microsoft JhengHei UI",
        "DengXian",
        "SimSun",
        "Arial",
        "Tahoma",
        "Nirmala UI",
        "Segoe UI Symbol",
        "Segoe UI Emoji",
        "Segoe MDL2 Assets",
        "Segoe Fluent Icons",
    ]);
    let mut out = Vec::new();
    for family in preferred {
        if font_installed(&fonts, family) && !out.iter().any(|existing| existing == family) {
            out.push(family.to_string());
        }
    }
    out
}

/// Reads a Windows locale value from the registry; used only by tests/diagnostics.
pub fn system_ui_locale() -> String {
    windows_default_locale()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_double_nul_terminated_language_list() {
        let mut buf: Vec<u16> = "zh-Hans-CN\0en-US\0\0".encode_utf16().collect();
        buf.push(0);
        assert_eq!(
            parse_preferred_languages(&buf),
            vec!["zh-Hans-CN".to_string(), "en-US".to_string()]
        );
    }

    #[test]
    fn follows_windows_preferred_order_and_skips_unsupported() {
        let preferred = vec!["xx-YY".to_string(), "en-GB".to_string()];
        assert_eq!(
            resolve_language(&preferred, Some("auto"), 0x0804, "zh-CN"),
            Language::EnUs
        );
        assert_eq!(
            resolve_language(&preferred, None, 0x0804, "zh-CN"),
            Language::EnUs
        );
        assert_eq!(
            resolve_language(&["ja-JP".to_string()], Some("auto"), 0x0804, "zh-CN"),
            Language::JaJp
        );
        assert_eq!(
            resolve_language(&["ko-KR".to_string()], Some("auto"), 0x0804, "zh-CN"),
            Language::KoKr
        );
    }

    #[test]
    fn explicit_override_wins_over_windows_language() {
        let preferred = vec!["zh-Hans-CN".to_string()];
        assert_eq!(
            resolve_language(&preferred, Some("en-US"), 0x0804, "zh-CN"),
            Language::EnUs
        );
        assert_eq!(
            resolve_language(&["en-US".to_string()], Some("zh-CN"), 0x0409, "en-US"),
            Language::ZhCn
        );
        assert_eq!(
            resolve_language(&preferred, Some("fr-FR"), 0x0804, "zh-CN"),
            Language::FrFr
        );
        assert_eq!(
            resolve_language(&preferred, Some("pt-BR"), 0x0804, "zh-CN"),
            Language::PtBr
        );
    }

    #[test]
    fn falls_back_to_windows_default_ui_language_then_english() {
        assert_eq!(
            resolve_language(&[], Some("auto"), 0x0804, "zh-CN"),
            Language::ZhCn
        );
        assert_eq!(resolve_language(&[], None, 0x0409, "en-US"), Language::EnUs);
        assert_eq!(resolve_language(&[], None, 0x0411, "ja-JP"), Language::JaJp);
        assert_eq!(resolve_language(&[], None, 0x0412, "ko-KR"), Language::KoKr);
        assert_eq!(resolve_language(&[], None, 0x0407, "de-DE"), Language::DeDe);
        assert_eq!(resolve_language(&[], None, 0x040C, "fr-FR"), Language::FrFr);
        assert_eq!(resolve_language(&[], None, 0x040A, "es-ES"), Language::EsEs);
        assert_eq!(resolve_language(&[], None, 0x0419, "ru-RU"), Language::RuRu);
        assert_eq!(resolve_language(&[], None, 0x0416, "pt-BR"), Language::PtBr);
        assert_eq!(resolve_language(&[], None, 0x0410, "it-IT"), Language::ItIt);
        assert_eq!(resolve_language(&[], None, 0x9999, "xx-YY"), Language::EnUs);
    }

    #[test]
    fn fills_sequential_placeholders_safely() {
        assert_eq!(
            fill_placeholders("已移动 {} 个项目到 {}", &["3", "D:\\"]),
            "已移动 3 个项目到 D:\\"
        );
        assert_eq!(fill_placeholders("缺少 {} 参数", &[]), "缺少 {} 参数");
        assert_eq!(fill_placeholders("没有参数", &["x"]), "没有参数");
    }

    #[test]
    fn preference_round_trips_and_rejects_unknown() {
        let previous = preference();
        assert!(set_preference("en-US").is_ok());
        assert_eq!(preference(), "en-US");
        assert!(set_preference("zh-CN").is_ok());
        assert_eq!(preference(), "zh-CN");
        assert!(set_preference("ja-JP").is_ok());
        assert_eq!(preference(), "ja-JP");
        assert!(set_preference("pt-BR").is_ok());
        assert_eq!(preference(), "pt-BR");
        assert!(set_preference("auto").is_ok());
        assert_eq!(preference(), "auto");
        assert_eq!(set_preference("xx-YY"), Err(87));
        let _ = set_preference(&previous);
    }

    #[test]
    fn current_language_matches_windows_or_env_override() {
        let lang = current();
        if let Ok(env) = std::env::var("WIN_SHELL_LANG") {
            let lower = env.to_ascii_lowercase();
            let expected = Language::ALL
                .iter()
                .copied()
                .find(|candidate| candidate.code().eq_ignore_ascii_case(&lower));
            if let Some(expected) = expected {
                assert_eq!(lang, expected);
            }
        }
        assert!(Language::ALL.contains(&lang));
    }

    #[test]
    fn catalog_has_sorted_entries_with_all_columns() {
        assert!(!catalog::CATALOG.is_empty());
        assert!(
            catalog::CATALOG
                .windows(2)
                .all(|pair| pair[0].0 < pair[1].0)
        );
        assert!(
            catalog::CATALOG
                .iter()
                .all(|(_, columns)| { columns.iter().all(|value| !value.is_empty()) })
        );
    }

    #[test]
    fn generated_catalog_matches_the_macro_data_source() {
        fn unescape_json(text: &str) -> String {
            let mut out = String::with_capacity(text.len());
            let mut chars = text.chars();
            while let Some(ch) = chars.next() {
                if ch != '\\' {
                    out.push(ch);
                    continue;
                }
                match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('/') => out.push('/'),
                    Some('b') => out.push('\u{0008}'),
                    Some('f') => out.push('\u{000C}'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('u') => {
                        let hex: String = chars.by_ref().take(4).collect();
                        if let Ok(code) = u32::from_str_radix(&hex, 16)
                            && let Some(c) = char::from_u32(code)
                        {
                            out.push(c);
                        }
                    }
                    Some(other) => out.push(other),
                    None => break,
                }
            }
            out
        }

        let data = include_str!("catalog_data.txt");
        let mut rows: Vec<(String, [String; 9])> = Vec::new();
        for line in data.lines() {
            if line.is_empty() {
                continue;
            }
            let fields: Vec<String> = line.split('\t').map(unescape_json).collect();
            assert_eq!(fields.len(), 10, "row must have 10 columns: {:.40}", line);
            let mut columns: [String; 9] = Default::default();
            for (slot, value) in columns.iter_mut().zip(fields.iter().skip(1)) {
                *slot = value.clone();
            }
            rows.push((fields[0].clone(), columns));
        }
        rows.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        rows.dedup_by(|a, b| a.0 == b.0);
        assert_eq!(
            rows.len(),
            catalog::CATALOG.len(),
            "catalog_data.txt and catalog.rs have different entry counts"
        );
        for (index, ((data_key, data_columns), (catalog_key, catalog_columns))) in
            rows.iter().zip(catalog::CATALOG.iter()).enumerate()
        {
            assert_eq!(
                data_key, catalog_key,
                "entry {index}: source string differs between catalog_data.txt and catalog.rs"
            );
            for column in 0..9 {
                assert_eq!(
                    data_columns[column], catalog_columns[column],
                    "entry {index} ({data_key:.30}): column {column} differs"
                );
            }
        }
    }
}

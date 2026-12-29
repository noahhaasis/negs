//! Interface localization for the shared desktop application core (`negs-app`)
//! and the GPUI desktop app (`app/`), covering Windows, Linux, and macOS.
//!
//! Dictionaries are self-contained inside `crates/negs-app/locales/` so that
//! Linux and macOS source release archives (which exclude `web/`) always build
//! cleanly. The dictionary format mirrors `android/app/src/main/assets/locales/*.jsonc`:
//! pairs of JSON string literals outside `//` line comments.
//!
//! IMPORTANT: [`ACTIVE_LANG`] defaults to [`Lang::En`] so existing unit tests
//! remain deterministic. Unit tests for Czech behavior must call the pure
//! `*_for` functions instead of mutating global state.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

/// Supported desktop interface languages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Lang {
    En = 0,
    Cs = 1,
}

/// Language choices shown in Settings (in each language's own name).
pub const LANGUAGES: &[(&str, &str)] = &[("en", "English"), ("cs", "Čeština")];

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Cs => "cs",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        let lower = code.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return None;
        }
        let primary = lower.split(['-', '_', '.']).next().unwrap_or("");
        match primary {
            "cs" | "cz" => Some(Lang::Cs),
            "en" => Some(Lang::En),
            _ => None,
        }
    }

    fn from_u8(v: u8) -> Self {
        match v {
            1 => Lang::Cs,
            _ => Lang::En,
        }
    }
}

static ACTIVE_LANG: AtomicU8 = AtomicU8::new(Lang::En as u8);

const CS_JSONC: &str = include_str!("../locales/cs.jsonc");

/// Returns the active desktop interface language.
pub fn current() -> Lang {
    Lang::from_u8(ACTIVE_LANG.load(Ordering::Relaxed))
}

/// Sets the active desktop interface language.
pub fn set(lang: Lang) {
    ACTIVE_LANG.store(lang as u8, Ordering::Relaxed);
}

/// Resolves the active language from `NEGS_LANG`, the saved preference, the OS
/// locale, and finally English.
pub fn resolve(pref: &str, system_locale: Option<&str>) -> Lang {
    if let Ok(env_lang) = std::env::var("NEGS_LANG")
        && let Some(lang) = Lang::from_code(&env_lang)
    {
        return lang;
    }
    if let Some(lang) = Lang::from_code(pref) {
        return lang;
    }
    if let Some(sys) = system_locale
        && let Some(lang) = Lang::from_code(sys)
    {
        return lang;
    }
    Lang::En
}

/// Resolves and activates the interface language.
pub fn init(pref: &str, system_locale: Option<&str>) -> Lang {
    let lang = resolve(pref, system_locale);
    set(lang);
    lang
}

fn cs_dict() -> &'static HashMap<String, String> {
    static DICT: OnceLock<HashMap<String, String>> = OnceLock::new();
    DICT.get_or_init(|| parse_jsonc_pairs(CS_JSONC).expect("valid embedded cs.jsonc"))
}

/// Parses pairs of JSON string literals outside `//` line comments.
pub fn parse_jsonc_pairs(text: &str) -> Result<HashMap<String, String>, String> {
    let bytes = text.as_bytes();
    let mut strings: Vec<String> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                match bytes[i] {
                    b'\\' => i += 2,
                    b'"' => {
                        i += 1;
                        break;
                    }
                    _ => i += 1,
                }
            }
            if i > bytes.len() {
                return Err(format!("unterminated string escape at byte {start}"));
            }
            let slice = &text[start..i];
            let parsed: String = serde_json::from_str(slice)
                .map_err(|e| format!("invalid JSON string at byte {start}: {e}"))?;
            strings.push(parsed);
            continue;
        }
        i += 1;
    }
    if strings.len() % 2 != 0 {
        return Err(format!("expected an even number of strings, got {}", strings.len()));
    }
    let mut map = HashMap::with_capacity(strings.len() / 2);
    let mut iter = strings.into_iter();
    while let (Some(k), Some(v)) = (iter.next(), iter.next()) {
        map.insert(k, v);
    }
    Ok(map)
}

/// Translates a static English string for `lang`, returning a `&'static str`.
/// Safe because the embedded dictionary lives inside a `OnceLock` for the
/// lifetime of the process.
pub fn tr_static_for(lang: Lang, en: &'static str) -> &'static str {
    match lang {
        Lang::En => en,
        Lang::Cs => cs_dict().get(en).map(String::as_str).unwrap_or(en),
    }
}

/// Translates a static English string for the active language as `&'static str`.
pub fn tr_static(en: &'static str) -> &'static str {
    tr_static_for(current(), en)
}

/// Translates a static English string for `lang`.
pub fn tr_for(lang: Lang, en: &'static str) -> Cow<'static, str> {
    Cow::Borrowed(tr_static_for(lang, en))
}

/// Translates a static English string for the active language.
pub fn tr(en: &'static str) -> Cow<'static, str> {
    tr_for(current(), en)
}

/// Translates a borrowed English string for the active language, returning a
/// borrowed `&str` (either the input or the `'static` entry in the dictionary).
pub fn tr_ref<'a>(en: &'a str) -> &'a str {
    match current() {
        Lang::En => en,
        Lang::Cs => cs_dict().get(en).map(String::as_str).unwrap_or(en),
    }
}

/// Translates a borrowed English string for `lang`.
pub fn tr_str_for<'a>(lang: Lang, en: &'a str) -> Cow<'a, str> {
    match lang {
        Lang::En => Cow::Borrowed(en),
        Lang::Cs => match cs_dict().get(en) {
            Some(val) => Cow::Borrowed(val.as_str()),
            None => Cow::Borrowed(en),
        },
    }
}

/// Translates a borrowed English string for the active language.
pub fn tr_str<'a>(en: &'a str) -> Cow<'a, str> {
    tr_str_for(current(), en)
}

fn apply_args(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (key, val) in args {
        let needle = format!("{{{key}}}");
        if out.contains(&needle) {
            out = out.replace(&needle, val);
        }
    }
    out
}

/// Translates a format string and substitutes `{key}` placeholders.
pub fn trf_for(lang: Lang, en: &'static str, args: &[(&str, &str)]) -> String {
    let template = tr_for(lang, en);
    apply_args(template.as_ref(), args)
}

/// Translates a format string for the active language and substitutes `{key}` placeholders.
pub fn trf(en: &'static str, args: &[(&str, &str)]) -> String {
    trf_for(current(), en, args)
}

/// Translates a count-bearing string with Czech 3-form plurals (`1`, `2–4`, `0/5+`).
///
/// For `Lang::En`, uses `en_one` when `n == 1` and `en_many` otherwise.
/// For `Lang::Cs`, uses `en_one` when `n == 1`, `cs_few_key` when `2..=4`
/// (falling back to `en_many` if absent), and `en_many` otherwise.
/// In all cases, `{n}` is replaced with `n`.
pub fn tr_plural_for(
    lang: Lang,
    n: usize,
    en_one: &'static str,
    en_many: &'static str,
    cs_few_key: &'static str,
) -> String {
    let n_str = n.to_string();
    let key = match lang {
        Lang::En => {
            if n == 1 {
                en_one
            } else {
                en_many
            }
        }
        Lang::Cs => match n {
            1 => en_one,
            2..=4 if cs_dict().contains_key(cs_few_key) => cs_few_key,
            _ => en_many,
        },
    };
    trf_for(lang, key, &[("n", &n_str)])
}

/// Translates a count-bearing string for the active language with Czech 3-form plurals.
pub fn tr_plural(n: usize, en_one: &'static str, en_many: &'static str, cs_few_key: &'static str) -> String {
    tr_plural_for(current(), n, en_one, en_many, cs_few_key)
}

/// Formats a count with extra `{key}` placeholders and Czech 3-form plurals.
pub fn tr_plural_args_for(
    lang: Lang,
    n: usize,
    en_one: &'static str,
    en_many: &'static str,
    cs_few_key: &'static str,
    extra: &[(&str, &str)],
) -> String {
    let base = tr_plural_for(lang, n, en_one, en_many, cs_few_key);
    apply_args(&base, extra)
}

/// Formats a count for the active language with extra `{key}` placeholders.
pub fn tr_plural_args(
    n: usize,
    en_one: &'static str,
    en_many: &'static str,
    cs_few_key: &'static str,
    extra: &[(&str, &str)],
) -> String {
    tr_plural_args_for(current(), n, en_one, en_many, cs_few_key, extra)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(s: &str) -> Vec<String> {
        let mut out = Vec::new();
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'{' {
                if let Some(rel) = s[i + 1..].find('}') {
                    let name = &s[i + 1..i + 1 + rel];
                    if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                        out.push(name.to_string());
                        i = i + 2 + rel;
                        continue;
                    }
                }
            }
            i += 1;
        }
        out.sort();
        out
    }

    #[test]
    fn parse_handles_comments_escapes_and_czech_quotes() {
        let src = r#"
        // Header comment with "ignored" quotes
        {
          "Open \"photo\"": "Otevřít „fotografii“", // inline comment
          "Line\nbreak": "Řádek\nzalom",
          "Diacritics": "Příliš žluťoučký kůň úpěl ďábelské ódy"
        }
        "#;
        let map = parse_jsonc_pairs(src).unwrap();
        assert_eq!(map.len(), 3);
        assert_eq!(map.get("Open \"photo\"").map(String::as_str), Some("Otevřít „fotografii“"));
        assert_eq!(map.get("Line\nbreak").map(String::as_str), Some("Řádek\nzalom"));
        assert_eq!(
            map.get("Diacritics").map(String::as_str),
            Some("Příliš žluťoučký kůň úpěl ďábelské ódy")
        );
    }

    #[test]
    fn parse_rejects_odd_string_count() {
        assert!(parse_jsonc_pairs(r#"{ "only one" }"#).is_err());
    }

    #[test]
    fn lang_codes_and_resolve() {
        assert_eq!(Lang::from_code("cs"), Some(Lang::Cs));
        assert_eq!(Lang::from_code("cs-CZ"), Some(Lang::Cs));
        assert_eq!(Lang::from_code("cs_CZ.UTF-8"), Some(Lang::Cs));
        assert_eq!(Lang::from_code("en-US"), Some(Lang::En));
        assert_eq!(Lang::from_code("de-DE"), None);
        assert_eq!(Lang::from_code(""), None);

        // When NEGS_LANG isn't set in the test process, verify preference > system > en.
        if std::env::var_os("NEGS_LANG").is_none() {
            assert_eq!(resolve("cs", Some("en-US")), Lang::Cs);
            assert_eq!(resolve("en", Some("cs-CZ")), Lang::En);
            assert_eq!(resolve("", Some("cs-CZ")), Lang::Cs);
            assert_eq!(resolve("", Some("de-DE")), Lang::En);
            assert_eq!(resolve("", None), Lang::En);
        }
    }

    #[test]
    fn default_language_is_english() {
        assert_eq!(tr_for(Lang::En, "Settings"), "Settings");
        assert_eq!(trf_for(Lang::En, "Export {n} photos", &[("n", "5")]), "Export 5 photos");
    }

    #[test]
    fn czech_plural_forms_for_0_through_12() {
        let one = "{n} edit";
        let many = "{n} edits";
        let few = "{n} edits[few]";
        assert_eq!(tr_plural_for(Lang::En, 0, one, many, few), "0 edits");
        assert_eq!(tr_plural_for(Lang::En, 1, one, many, few), "1 edit");
        assert_eq!(tr_plural_for(Lang::En, 2, one, many, few), "2 edits");
        assert_eq!(tr_plural_for(Lang::En, 5, one, many, few), "5 edits");

        if let Some(cs_one) = cs_dict().get(one)
            && let Some(cs_few) = cs_dict().get(few)
            && let Some(cs_many) = cs_dict().get(many)
        {
            assert_eq!(tr_plural_for(Lang::Cs, 0, one, many, few), cs_many.replace("{n}", "0"));
            assert_eq!(tr_plural_for(Lang::Cs, 1, one, many, few), cs_one.replace("{n}", "1"));
            for n in [2, 3, 4] {
                assert_eq!(tr_plural_for(Lang::Cs, n, one, many, few), cs_few.replace("{n}", &n.to_string()));
            }
            for n in [5, 12] {
                assert_eq!(tr_plural_for(Lang::Cs, n, one, many, few), cs_many.replace("{n}", &n.to_string()));
            }
        }
    }

    #[test]
    fn embedded_cs_dict_is_valid_with_matching_placeholders() {
        let dict = cs_dict();
        for (en, cs) in dict {
            assert!(!en.is_empty(), "empty English key in cs.jsonc");
            assert!(!cs.is_empty(), "empty Czech translation for {en:?}");
            let base_en = en.split('[').next().unwrap_or(en);
            assert_eq!(
                placeholders(base_en),
                placeholders(cs),
                "placeholder mismatch for {en:?} -> {cs:?}"
            );
        }
    }
}

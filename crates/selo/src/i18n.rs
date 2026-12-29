// The desktop daemon also runs without the Flatpak installed.
use std::{collections::HashMap, env, sync::LazyLock};

fn catalog(locale: &str) -> Option<&'static str> {
    let tag = locale.split(['.', '@']).next()?.replace('-', "_");
    Some(match tag.split('_').next()? {
        "ar" => include_str!("../../../locales/ar.json"),
        "de" => include_str!("../../../locales/de.json"),
        "es" => include_str!("../../../locales/es.json"),
        "fr" => include_str!("../../../locales/fr.json"),
        "hi" => include_str!("../../../locales/hi.json"),
        "it" => include_str!("../../../locales/it.json"),
        "ja" => include_str!("../../../locales/ja.json"),
        "ko" => include_str!("../../../locales/ko.json"),
        "nl" => include_str!("../../../locales/nl.json"),
        "pt" => include_str!("../../../locales/pt-BR.json"),
        "ru" => include_str!("../../../locales/ru.json"),
        "zh" if matches!(
            tag.as_str(),
            "zh" | "zh_CN" | "zh_SG" | "zh_Hans" | "zh_Hans_CN"
        ) =>
        {
            include_str!("../../../locales/zh-Hans.json")
        }
        "en" | "C" | "POSIX" => "{}",
        _ => return None,
    })
}

static MESSAGES: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|key| env::var(key).ok())
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    select(&locale, &env::var("LANGUAGE").unwrap_or_default())
});

fn select(locale: &str, languages: &str) -> HashMap<String, String> {
    // GNU gettext ignores LANGUAGE in the C and POSIX message locales.
    if matches!(locale.split('.').next(), Some("C" | "POSIX")) {
        return HashMap::new();
    }
    languages
        .split(':')
        .chain([locale])
        .find_map(catalog)
        .and_then(|json| serde_json::from_str(json).ok())
        .unwrap_or_default()
}

pub fn tr(key: &'static str) -> &'static str {
    MESSAGES.get(key).map_or(key, String::as_str)
}

pub fn message(key: &'static str, value: &str) -> String {
    tr(key).replace("{0}", value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_locale() {
        assert!(select("C", "de").is_empty());
        assert!(select("POSIX", "de").is_empty());
        assert_eq!(select("fr_FR.UTF-8", "xx:de")["Send"], "Senden");
        assert_eq!(select("de_DE.UTF-8", "")["Send"], "Senden");
        assert_eq!(catalog("de_DE.UTF-8"), catalog("de"));
        assert!(catalog("zh-TW").is_none());
        assert!(catalog("xx").is_none());
        assert_eq!(catalog("zh_CN"), catalog("zh-Hans"));
    }
}

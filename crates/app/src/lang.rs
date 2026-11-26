//! Choosing the language: an explicit choice, then the settings, then the system.

use aidns_core::settings::Language;
use aidns_core::text::Lang;

pub fn resolve(explicit: Option<Language>, configured: Language) -> Lang {
    match explicit
        .filter(|l| *l != Language::Auto)
        .unwrap_or(configured)
    {
        Language::En => Lang::En,
        Language::Ru => Lang::Ru,
        Language::Auto => Lang::from_locale(&sys_locale::get_locale().unwrap_or_default()),
    }
}

pub fn parse(text: &str) -> Option<Language> {
    match text.to_ascii_lowercase().as_str() {
        "auto" => Some(Language::Auto),
        "en" => Some(Language::En),
        "ru" => Some(Language::Ru),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_choice_wins() {
        assert_eq!(resolve(Some(Language::Ru), Language::En), Lang::Ru);
        assert_eq!(resolve(Some(Language::Auto), Language::En), Lang::En);
        assert_eq!(resolve(None, Language::Ru), Lang::Ru);
        let _ = resolve(None, Language::Auto);
        assert_eq!(parse("RU"), Some(Language::Ru));
        assert_eq!(parse("de"), None);
        assert_eq!(parse("auto"), Some(Language::Auto));
        assert_eq!(parse("en"), Some(Language::En));
    }
}

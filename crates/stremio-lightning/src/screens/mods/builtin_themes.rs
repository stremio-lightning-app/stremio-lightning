//! Compiled-in themes (Amoled) projected into `ModCard`s. Zero disk I/O.

use super::catalogue::ModCard;
use crate::plumbing::local_settings::LocalExtras;

pub struct BuiltinTheme {
    pub id: &'static str,
    pub name: &'static str,
    pub version: &'static str,
    pub description: &'static str,
}

pub const THEMES: &[BuiltinTheme] = &[BuiltinTheme {
    id: "builtin:amoled",
    name: "Amoled Theme",
    version: env!("CARGO_PKG_VERSION"),
    description: "A theme that uses amoled pitch black color.",
}];

#[must_use]
pub fn get_theme(id: &str) -> Option<&'static BuiltinTheme> {
    THEMES.iter().find(|t| t.id == id)
}

#[must_use]
pub fn theme_cards(extras: &LocalExtras) -> Vec<ModCard> {
    THEMES
        .iter()
        .map(|t| ModCard {
            id: t.id.to_owned(),
            filename: t.id.to_owned(),
            name: t.name.to_owned(),
            author: String::new(),
            version: t.version.to_owned(),
            description: t.description.to_owned(),
            enabled: extras.enabled_themes.iter().any(|name| name == t.id),
            has_settings: false,
            warnings: Vec::new(),
            removable: false,
            builtin: true,
            needs_gpu: false,
        })
        .collect()
}

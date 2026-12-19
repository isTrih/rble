//! Pure data shared by the resolver and native readers. Config cannot contain
//! code, HTML, arbitrary URL destinations, credentials or audio controls.
use crate::media::FileMeta;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type Resources = BTreeMap<String, FileMeta>;
pub const ICON_PACK_VERSION: u32 = 2;
pub const PRESETS: &[&str] = &["default", "mint", "sunset"];
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Font {
    System,
    Rounded,
    Mono,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Shortcut {
    Files,
    Profile,
    Sound,
    Administration,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Colors {
    pub accent: Option<String>,
    pub tint: Option<String>,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Features {
    pub animations: Option<bool>,
    pub member_quality: Option<bool>,
    pub welcome: Option<bool>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Visual {
    pub static_key: String,
    pub animated_key: Option<String>,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Icon {
    pub preset_icon_id: Option<String>,
    pub min_icon_pack_version: Option<u32>,
    pub custom_icon_key: Option<String>,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub colors: Option<Colors>,
    pub font: Option<Font>,
    pub welcome: Option<String>,
    pub background: Option<Visual>,
    pub splash: Option<Visual>,
    pub features: Option<Features>,
    pub shortcuts: Option<Vec<Shortcut>>,
    pub icon: Option<Icon>,
}
fn key(s: &str) -> bool {
    s.starts_with("media/")
        && s.len() <= 512
        && s.split('/').all(|part| {
            !matches!(part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
}
impl Settings {
    pub fn valid(&self) -> bool {
        if let Some(colors) = &self.colors {
            for value in [&colors.accent, &colors.tint].into_iter().flatten() {
                if value.len() != 7
                    || !value.starts_with('#')
                    || !value[1..].bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return false;
                }
            }
        }
        if let Some(text) = &self.welcome
            && (text.chars().count() > 120
                || text.chars().any(|c| {
                    c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                }))
        {
            return false;
        }
        if let Some(items) = &self.shortcuts
            && (items.len() > 4
                || items
                    .iter()
                    .enumerate()
                    .any(|(i, item)| items[..i].contains(item)))
        {
            return false;
        }
        for visual in [&self.background, &self.splash].into_iter().flatten() {
            if !key(&visual.static_key)
                || visual
                    .animated_key
                    .as_deref()
                    .is_some_and(|v| !key(v) || v == visual.static_key)
            {
                return false;
            }
        }
        if let Some(icon) = &self.icon {
            if let Some(id) = &icon.preset_icon_id
                && (id.is_empty()
                    || id.len() > 48
                    || !id.bytes().all(|b| {
                        b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b)
                    }))
            {
                return false;
            }
            if icon.custom_icon_key.as_deref().is_some_and(|k| !key(k)) {
                return false;
            }
        }
        true
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub schema_version: u8,
    pub revision: i64,
    pub next_change: Option<i64>,
    pub settings: Settings,
    pub icon_update_required: bool,
    /// Only objects referenced by this resolved snapshot, with trusted lengths and digests.
    pub resources: Resources,
    pub checksum: String,
}
impl Snapshot {
    pub fn new(
        revision: i64,
        next_change: Option<i64>,
        settings: Settings,
        icon_update_required: bool,
    ) -> Self {
        Self::with_resources(
            revision,
            next_change,
            settings,
            icon_update_required,
            Resources::new(),
        )
    }
    pub fn with_resources(
        revision: i64,
        next_change: Option<i64>,
        settings: Settings,
        icon_update_required: bool,
        resources: Resources,
    ) -> Self {
        let mut s = Self {
            schema_version: 1,
            revision,
            next_change,
            settings,
            icon_update_required,
            resources,
            checksum: String::new(),
        };
        s.checksum = s.digest();
        s
    }
    fn digest(&self) -> String {
        // Sorted object keys, UTF-8, no spaces, integer numbers only.
        let mut data = serde_json::json!([
            self.schema_version,
            self.revision,
            self.next_change,
            self.settings,
            self.icon_update_required,
            self.resources
        ]);
        data.sort_all_objects();
        format!("{:x}", Sha256::digest(data.to_string()))
    }
    fn resources_valid(&self) -> bool {
        let mut names = std::collections::BTreeSet::new();
        for visual in [&self.settings.background, &self.settings.splash]
            .into_iter()
            .flatten()
        {
            names.insert(&visual.static_key);
            if let Some(key) = &visual.animated_key {
                names.insert(key);
            }
        }
        if let Some(key) = self
            .settings
            .icon
            .as_ref()
            .and_then(|i| i.custom_icon_key.as_ref())
        {
            names.insert(key);
        }
        names.len() == self.resources.len()
            && names.into_iter().all(|k| {
                self.resources.get(k).is_some_and(|file| {
                    (1..=32 * 1024 * 1024).contains(&file.bytes)
                        && (1..=4096).contains(&file.width)
                        && (1..=4096).contains(&file.height)
                        && file.duration_ms <= 120_000
                        && file.sha256.len() == 64
                        && file
                            .sha256
                            .bytes()
                            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
                        && (k.ends_with("/animated") && file.duration_ms > 0
                            || k.ends_with("/primary") && file.duration_ms == 0)
                })
            })
    }
    pub fn valid(&self) -> bool {
        self.schema_version == 1
            && self.revision >= 0
            && self.next_change.is_none_or(|at| at > 0)
            && self.settings.valid()
            && self.resources_valid()
            && self.checksum == self.digest()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unknown_or_corrupt_settings() {
        let mut item = Snapshot::new(4, Some(100), Settings::default(), false);
        assert!(item.valid());
        item.revision += 1;
        assert!(!item.valid());
        item.revision -= 1;
        item.settings.welcome = Some("x".into());
        assert!(!item.valid());
        for v in [r#"{"audio":true}"#, r##"{"colors":{"unknown":"#123456"}}"##] {
            assert!(serde_json::from_str::<Settings>(v).is_err());
        }
        for v in [
            r#"{"background":{"static_key":"https://example.org/a"}}"#,
            r#"{"icon":{"custom_icon_key":"media/a/../private"}}"#,
            r##"{"colors":{"accent":"#1234xx"}}"##,
            r#"{"shortcuts":["files","files"]}"#,
        ] {
            assert!(!serde_json::from_str::<Settings>(v).unwrap().valid());
        }
    }
}

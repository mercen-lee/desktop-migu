//! The few choices that outlive a launch. A missing or damaged file simply
//! starts the tutorial again, with the sound on.
use crate::{new_year::Calendar, rig::Outfit, strings::APP_ID};
use serde_json::{Value, json};
use std::{collections::VecDeque, fs, path::PathBuf};

const DEFAULT_SIZE: u16 = 100;
pub const SIZES: [u16; 4] = [50, DEFAULT_SIZE, 150, 200];

impl Outfit {
    fn parse(value: &Value) -> Option<Self> {
        match value.as_str()? {
            "default" => Some(Self::Default),
            "santa" => Some(Self::Santa),
            "sheep" => Some(Self::Sheep),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Santa => "santa",
            Self::Sheep => "sheep",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NewYearOutfit {
    Ordinary,
    Automatic(Outfit),
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Appearance {
    pub size_percent: u16,
    pub outfit: Outfit,
    // Preserve names saved by preview builds when updating other settings.
    saved_name: Option<String>,
    new_year: NewYearOutfit,
}

#[derive(PartialEq, Eq)]
pub enum Removal {
    Dismiss,
    SurfaceFailure,
}

impl Removal {
    pub fn apply(self, appearance: Appearance, waiting: &mut VecDeque<Appearance>) {
        // When just the window failed, the next launch should bring her back.
        if self == Self::SurfaceFailure {
            waiting.push_front(appearance);
        }
    }
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            size_percent: DEFAULT_SIZE,
            outfit: Outfit::Default,
            saved_name: None,
            new_year: NewYearOutfit::Ordinary,
        }
    }
}

impl Appearance {
    fn usual_outfit(&self) -> Outfit {
        match self.new_year {
            NewYearOutfit::Automatic(previous) => previous,
            _ => self.outfit,
        }
    }

    pub fn update_new_year(&mut self, calendar: Calendar) {
        if calendar.day && self.new_year == NewYearOutfit::Manual {
            return;
        }
        // A preview build may already have saved Sheep. Keep that preference
        // intact while showing the default outfit until the unlock.
        let usual = self.usual_outfit();
        self.outfit = if calendar.day {
            Outfit::Sheep
        } else if calendar.allows(usual) {
            usual
        } else {
            Outfit::Default
        };
        self.new_year = if self.outfit == usual {
            NewYearOutfit::Ordinary
        } else {
            NewYearOutfit::Automatic(usual)
        };
    }

    pub fn select_outfit(&mut self, outfit: Outfit, day: bool) {
        self.outfit = outfit;
        self.new_year = if day {
            NewYearOutfit::Manual
        } else {
            NewYearOutfit::Ordinary
        };
    }

    pub fn zoom(&self) -> f32 {
        f32::from(self.size_percent) / 100.
    }

    pub fn next_size(&self) -> u16 {
        SIZES
            .into_iter()
            .find(|&size| size > self.size_percent)
            .unwrap_or(SIZES[0])
    }

    fn parse(value: &Value) -> Self {
        let size_percent = value["size_percent"]
            .as_u64()
            .and_then(|size| u16::try_from(size).ok())
            .filter(|size| SIZES.contains(size))
            .unwrap_or(DEFAULT_SIZE);
        Self {
            size_percent,
            // Previous versions saved "auto" for a Christmas-day outfit.
            // Keep old files predictable by using the usual outfit instead.
            outfit: Outfit::parse(&value["outfit"]).unwrap_or(Outfit::Default),
            saved_name: value["name"].as_str().map(str::to_owned),
            new_year: if value["new_year_2027_off"] == true {
                NewYearOutfit::Manual
            } else {
                NewYearOutfit::Ordinary
            },
        }
    }

    fn value(&self) -> Value {
        let mut value = json!({
            "size_percent": self.size_percent,
            "outfit": self.usual_outfit().name(),
        });
        if let Some(name) = &self.saved_name {
            value["name"] = json!(name);
        }
        if self.new_year == NewYearOutfit::Manual {
            value["new_year_2027_off"] = true.into();
        }
        value
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub sound: bool,
    pub mouse_shake_calls: bool,
    pub tutorial_done: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            sound: true,
            mouse_shake_calls: true,
            tutorial_done: false,
        }
    }
}

pub(crate) fn directory() -> Option<PathBuf> {
    let var = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let folder = if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Application Support")
    } else if cfg!(windows) {
        var("APPDATA")?
    } else {
        var("XDG_CONFIG_HOME").or_else(|| Some(var("HOME")?.join(".config")))?
    };
    Some(folder.join(APP_ID))
}

fn path() -> Option<PathBuf> {
    Some(directory()?.join("settings.json"))
}

impl Settings {
    fn parse(text: &str) -> (Self, Option<String>, Vec<Appearance>) {
        let value: Value = match serde_json::from_str(text) {
            Ok(Value::Object(value)) => Value::Object(value),
            _ => return (Self::default(), None, vec![Appearance::default()]),
        };
        let default = Self::default();
        let get = |key: &str, or| value[key].as_bool().unwrap_or(or);
        let settings = Self {
            sound: get("sound", default.sound),
            mouse_shake_calls: get("mouse_shake_calls", default.mouse_shake_calls),
            tutorial_done: get("tutorial_done", default.tutorial_done),
        };
        // Preserve launch order even if one entry is damaged.
        let companions = if let Some(items) = value["companions"].as_array() {
            items.iter().map(Appearance::parse).collect()
        } else {
            vec![Appearance::parse(&value)]
        };
        (
            settings,
            value["display"].as_str().map(String::from),
            companions,
        )
    }

    fn text(&self, display: Option<&str>, companions: &[Appearance]) -> String {
        format!(
            "{:#}\n",
            json!({
                "sound": self.sound,
                "mouse_shake_calls": self.mouse_shake_calls,
                "tutorial_done": self.tutorial_done,
                "display": display,
                "companions": companions.iter().map(Appearance::value).collect::<Vec<_>>(),
            })
        )
    }

    pub fn load() -> (Self, Option<String>, Vec<Appearance>) {
        path().and_then(|p| fs::read_to_string(p).ok()).map_or_else(
            || (Self::default(), None, vec![Appearance::default()]),
            |text| Self::parse(&text),
        )
    }

    // Losing a preference must never interrupt play. Replace the file in one
    // step, so a crash cannot leave half of it behind.
    pub fn save(&self, display: Option<&str>, companions: &[Appearance]) {
        let Some(path) = path() else { return };
        let write = || {
            fs::create_dir_all(path.parent().unwrap())?;
            let draft = path.with_extension("json.tmp");
            fs::write(&draft, self.text(display, companions))?;
            fs::rename(draft, &path)
        };
        if let Err(e) = write() {
            eprintln!("Could not save {}: {e}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small_santa() -> Appearance {
        Appearance {
            size_percent: 50,
            outfit: Outfit::Santa,
            ..Appearance::default()
        }
    }

    fn large_default() -> Appearance {
        Appearance {
            size_percent: 150,
            outfit: Outfit::Default,
            ..Appearance::default()
        }
    }

    #[test]
    fn choices_survive_a_round_trip() {
        let settings = Settings {
            sound: false,
            mouse_shake_calls: false,
            tutorial_done: true,
        };
        let companions = [
            small_santa(),
            large_default(),
            Appearance {
                outfit: Outfit::Sheep,
                ..Appearance::default()
            },
        ];
        assert_eq!(
            Settings::parse(&settings.text(Some("DP-2"), &companions)),
            (settings, Some("DP-2".into()), companions.into())
        );
    }

    #[test]
    fn new_year_keeps_the_usual_outfit_and_respects_manual_changes_after_restart() {
        let jan_1 = Calendar::at(2027, 1, 1, 12, 0, 0, 0);
        let mut look = small_santa();
        look.update_new_year(jan_1);
        assert_eq!(look.outfit, Outfit::Sheep);
        assert_eq!(Appearance::parse(&look.value()), small_santa());
        look.select_outfit(Outfit::Default, true);
        let mut reopened = Appearance::parse(&look.value());
        reopened.update_new_year(jan_1);
        assert_eq!(reopened.outfit, Outfit::Default);
        reopened.update_new_year(Calendar::at(2027, 1, 2, 0, 0, 0, 0));
        assert_eq!(reopened.outfit, Outfit::Default);
        assert!(reopened.value().get("new_year_2027_off").is_none());
    }

    #[test]
    fn a_saved_sheep_cannot_skip_the_unlock_or_lose_its_preference() {
        let mut look = Appearance::parse(&json!({"outfit": "sheep"}));
        let before = Calendar::at(2026, 12, 31, 23, 59, 59, 999);
        look.update_new_year(before);
        assert_eq!(look.outfit, Outfit::Default);
        assert_eq!(before.prepare(&mut look, Outfit::Default), Outfit::Sheep);
        assert_eq!(look.outfit, Outfit::Default);
        assert_eq!(look.value()["outfit"], "sheep");
        look.update_new_year(Calendar::at(2027, 1, 1, 0, 0, 0, 0));
        assert_eq!(look.outfit, Outfit::Sheep);
        look.update_new_year(Calendar::at(2027, 1, 2, 0, 0, 0, 0));
        assert_eq!(look.outfit, Outfit::Sheep);
    }

    #[test]
    fn old_settings_migrate_to_one_default_companion() {
        let old = r#"{
            "sound":false,
            "mouse_shake_calls":false,
            "tutorial_done":true,
            "size_percent":150,
            "santa_off_year":2026,
            "display":"DP-2"
        }"#;
        let settings = Settings {
            sound: false,
            mouse_shake_calls: false,
            tutorial_done: true,
        };
        assert_eq!(
            Settings::parse(old),
            (
                settings,
                Some("DP-2".into()),
                vec![Appearance {
                    size_percent: 150,
                    outfit: Outfit::Default,
                    ..Appearance::default()
                }]
            )
        );
    }

    #[test]
    fn bad_entries_do_not_shift_another_companions_settings() {
        let text = r#"{
            "sound":false,
            "companions":[
                {"size_percent":50,"outfit":"santa"},
                {"size_percent":100,"outfit":"hat"},
                {"size_percent":135,"outfit":"default"},
                null,
                {"size_percent":200,"outfit":"auto"}
            ]
        }"#;
        assert_eq!(
            Settings::parse(text),
            (
                Settings {
                    sound: false,
                    ..Default::default()
                },
                None,
                vec![
                    small_santa(),
                    Appearance::default(),
                    Appearance::default(),
                    Appearance::default(),
                    Appearance {
                        size_percent: 200,
                        ..Appearance::default()
                    }
                ]
            )
        );
    }

    #[test]
    fn damaged_documents_fall_back_safely() {
        let fallback = (Settings::default(), None, vec![Appearance::default()]);
        for text in ["", "{", "[]", r#"{"sound": 3}"#, r#"{"display": 3}"#] {
            assert_eq!(Settings::parse(text), fallback);
        }
        assert_eq!(Settings::parse(r#"{"companions":"nope"}"#), fallback);
        assert_eq!(Settings::parse(r#"{"companions":[]}"#).2, Vec::new());
    }

    #[test]
    fn sizes_cycle_through_the_four_choices() {
        let mut appearance = Appearance::default();
        for percent in [150, 200, 50, 100] {
            appearance.size_percent = appearance.next_size();
            assert_eq!(appearance.size_percent, percent);
        }
    }

    #[test]
    fn size_and_outfit_changes_preserve_names_only_in_existing_preview_settings() {
        let (_, _, mut looks) =
            Settings::parse(r#"{"companions":[{"name":"봄이"},{"outfit":"santa"}]}"#);
        looks[0].size_percent = 150;
        looks[0].select_outfit(Outfit::Santa, false);
        let text = Settings::default().text(None, &looks);
        let saved: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(saved["companions"][0]["name"], "봄이");
        assert!(saved["companions"][1].get("name").is_none());
        assert_eq!(Settings::parse(&text).2, looks);
    }

    #[test]
    fn a_failed_companion_returns_before_waiting_friends_but_a_dismissed_one_does_not() {
        let lost = Appearance::parse(&json!({"name":"봄이","outfit":"santa","size_percent":50}));
        let survivor = large_default();
        let friend = Appearance::default();
        let mut waiting = VecDeque::from([friend.clone()]);
        Removal::SurfaceFailure.apply(lost.clone(), &mut waiting);

        let saved: Vec<_> = std::iter::once(survivor.clone())
            .chain(waiting.iter().cloned())
            .collect();
        let text = Settings::default().text(None, &saved);
        assert_eq!(
            Settings::parse(&text).2,
            [survivor, lost.clone(), friend.clone()]
        );

        let restored = waiting.pop_front().unwrap();
        assert_eq!(restored, lost);
        Removal::Dismiss.apply(restored, &mut waiting);
        assert_eq!(waiting, [friend]);
    }
}

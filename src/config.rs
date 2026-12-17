use crate::keys::key_from_str;
use rdev::{Button, Key};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub mouse_button: String,
    #[serde(default)]
    pub mode: ExecutionMode,
    #[serde(default)]
    pub keys: Vec<KeyConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repeat_keys: Vec<RepeatKey>,
    pub interval_ms: Option<u64>,
    pub press_duration_ms: Option<u64>,
}

#[derive(Debug, Default, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ExecutionMode {
    #[default]
    Hold,
    Toggle,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RepeatKey {
    pub key: String,
    pub interval_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub press_ms: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum KeyConfig {
    Recorded {
        key: String,
        action: KeyAction,
        wait_ms: u64,
    },
    Detailed {
        key: String,
        press_ms: Option<u64>,
        delay_ms: Option<u64>,
    },
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum KeyAction {
    Down,
    Up,
}

#[derive(Debug, Clone, Copy)]
pub enum Action {
    Wait(u64),
    Key(Key, bool),
}

#[derive(Debug)]
pub struct ResolvedBinding {
    pub button: Button,
    pub mode: ExecutionMode,
    pub actions: Vec<Action>,
    pub repeats: Vec<ResolvedRepeat>,
}

#[derive(Debug, Clone, Copy)]
pub struct ResolvedRepeat {
    pub key: Key,
    pub interval_ms: u64,
    pub press_ms: u64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "default_interval")]
    pub interval_ms: u64,
    #[serde(default = "default_press")]
    pub press_duration_ms: u64,
    pub bindings: Vec<Binding>,
}
fn default_interval() -> u64 {
    100
}
fn default_press() -> u64 {
    30
}

fn parse_button(raw: &str) -> Result<Button, String> {
    match raw.trim().to_lowercase().as_str() {
        "left" => Ok(Button::Left),
        "right" => Ok(Button::Right),
        "middle" => Ok(Button::Middle),
        n => n
            .parse::<u8>()
            .map(crate::platform::button)
            .map_err(|_| format!("Invalid mouse button: {raw}")),
    }
}

impl Config {
    pub fn load_bindings(path: &Path) -> Result<Vec<ResolvedBinding>, String> {
        let text =
            fs::read_to_string(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        toml::from_str::<Self>(&text)
            .map_err(|e| e.to_string())?
            .resolve()
    }
    pub fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        config.resolve()?;
        Ok(config)
    }
    pub fn resolve(&self) -> Result<Vec<ResolvedBinding>, String> {
        let timing = |n: u64| {
            if n <= 600_000 {
                Ok(n)
            } else {
                Err("Timing must be between 0 and 600000 ms".to_string())
            }
        };
        timing(self.interval_ms)?;
        timing(self.press_duration_ms)?;
        let mut result: Vec<ResolvedBinding> = Vec::new();
        for binding in &self.bindings {
            let button = parse_button(&binding.mouse_button)?;
            if result.iter().any(|b| b.button == button) {
                return Err(format!("Duplicate mouse binding: {}", binding.mouse_button));
            }
            if binding.keys.is_empty() && binding.repeat_keys.is_empty() {
                return Err(format!("Binding {} has no keys", binding.mouse_button));
            }
            let press = timing(binding.press_duration_ms.unwrap_or(self.press_duration_ms))?;
            let gap = timing(binding.interval_ms.unwrap_or(self.interval_ms))?;
            let mut repeats: Vec<ResolvedRepeat> = Vec::new();
            for repeat in &binding.repeat_keys {
                let key = key_from_str(&repeat.key)
                    .ok_or_else(|| format!("Unknown repeat key: {}", repeat.key))?;
                let interval_ms = timing(repeat.interval_ms)?;
                if interval_ms == 0 {
                    return Err("Repeat interval must be between 1 and 600000 ms".into());
                }
                let press_ms = timing(repeat.press_ms.unwrap_or(press))?;
                if press_ms > interval_ms {
                    return Err(format!(
                        "Repeat key {} press duration must not exceed its interval",
                        repeat.key
                    ));
                }
                if repeats.iter().any(|r| r.key == key) {
                    return Err(format!("Duplicate repeat key: {}", repeat.key));
                }
                repeats.push(ResolvedRepeat {
                    key,
                    interval_ms,
                    press_ms,
                });
            }
            let mut actions = Vec::new();
            let mut held = Vec::new();
            for step in &binding.keys {
                let (name, down, up) = match step {
                    KeyConfig::Recorded {
                        key,
                        action,
                        wait_ms,
                    } => {
                        let k = key_from_str(key).ok_or_else(|| format!("Unknown key: {key}"))?;
                        let is_down = matches!(action, KeyAction::Down);
                        if is_down {
                            if held.contains(&k) {
                                return Err(format!("Repeated key down: {key}"));
                            }
                            held.push(k);
                        } else {
                            let index = held
                                .iter()
                                .position(|v| *v == k)
                                .ok_or_else(|| format!("Key up without down: {key}"))?;
                            held.remove(index);
                        }
                        actions.push(Action::Wait(timing(*wait_ms)?));
                        actions.push(Action::Key(k, is_down));
                        continue;
                    }
                    KeyConfig::Detailed {
                        key,
                        press_ms,
                        delay_ms,
                    } => (
                        key,
                        timing(press_ms.unwrap_or(press))?,
                        timing(delay_ms.unwrap_or(gap))?,
                    ),
                };
                let key = key_from_str(name).ok_or_else(|| format!("Unknown key: {name}"))?;
                if held.contains(&key) {
                    return Err(format!("Key already held: {name}"));
                }
                actions.extend([
                    Action::Key(key, true),
                    Action::Wait(down),
                    Action::Key(key, false),
                    Action::Wait(up),
                ]);
            }
            if !held.is_empty() {
                return Err("Recording contains keys without a release".into());
            }
            // A manual tap already includes its trailing delay.
            if matches!(binding.keys.last(), Some(KeyConfig::Recorded { .. })) {
                actions.push(Action::Wait(gap));
            }
            // Explicit step overrides can zero out even a nonzero default gap.
            if !actions.is_empty() && !actions.iter().any(|a| matches!(a, Action::Wait(1..))) {
                actions.push(Action::Wait(1));
            }
            result.push(ResolvedBinding {
                button,
                mode: binding.mode,
                actions,
                repeats,
            });
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_format_round_trips_and_uses_timing_defaults() {
        let text = "press_duration_ms=50\ninterval_ms=12\n[[bindings]]\nname='Tap A'\nmouse_button='Left'\nkeys=[{key='a',press_ms=7}]";
        let config = Config::parse(text).unwrap();
        let resolved = config.resolve().unwrap();
        assert_eq!(resolved[0].button, Button::Left);
        assert_eq!(config.bindings[0].mode, ExecutionMode::Hold);
        assert_eq!(resolved[0].mode, ExecutionMode::Hold);
        assert!(matches!(resolved[0].actions[1], Action::Wait(7)));
        assert!(matches!(resolved[0].actions[3], Action::Wait(12)));
        assert!(resolved[0].repeats.is_empty());
        let encoded = toml::to_string(&config).unwrap();
        let reloaded = Config::parse(&encoded).unwrap();
        assert_eq!(reloaded.bindings[0].name.as_deref(), Some("Tap A"));
        let json = serde_json::to_value(&config).unwrap();
        assert!(json.get("mouse_button").is_none());
        assert!(json.get("keys").is_none());
        assert!(json["bindings"][0].get("repeat_keys").is_none());
        let decoded: Config = serde_json::from_value(json).unwrap();
        assert!(matches!(
            decoded.resolve().unwrap()[0].actions[1],
            Action::Wait(7)
        ));
    }

    #[test]
    fn execution_modes_round_trip_and_reject_unknown_values() {
        for (name, mode) in [
            ("hold", ExecutionMode::Hold),
            ("toggle", ExecutionMode::Toggle),
        ] {
            let text = format!("[[bindings]]\nmouse_button='3'\nmode='{name}'\nkeys=[{{key='a'}}]");
            let config = Config::parse(&text).unwrap();
            assert_eq!(config.resolve().unwrap()[0].mode, mode);
            let encoded = toml::to_string(&config).unwrap();
            assert_eq!(Config::parse(&encoded).unwrap().bindings[0].mode, mode);
            let json = serde_json::to_value(&config).unwrap();
            assert_eq!(json["bindings"][0]["mode"], name);
            assert_eq!(
                serde_json::from_value::<Config>(json).unwrap().bindings[0].mode,
                mode
            );
        }
        for mode in ["'repeat'", "'Toggle'", "''", "42", "true"] {
            let text = format!("[[bindings]]\nmouse_button='3'\nmode={mode}\nkeys=[{{key='a'}}]");
            assert!(Config::parse(&text).is_err(), "{text}");
        }
        assert!(serde_json::from_str::<Config>(
            r#"{"bindings":[{"mouse_button":"3","mode":null,"keys":[{"key":"a"}]}]}"#
        )
        .is_err());
    }

    #[test]
    fn bindings_are_required_but_may_be_empty() {
        let config = Config::parse("bindings=[]").unwrap();
        assert!(config.resolve().unwrap().is_empty());
        assert_eq!(config.interval_ms, 100);
        assert_eq!(config.press_duration_ms, 30);
        assert!(Config::parse(&toml::to_string(&config).unwrap())
            .unwrap()
            .bindings
            .is_empty());
        assert!(serde_json::from_str::<Config>(r#"{"bindings":[]}"#)
            .unwrap()
            .resolve()
            .unwrap()
            .is_empty());
        for text in ["", "interval_ms=100", "press_duration_ms=30"] {
            assert!(Config::parse(text).is_err(), "{text}");
        }
        assert!(serde_json::from_str::<Config>(r#"{"interval_ms":100}"#).is_err());
    }

    #[test]
    fn legacy_and_unknown_fields_are_rejected() {
        for text in [
            "mouse_button='Left'\nkeys=[{key='a'}]\nbindings=[]",
            "keys=[]\nbindings=[]",
            "mouse_button='Left'\nbindings=[]",
            "interval_mss=3\nbindings=[]",
            "[[bindings]]\nmouse_button='Left'\nkeys=['a']",
            "[[bindings]]\nmouse_button='Left'\nkeys=[{key='a',unknown=3}]",
            "[[bindings]]\nmouse_button='Left'\nkeys=[{key='a',wait_ms=0}]",
            "[[bindings]]\nmouse_button='Left'\nkeys=[{key='a',action='down',wait_ms=0,press_ms=1}]",
            "[[bindings]]\nmouse_button='Left'\nkeys=[{key='a'}]\nunknown=1",
        ] {
            assert!(Config::parse(text).is_err(), "{text}");
        }
        for json in [
            r#"{"bindings":[],"keys":[]}"#,
            r#"{"bindings":[{"mouse_button":"Left","keys":["a"]}]}"#,
        ] {
            assert!(serde_json::from_str::<Config>(json).is_err(), "{json}");
        }
    }

    #[test]
    fn invalid_bindings_and_timings_are_rejected() {
        for text in [
            "bindings=[]\ninterval_ms=600001",
            "bindings=[]\npress_duration_ms=600001",
            "[[bindings]]\nmouse_button='Left'\nkeys=[]",
            "[[bindings]]\nmouse_button='Left'\nkeys=[{key='typo'}]",
            "[[bindings]]\nmouse_button='Left'\nkeys=[{key='a',press_ms=600001}]",
            "[[bindings]]\nmouse_button='Left'\nkeys=[{key='a',delay_ms=600001}]",
            "[[bindings]]\nmouse_button='0'\nkeys=[{key='a'}]\n[[bindings]]\nmouse_button='Left'\nkeys=[{key='b'}]",
            "[[bindings]]\nmouse_button='Left'\nkeys=[{key='a',action='up',wait_ms=0}]",
            "[[bindings]]\nmouse_button='Left'\nkeys=[{key='a',action='down',wait_ms=0}]",
            "[[bindings]]\nmouse_button='Left'\nkeys=[{key='a',action='down',wait_ms=0},{key='A',action='down',wait_ms=0}]",
        ] {
            assert!(Config::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn numeric_button_aliases_match_physical_buttons() {
        for (raw, button) in [
            (" 00 ", Button::Left),
            ("+1", Button::Right),
            ("02", Button::Middle),
            ("003", Button::Unknown(3)),
        ] {
            assert_eq!(parse_button(raw), Ok(button));
        }
        let duplicate = "[[bindings]]\nmouse_button='00'\nkeys=[{key='a'}]\n[[bindings]]\nmouse_button='Left'\nkeys=[{key='b'}]";
        assert!(Config::parse(duplicate)
            .unwrap_err()
            .contains("Duplicate mouse"));
    }

    #[test]
    fn mixed_sequence_uses_the_last_taps_delay_once() {
        let text = "[[bindings]]\nmouse_button='Left'\nkeys=[{key='a',action='down',wait_ms=0},{key='a',action='up',wait_ms=30},{key='b',delay_ms=17}]";
        let bindings = Config::parse(text).unwrap().resolve().unwrap();
        assert!(matches!(bindings[0].actions.last(), Some(Action::Wait(17))));
    }

    #[test]
    fn missing_and_invalid_files_never_fall_back_or_overwrite() {
        let invalid = std::env::temp_dir().join(format!(
            "mousehelper-invalid-config-test-{}.toml",
            std::process::id()
        ));
        fs::write(&invalid, "broken = [").unwrap();
        assert!(Config::load_bindings(&invalid).is_err());
        assert_eq!(fs::read_to_string(&invalid).unwrap(), "broken = [");
        fs::remove_file(&invalid).unwrap();
        assert!(Config::load_bindings(&invalid).is_err());
        assert!(!invalid.exists());
    }

    #[test]
    fn recorded_chord_is_preserved() {
        let config = Config::parse("[[bindings]]\nmouse_button='Left'\nkeys=[{key='ctrl',action='down',wait_ms=0},{key='a',action='down',wait_ms=10},{key='a',action='up',wait_ms=20},{key='ctrl',action='up',wait_ms=0}]").unwrap();
        let resolved = config.resolve().unwrap();
        assert_eq!(resolved[0].actions.len(), 9);
        assert!(matches!(resolved[0].actions[2], Action::Wait(10)));
        assert!(matches!(resolved[0].actions[4], Action::Wait(20)));
        let reloaded = Config::parse(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(reloaded.resolve().unwrap()[0].actions.len(), 9);
    }

    #[test]
    fn repeat_only_bindings_inherit_press_and_round_trip() {
        let text = "press_duration_ms=40\n[[bindings]]\nmouse_button='3'\nrepeat_keys=[{key='R',interval_ms=4000},{key='T',interval_ms=10000,press_ms=20}]";
        let config = Config::parse(text).unwrap();
        let resolved = config.resolve().unwrap();
        assert!(resolved[0].actions.is_empty());
        assert_eq!(resolved[0].repeats[0].key, Key::KeyR);
        assert_eq!(resolved[0].repeats[0].press_ms, 40);
        assert_eq!(resolved[0].repeats[1].interval_ms, 10000);
        assert_eq!(resolved[0].repeats[1].press_ms, 20);
        let encoded = toml::to_string(&config).unwrap();
        let reloaded = Config::parse(&encoded).unwrap();
        assert_eq!(reloaded.bindings[0].repeat_keys.len(), 2);

        let local = Config::parse("press_duration_ms=40\n[[bindings]]\nmouse_button='3'\npress_duration_ms=25\nrepeat_keys=[{key='r',interval_ms=4000}]").unwrap();
        assert_eq!(local.resolve().unwrap()[0].repeats[0].press_ms, 25);
    }

    #[test]
    fn invalid_repeats_are_rejected() {
        for repeats in [
            "[{key='r',interval_ms=0}]",
            "[{key='r',interval_ms=600001}]",
            "[{key='r',interval_ms=20}]",
            "[{key='r',interval_ms=100,press_ms=101}]",
            "[{key='typo',interval_ms=4000}]",
            "[{key='r',interval_ms=4000},{key='R',interval_ms=10000}]",
            "[{key='r',interval_ms=4000,typo=1}]",
        ] {
            let text = format!("[[bindings]]\nmouse_button='3'\nrepeat_keys={repeats}");
            assert!(Config::parse(&text).is_err(), "{text}");
        }
        assert!(Config::parse(
            "[[bindings]]\nmouse_button='3'\nrepeat_keys=[{key='r',interval_ms=1,press_ms=0}]"
        )
        .is_ok());
    }
}

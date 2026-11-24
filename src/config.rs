//! The config: `resources/config.toml` (embedded, Walker's defaults)
//! overlaid with `$XDG_CONFIG_HOME/rwalker/config.toml`, with Walker's merge
//! rules:
//!
//! * values override, tables merge key by key;
//! * `providers.prefixes` merge by provider (a user entry replaces the
//!   prefix of the same provider, or is added);
//! * `providers.actions.<provider>` merge by action name; `unset = true`
//!   removes a default action. Order is kept: defaults first, in their
//!   order, then new user actions.
//!
//! Top-level scalar settings can also come from `RWALKER_<NAME>` variables
//! (`RWALKER_THEME=foo`).

use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;
use toml::{Table, Value};

pub const DEFAULT_CONFIG: &str = include_str!("../resources/config.toml");

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq, Default)]
pub enum After {
    KeepOpen,
    #[default]
    Close,
    Nothing,
    SimpleDelete,
    Reload,
    ClearReload,
    AsyncClearReload,
    AsyncReload,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Action {
    pub action: String,
    pub default: Option<bool>,
    pub unset: Option<bool>,
    #[serde(default = "default_bind")]
    pub bind: String,
    #[serde(default)]
    pub after: After,
    pub label: Option<String>,
}

fn default_bind() -> String {
    "Return".into()
}

impl Action {
    pub fn new(action: &str, bind: &str, label: &str, after: After, default: bool) -> Action {
        Action {
            action: action.into(),
            default: Some(default),
            unset: None,
            bind: bind.into(),
            after,
            label: (!label.is_empty()).then(|| label.into()),
        }
    }

    pub fn is_default(&self) -> bool {
        self.default.unwrap_or(false)
    }

    /// The action name sent to elephant: `start:keep` is `start`.
    pub fn name(&self) -> &str {
        match self.action.split_once(':') {
            Some((first, "keep")) => first,
            _ => &self.action,
        }
    }

    pub fn label(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.action)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct EmergencyEntry {
    pub text: String,
    pub command: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Placeholder {
    pub input: String,
    pub list: String,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Layer {
    Top,
    Overlay,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Shell {
    pub exclusive_zone: i32,
    pub layer: Layer,
    pub anchor_top: bool,
    pub anchor_bottom: bool,
    pub anchor_left: bool,
    pub anchor_right: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Keybinds {
    pub close: Vec<String>,
    pub next: Vec<String>,
    pub previous: Vec<String>,
    pub left: Vec<String>,
    pub right: Vec<String>,
    pub up: Vec<String>,
    pub down: Vec<String>,
    pub toggle_exact: Vec<String>,
    pub show_actions: Vec<String>,
    pub resume_last_query: Vec<String>,
    pub quick_activate: Option<Vec<String>>,
    pub page_down: Vec<String>,
    pub page_up: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProviderSet {
    pub default: Vec<String>,
    pub empty: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Prefix {
    pub prefix: String,
    pub provider: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Clipboard {
    pub time_format: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Providers {
    pub default: Vec<String>,
    pub empty: Vec<String>,
    pub ignore_preview: Vec<String>,
    pub max_results: i32,
    #[serde(default)]
    pub max_results_provider: HashMap<String, i32>,
    #[serde(default)]
    pub argument_delimiter: HashMap<String, String>,
    pub prefixes: Vec<Prefix>,
    pub clipboard: Clipboard,
    pub actions: HashMap<String, Vec<Action>>,
    #[serde(default)]
    pub sets: HashMap<String, ProviderSet>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Niri {
    pub launch_on_empty_workspace: bool,
    pub launch_on_startup: bool,
    pub cmd_on_esc: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    pub debug: bool,
    pub single_click_activation: bool,
    pub actions_as_menu: bool,
    pub force_keyboard_focus: bool,
    pub disable_mouse: bool,
    pub click_to_close: bool,
    pub close_when_open: bool,
    pub hide_quick_activation: bool,
    pub hide_action_hints: bool,
    pub hide_action_hints_dmenu: bool,
    pub hide_return_action: bool,
    pub keybind_symbols: bool,
    pub selection_wrap: bool,
    pub resume_last_query: bool,
    pub global_argument_delimiter: String,
    pub theme: String,
    pub exact_search_prefix: String,
    pub providers: Providers,
    pub installed_providers: Option<Vec<String>>,
    pub emergencies: Option<Vec<EmergencyEntry>>,
    pub keybinds: Keybinds,
    pub shell: Shell,
    pub as_window: bool,
    pub additional_theme_location: Option<String>,
    pub placeholders: Option<HashMap<String, Placeholder>>,
    pub columns: Option<HashMap<String, u32>>,
    pub page_jump_items: u32,
    /// Video previews aren't supported; the setting is accepted.
    #[allow(dead_code)]
    pub autoplay_videos: bool,
    pub ext_background_effect_blur: bool,
    pub niri: Niri,
    pub blur_corner_radius: i32,
    /// Not in GTK Walker: free the Vulkan device while hidden.
    pub release_gpu_when_hidden: bool,
}

impl Config {
    /// Loads the config. Problems with the user's file are returned as an
    /// error message alongside the defaults (Walker shows it in the window).
    pub fn load() -> (Config, Option<String>) {
        let mut base: Table = DEFAULT_CONFIG
            .parse()
            .expect("the embedded config is valid");
        let mut error = None;
        if let Some(path) = user_config_path() {
            match std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|s| s.parse::<Table>().map_err(|e| e.to_string()))
            {
                Ok(user) => merge_root(&mut base, user),
                Err(e) => error = Some(format!("Config: {e}")),
            }
        }
        apply_env(&mut base);
        match Value::Table(base.clone()).try_into::<Config>() {
            Ok(config) => (config, error),
            Err(e) => {
                let defaults = Value::Table(DEFAULT_CONFIG.parse().unwrap())
                    .try_into()
                    .unwrap();
                (defaults, Some(format!("Config: {e}")))
            }
        }
    }

    #[cfg(test)]
    pub fn defaults() -> Config {
        Value::Table(DEFAULT_CONFIG.parse().unwrap())
            .try_into()
            .unwrap()
    }

    /// The configured actions of a provider; `activate` on Return if none.
    pub fn actions(&self, provider: &str) -> Vec<Action> {
        self.providers
            .actions
            .get(provider)
            .cloned()
            .unwrap_or_else(|| vec![Action::new("activate", "Return", "", After::Close, true)])
    }
}

pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".config"))
        .join("rwalker")
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/".into())
}

fn user_config_path() -> Option<PathBuf> {
    let path = config_dir().join("config.toml");
    if path.exists() {
        return Some(path);
    }
    // Then XDG_CONFIG_DIRS (system-wide).
    let dirs = std::env::var("XDG_CONFIG_DIRS").unwrap_or_else(|_| "/etc/xdg".into());
    dirs.split(':')
        .map(|d| PathBuf::from(d).join("rwalker/config.toml"))
        .find(|p| p.exists())
}

fn merge_root(base: &mut Table, user: Table) {
    for (key, value) in user {
        match (key.as_str(), base.get_mut(&key), value) {
            ("providers", Some(Value::Table(b)), Value::Table(u)) => merge_providers(b, u),
            (_, Some(Value::Table(b)), Value::Table(u)) => merge_tables(b, u),
            (_, _, value) => {
                base.insert(key, value);
            }
        }
    }
}

fn merge_tables(base: &mut Table, user: Table) {
    for (key, value) in user {
        match (base.get_mut(&key), value) {
            (Some(Value::Table(b)), Value::Table(u)) => merge_tables(b, u),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

fn merge_providers(base: &mut Table, user: Table) {
    for (key, value) in user {
        match (key.as_str(), value) {
            ("prefixes", Value::Array(user_prefixes)) => {
                let list = base
                    .entry("prefixes")
                    .or_insert_with(|| Value::Array(Vec::new()));
                let Value::Array(list) = list else { continue };
                for p in user_prefixes {
                    let provider = p.get("provider").cloned();
                    match list
                        .iter_mut()
                        .find(|e| e.get("provider") == provider.as_ref())
                    {
                        Some(existing) => {
                            if let (Value::Table(e), Some(prefix)) = (existing, p.get("prefix")) {
                                e.insert("prefix".into(), prefix.clone());
                            }
                        }
                        None => list.push(p),
                    }
                }
            }
            ("actions", Value::Table(user_actions)) => {
                let all = base
                    .entry("actions")
                    .or_insert_with(|| Value::Table(Table::new()));
                let Value::Table(all) = all else { continue };
                for (provider, actions) in user_actions {
                    let Value::Array(user_list) = actions else {
                        continue;
                    };
                    match all.get_mut(&provider) {
                        Some(Value::Array(defaults)) => {
                            for a in user_list {
                                let name = a.get("action").cloned();
                                match defaults
                                    .iter_mut()
                                    .find(|d| d.get("action") == name.as_ref())
                                {
                                    Some(d) => *d = a,
                                    None => defaults.push(a),
                                }
                            }
                            defaults
                                .retain(|a| a.get("unset").and_then(Value::as_bool) != Some(true));
                        }
                        _ => {
                            let mut list = user_list;
                            list.retain(|a| a.get("unset").and_then(Value::as_bool) != Some(true));
                            all.insert(provider, Value::Array(list));
                        }
                    }
                }
            }
            ("sets", value) => {
                base.insert(key, value);
            }
            (_, Value::Table(u)) => match base.get_mut(&key) {
                Some(Value::Table(b)) => merge_tables(b, u),
                _ => {
                    base.insert(key, Value::Table(u));
                }
            },
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

/// `RWALKER_<KEY>` overrides top-level scalar settings.
fn apply_env(base: &mut Table) {
    let keys: Vec<String> = base.keys().cloned().collect();
    for key in keys {
        let Ok(raw) = std::env::var(format!("RWALKER_{}", key.to_uppercase())) else {
            continue;
        };
        let value = match base.get(&key) {
            Some(Value::Boolean(_)) => match raw.as_str() {
                "true" | "1" => Value::Boolean(true),
                "false" | "0" => Value::Boolean(false),
                _ => continue,
            },
            Some(Value::Integer(_)) => match raw.parse() {
                Ok(v) => Value::Integer(v),
                Err(_) => continue,
            },
            Some(Value::String(_)) => Value::String(raw),
            _ => continue,
        };
        base.insert(key, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merged(user: &str) -> Config {
        let mut base: Table = DEFAULT_CONFIG.parse().unwrap();
        merge_root(&mut base, user.parse().unwrap());
        Value::Table(base).try_into().unwrap()
    }

    #[test]
    fn defaults_parse() {
        let c = Config::defaults();
        assert_eq!(c.theme, "default");
        assert_eq!(c.providers.max_results, 50);
        assert_eq!(c.keybinds.close, ["Escape"]);
        assert_eq!(c.actions("desktopapplications")[0].action, "start");
        assert_eq!(c.actions("unknown")[0].action, "activate");
    }

    #[test]
    fn user_values_merge() {
        let c = merged(
            r##"
            theme = "mine"
            [keybinds]
            close = ["ctrl q"]
            [[providers.prefixes]]
            prefix = "~"
            provider = "files"
            [[providers.prefixes]]
            prefix = "#"
            provider = "snippets"
            [[providers.actions.desktopapplications]]
            action = "start"
            bind = "ctrl Return"
            [[providers.actions.desktopapplications]]
            action = "pin"
            unset = true
            [[providers.actions.desktopapplications]]
            action = "custom"
            [[providers.actions.newprovider]]
            action = "go"
            "##,
        );
        assert_eq!(c.theme, "mine");
        assert_eq!(c.keybinds.close, ["ctrl q"]);
        assert_eq!(c.keybinds.next, ["Down"]);
        let files = c
            .providers
            .prefixes
            .iter()
            .find(|p| p.provider == "files")
            .unwrap();
        assert_eq!(files.prefix, "~");
        assert!(
            c.providers
                .prefixes
                .iter()
                .any(|p| p.provider == "snippets")
        );
        let apps = &c.providers.actions["desktopapplications"];
        assert_eq!(apps[0].action, "start");
        assert_eq!(apps[0].bind, "ctrl Return");
        assert_eq!(apps[0].after, After::Close);
        assert!(!apps.iter().any(|a| a.action == "pin"));
        assert_eq!(apps.last().unwrap().action, "custom");
        assert_eq!(c.providers.actions["newprovider"][0].bind, "Return");
        // Untouched defaults stay.
        assert_eq!(c.providers.actions["calc"][0].action, "copy");
    }

    #[test]
    fn keep_suffix() {
        let a = Action::new("start:keep", "shift Return", "", After::KeepOpen, false);
        assert_eq!(a.name(), "start");
        assert_eq!(
            Action::new("menus:open", "Return", "", After::Nothing, false).name(),
            "menus:open"
        );
    }
}

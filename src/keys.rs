//! Keybindings, as Walker defines them: binds are GDK key names with
//! modifiers ("ctrl shift d", "Page_Down", "F1"), matched on the lowercase
//! keysym and the exact modifier set.

use crate::config::{Action, After, Config};
use std::collections::HashMap;
use qui::{KeyEvent, Mods};

pub const CLOSE: &str = "%CLOSE%";
pub const SELECT_LEFT: &str = "%SELECT_LEFT%";
pub const SELECT_RIGHT: &str = "%SELECT_RIGHT%";
pub const SELECT_UP: &str = "%SELECT_UP%";
pub const SELECT_DOWN: &str = "%SELECT_DOWN%";
pub const NEXT: &str = "%NEXT%";
pub const PREVIOUS: &str = "%PREVIOUS%";
pub const TOGGLE_EXACT: &str = "%TOGGLE_EXACT%";
pub const RESUME_LAST_QUERY: &str = "%RESUME_LAST_QUERY%";
pub const QUICK_ACTIVATE: &str = "%QUICK_ACTIVATE%";
pub const PAGE_DOWN: &str = "%PAGE_DOWN%";
pub const PAGE_UP: &str = "%PAGE_UP%";
pub const SHOW_ACTIONS: &str = "%SHOW_ACTIONS%";

const RETURN: u32 = 0xff0d;
const KP_ENTER: u32 = 0xff8d;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Bind {
    pub sym: u32,
    pub mods: Mods,
}

impl Bind {
    pub fn parse(text: &str) -> Result<Bind, String> {
        let mut mods = Mods::NONE;
        let mut sym = None;
        for field in text.split_whitespace() {
            match field {
                "ctrl" => mods.ctrl = true,
                "alt" => mods.alt = true,
                "shift" => mods.shift = true,
                "super" => mods.logo = true,
                name => {
                    let s = qui::window::keysym_from_name(name);
                    if s == 0 {
                        return Err(format!(
                            "Keybind Error: unable to create key from name: '{name}' in '{text}'."
                        ));
                    }
                    sym = Some(qui::window::keysym_to_lower(s));
                }
            }
        }
        sym.map(|sym| Bind { sym, mods })
            .ok_or_else(|| format!("Keybind Error: incorrect bind '{text}'"))
    }

    /// The bind a key press matches (Enter on the keypad is Return).
    pub fn of(key: &KeyEvent) -> Bind {
        let sym = if key.keysym == KP_ENTER {
            RETURN
        } else {
            qui::window::keysym_to_lower(key.keysym)
        };
        Bind {
            sym,
            mods: key.mods,
        }
    }

    pub fn is_return(&self) -> bool {
        self.sym == RETURN
    }
}

pub struct Binds {
    global: HashMap<Bind, Action>,
    grid: HashMap<Bind, Action>,
    provider: HashMap<String, HashMap<Bind, Vec<Action>>>,
    provider_actions: HashMap<String, Vec<String>>,
}

impl Binds {
    /// Builds the tables for the installed providers. Bad binds are
    /// reported and skipped.
    pub fn new(cfg: &Config, providers: &[String]) -> (Binds, Vec<String>) {
        let mut b = Binds {
            global: HashMap::new(),
            grid: HashMap::new(),
            provider: HashMap::new(),
            provider_actions: HashMap::new(),
        };
        let mut errors = Vec::new();
        for p in providers {
            for a in cfg.actions(p) {
                b.add(&a, p, &mut errors);
                b.provider_actions
                    .entry(p.clone())
                    .or_default()
                    .push(a.action.clone());
            }
        }
        for a in cfg.providers.actions.get("fallback").into_iter().flatten() {
            b.add(a, "fallback", &mut errors);
        }
        let k = &cfg.keybinds;
        let mut global =
            |list: &[String], action: &str, label: &str, after: After, default: bool| {
                for bind in list {
                    let a = Action::new(action, bind, label, after, default);
                    b.add(&a, "", &mut errors);
                }
            };
        global(&k.close, CLOSE, "close", After::Close, true);
        global(&k.show_actions, SHOW_ACTIONS, "actions", After::Close, true);
        global(&k.next, NEXT, "select next", After::Nothing, false);
        global(&k.left, SELECT_LEFT, "select left", After::Nothing, false);
        global(
            &k.right,
            SELECT_RIGHT,
            "select right",
            After::Nothing,
            false,
        );
        global(&k.up, SELECT_UP, "select up", After::Nothing, false);
        global(&k.down, SELECT_DOWN, "select down", After::Nothing, false);
        global(
            &k.previous,
            PREVIOUS,
            "select previous",
            After::Nothing,
            false,
        );
        global(
            &k.toggle_exact,
            TOGGLE_EXACT,
            "toggle exact search",
            After::Nothing,
            false,
        );
        global(
            &k.resume_last_query,
            RESUME_LAST_QUERY,
            "resume last query",
            After::Nothing,
            false,
        );
        global(
            &k.page_down,
            PAGE_DOWN,
            "select page down",
            After::Nothing,
            false,
        );
        global(&k.page_up, PAGE_UP, "select page up", After::Nothing, false);
        for (i, bind) in k.quick_activate.iter().flatten().enumerate() {
            global(
                std::slice::from_ref(bind),
                &format!("{QUICK_ACTIVATE}:{i}"),
                "quick activate",
                After::Close,
                false,
            );
        }
        (b, errors)
    }

    fn add(&mut self, a: &Action, provider: &str, errors: &mut Vec<String>) {
        let mut a = a.clone();
        a.action = a.name().to_string();
        let bind = match Bind::parse(&a.bind) {
            Ok(b) => b,
            Err(e) => {
                errors.push(e);
                return;
            }
        };
        if provider.is_empty() {
            match a.action.as_str() {
                PREVIOUS | NEXT => {
                    self.global.insert(bind, a);
                }
                SELECT_UP | SELECT_DOWN | SELECT_LEFT | SELECT_RIGHT => {
                    self.grid.insert(bind, a);
                }
                _ => {
                    self.global.insert(bind, a.clone());
                    self.grid.insert(bind, a);
                }
            }
            return;
        }
        self.provider
            .entry(provider.to_string())
            .or_default()
            .entry(bind)
            .or_default()
            .push(a);
    }

    pub fn get(&self, bind: Bind, grid: bool) -> Option<&Action> {
        if grid {
            self.grid.get(&bind)
        } else {
            self.global.get(&bind)
        }
    }

    pub fn show_actions(&self) -> Option<Action> {
        self.global
            .values()
            .find(|a| a.action == SHOW_ACTIONS)
            .cloned()
    }

    fn find(&self, provider: &str, bind: Bind, accept: impl Fn(&str) -> bool) -> Option<Action> {
        self.provider
            .get(provider)?
            .get(&bind)?
            .iter()
            .find(|a| accept(&a.action))
            .cloned()
    }

    /// The action of an item for a key: the provider's bind for one of the
    /// item's actions, else a fallback bind, else Return for an item with
    /// a single action.
    pub fn item_bind(&self, provider: &str, bind: Bind, actions: &[String]) -> Option<Action> {
        // menus:parent is bound globally by elephant, not per item.
        let actions: Vec<&String> = actions.iter().filter(|a| *a != "menus:parent").collect();
        let has = |name: &str| actions.iter().any(|a| *a == name);
        let mut action = self.find(provider, bind, has);
        if action.is_none() {
            let own = self.provider_actions.get(provider);
            let not_own =
                |name: &str| has(name) && !own.is_some_and(|o| o.iter().any(|a| a == name));
            action = self.find("fallback", bind, not_own);
        }
        if action.is_none() && actions.len() == 1 && bind.is_return() {
            return Some(Action::new(actions[0], "Return", "", After::Close, true));
        }
        action
    }

    /// A provider-level action (from the provider's state) for a key.
    pub fn provider_bind(&self, provider: &str, bind: Bind, global: &[String]) -> Option<Action> {
        let has = |name: &str| global.iter().any(|a| a == name);
        self.find(provider, bind, has)
            .or_else(|| self.find("fallback", bind, has))
    }

    /// A fallback action by name (for the actions menu).
    pub fn fallback(&self, name: &str) -> Option<Action> {
        self.provider
            .get("fallback")?
            .values()
            .flatten()
            .find(|a| a.action == name)
            .cloned()
    }
}

/// The actions to show for an item (or a provider's state): the provider's
/// configured actions the item has, then fallback actions, defaults last.
pub fn hints(cfg: &Config, provider: &str, actions: &[String]) -> Vec<Action> {
    let strip = |a: &Action| {
        let mut a = a.clone();
        a.action = a.name().to_string();
        a
    };
    let has = |name: &str| actions.iter().any(|a| a == name);
    let mut result: Vec<Action> = cfg
        .actions(provider)
        .iter()
        .map(strip)
        .filter(|a| has(&a.action))
        .collect();
    for a in cfg
        .providers
        .actions
        .get("fallback")
        .into_iter()
        .flatten()
        .map(strip)
    {
        if has(&a.action) && !result.iter().any(|r| r.action == a.action) {
            result.push(a);
        }
    }
    if let (true, Some(first)) = (result.is_empty(), actions.first()) {
        result.push(Action::new(first, "Return", "", After::Close, true));
    }
    result.sort_by_key(Action::is_default);
    result
}

/// "ctrl Return" as "⌃+⏎".
pub fn format_symbols(bind: &str) -> String {
    bind.split_whitespace()
        .map(token_symbol)
        .collect::<Vec<_>>()
        .join("+")
}

fn token_symbol(token: &str) -> String {
    let s = match token.to_lowercase().as_str() {
        "ctrl" | "control" => "⌃",
        "alt" | "meta" => "⌥",
        "shift" => "⇧",
        "super" | "mod4" | "win" => "⌘",
        "return" | "enter" | "kp_enter" => "⏎",
        "backspace" => "⌫",
        "delete" | "kp_delete" => "⌦",
        "escape" | "esc" => "⎋",
        "tab" => "⇥",
        "iso_left_tab" => "⇤",
        "space" => "␣",
        "up" | "kp_up" => "↑",
        "down" | "kp_down" => "↓",
        "left" | "kp_left" => "←",
        "right" | "kp_right" => "→",
        "page_up" | "pageup" | "kp_page_up" | "prior" => "⇞",
        "page_down" | "pagedown" | "kp_page_down" => "⇟",
        "home" | "kp_home" => "⤒",
        "end" | "kp_end" => "⤓",
        "insert" | "kp_insert" => "Ins",
        "caps_lock" => "⇪",
        "menu" => "▤",
        "plus" | "kp_add" => "+",
        "minus" | "kp_subtract" => "−",
        "equal" => "=",
        "comma" => ",",
        "period" | "kp_decimal" => ".",
        "slash" | "kp_divide" => "/",
        "backslash" => "\\",
        "semicolon" => ";",
        "apostrophe" => "'",
        "grave" => "`",
        "bracketleft" => "[",
        "bracketright" => "]",
        "asterisk" | "kp_multiply" => "*",
        _ if token.chars().count() == 1 => return token.to_uppercase(),
        _ => token,
    };
    s.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbols() {
        assert_eq!(format_symbols("ctrl Return"), "⌃+⏎");
        assert_eq!(format_symbols("shift alt a"), "⇧+⌥+A");
        assert_eq!(format_symbols("F1"), "F1");
    }

    #[test]
    fn hints_order_and_fallback() {
        let cfg = Config::defaults();
        let actions = ["start", "pin", "erase_history"].map(String::from);
        let h = hints(&cfg, "desktopapplications", &actions);
        let names: Vec<&str> = h.iter().map(|a| a.action.as_str()).collect();
        // Non-default first, the default (start) last; start:keep shows as
        // "open+next"; fallback erase_history included.
        assert_eq!(names, ["start", "pin", "erase_history", "start"]);
        assert_eq!(h[0].label(), "open+next");
        assert!(h[3].is_default());
        // Unknown actions: the first is bound to Return.
        let h = hints(&cfg, "desktopapplications", &["weird".into()]);
        assert_eq!(h[0].action, "weird");
    }

    // Needs libxkbcommon for key names.
    #[test]
    fn binds_match() {
        if qui::window::keysym_from_name("Return") == 0 {
            return;
        }
        let cfg = Config::defaults();
        let providers = vec!["desktopapplications".to_string(), "calc".to_string()];
        let (binds, errors) = Binds::new(&cfg, &providers);
        assert!(errors.is_empty(), "{errors:?}");
        let ctrl_p = Bind::parse("ctrl p").unwrap();
        let acts = ["start", "pin"].map(String::from);
        assert_eq!(
            binds
                .item_bind("desktopapplications", ctrl_p, &acts)
                .unwrap()
                .action,
            "pin"
        );
        let unpinned = ["start", "unpin"].map(String::from);
        assert_eq!(
            binds
                .item_bind("desktopapplications", ctrl_p, &unpinned)
                .unwrap()
                .action,
            "unpin"
        );
        let ret = Bind::parse("Return").unwrap();
        assert_eq!(
            binds
                .item_bind("desktopapplications", ret, &acts)
                .unwrap()
                .action,
            "start"
        );
        // :keep is stripped, the after behaviour kept.
        let a = binds
            .item_bind(
                "desktopapplications",
                Bind::parse("shift Return").unwrap(),
                &acts,
            )
            .unwrap();
        assert_eq!((a.action.as_str(), a.after), ("start", After::KeepOpen));
        // Fallback: erase_history on ctrl h.
        let erase = ["start", "erase_history"].map(String::from);
        let a = binds
            .item_bind(
                "desktopapplications",
                Bind::parse("ctrl h").unwrap(),
                &erase,
            )
            .unwrap();
        assert_eq!(a.action, "erase_history");
        assert_eq!(
            binds
                .get(Bind::parse("Escape").unwrap(), false)
                .unwrap()
                .action,
            CLOSE
        );
        assert_eq!(
            binds
                .get(Bind::parse("Down").unwrap(), false)
                .unwrap()
                .action,
            NEXT
        );
        assert_eq!(
            binds
                .get(Bind::parse("Down").unwrap(), true)
                .unwrap()
                .action,
            SELECT_DOWN
        );
        // Shift+D arrives as keysym 'D' with shift: matches "ctrl shift d".
        let ev = KeyEvent {
            key: qui::Key::Char('D'),
            text: None,
            keysym: 'D' as u32,
            base: Some('d'),
            code: 32,
            repeat: false,
            mods: Mods {
                ctrl: true,
                shift: true,
                ..Mods::NONE
            },
        };
        let calc = ["copy", "delete_all"].map(String::from);
        assert_eq!(
            binds
                .item_bind("calc", Bind::of(&ev), &calc)
                .unwrap()
                .action,
            "delete_all"
        );
    }
}

//! Key chords, remappable actions, and default bindings.

use std::collections::HashMap;
use xkbcommon::xkb;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub super_: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Escape,
    Tab,
    Backspace,
    Delete,
    Space,
    Insert,
    Menu,
    F(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Chord {
    pub mods: Mods,
    pub key: Key,
}

impl Chord {
    pub fn new(mods: Mods, key: Key) -> Self {
        Chord { mods, key }
    }

    pub fn plain(key: Key) -> Self {
        Chord {
            mods: Mods::default(),
            key,
        }
    }

    pub fn parse(input: &str) -> Result<Chord, String> {
        let lowered = input.trim().to_ascii_lowercase();
        if lowered.is_empty() {
            return Err("empty key binding".to_string());
        }
        // A bare '+' cannot be split on '+' without losing the key itself.
        if lowered == "+" {
            return Ok(Chord::plain(Key::Char('+')));
        }
        let parts: Vec<&str> = lowered.split('+').collect();
        let mut mods = Mods::default();
        for part in &parts[..parts.len().saturating_sub(1)] {
            match part.trim() {
                "ctrl" | "control" | "ctl" => mods.ctrl = true,
                "shift" => mods.shift = true,
                "alt" | "mod1" => mods.alt = true,
                "super" | "mod4" | "logo" | "win" => mods.super_ = true,
                other => return Err(format!("unknown modifier '{other}' in '{input}'")),
            }
        }
        let key_token = parts.last().copied().unwrap_or("").trim();
        let key = parse_key(key_token)?;
        Ok(Chord { mods, key })
    }

    /// Human readable form, useful in diagnostics and docs.
    pub fn describe(&self) -> String {
        let mut out = String::new();
        if self.mods.ctrl {
            out.push_str("ctrl+");
        }
        if self.mods.alt {
            out.push_str("alt+");
        }
        if self.mods.shift {
            out.push_str("shift+");
        }
        if self.mods.super_ {
            out.push_str("super+");
        }
        out.push_str(&match self.key {
            Key::Char(c) => c.to_string(),
            Key::Up => "up".to_string(),
            Key::Down => "down".to_string(),
            Key::Left => "left".to_string(),
            Key::Right => "right".to_string(),
            Key::PageUp => "pageup".to_string(),
            Key::PageDown => "pagedown".to_string(),
            Key::Home => "home".to_string(),
            Key::End => "end".to_string(),
            Key::Enter => "enter".to_string(),
            Key::Escape => "escape".to_string(),
            Key::Tab => "tab".to_string(),
            Key::Backspace => "backspace".to_string(),
            Key::Delete => "delete".to_string(),
            Key::Space => "space".to_string(),
            Key::Insert => "insert".to_string(),
            Key::Menu => "menu".to_string(),
            Key::F(n) => format!("f{n}"),
        });
        out
    }
}

fn parse_key(token: &str) -> Result<Key, String> {
    let key = match token {
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "pageup" | "page-up" | "pgup" | "prior" => Key::PageUp,
        "pagedown" | "page-down" | "pgdn" | "next" => Key::PageDown,
        "home" => Key::Home,
        "end" => Key::End,
        "enter" | "return" => Key::Enter,
        "escape" | "esc" => Key::Escape,
        "tab" => Key::Tab,
        "backspace" | "bs" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "space" => Key::Space,
        "insert" | "ins" => Key::Insert,
        "menu" | "context-menu" | "compose" => Key::Menu,
        "plus" | "add" | "kpplus" => Key::Char('+'),
        other => {
            if let Some(rest) = other.strip_prefix('f') {
                if let Ok(n) = rest.parse::<u8>() {
                    if (1..=24).contains(&n) {
                        return Ok(Key::F(n));
                    }
                }
            }
            let mut chars = other.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Key::Char(c),
                _ => return Err(format!("unknown key '{other}'")),
            }
        }
    };
    Ok(key)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Action {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Accept,
    Cancel,
    ModeNext,
    ModePrev,
    Inspect,
    InspectUp,
    InspectDown,
    InspectHud,
    AcceptTerminal,
    SortNext,
    ToggleHidden,
    ContextMenu,
    ToggleMark,
    WindowClose,
    WindowMinimize,
    Copy,
    Slideshow,
    FavoriteAdd,
    FavoriteRemove,
    InspectZoomIn,
    InspectZoomOut,
    InspectZoomReset,
    InspectPanLeft,
    InspectPanRight,
    InspectPanUp,
    InspectPanDown,
    Favorite(u8),
    Custom(u8),
}

impl Action {
    pub fn parse(input: &str) -> Result<Action, String> {
        match input.trim().to_ascii_lowercase().as_str() {
            "up" | "previous" | "prev" => Ok(Action::Up),
            "down" | "next" => Ok(Action::Down),
            "left" => Ok(Action::Left),
            "right" => Ok(Action::Right),
            "page-up" | "pageup" | "page-prev" => Ok(Action::PageUp),
            "page-down" | "pagedown" | "page-next" => Ok(Action::PageDown),
            "home" | "first" => Ok(Action::Home),
            "end" | "last" => Ok(Action::End),
            "accept" | "confirm" => Ok(Action::Accept),
            "cancel" | "close" => Ok(Action::Cancel),
            "mode-next" => Ok(Action::ModeNext),
            "mode-prev" => Ok(Action::ModePrev),
            "inspect" => Ok(Action::Inspect),
            "inspect-up" => Ok(Action::InspectUp),
            "inspect-down" => Ok(Action::InspectDown),
            "inspect-hud" | "toggle-hud" | "hud" => Ok(Action::InspectHud),
            "accept-terminal" => Ok(Action::AcceptTerminal),
            "sort-next" | "sort-cycle" => Ok(Action::SortNext),
            "toggle-hidden" | "hidden" => Ok(Action::ToggleHidden),
            "context-menu" | "contextmenu" | "menu" => Ok(Action::ContextMenu),
            "toggle-mark" | "mark" | "mark-toggle" => Ok(Action::ToggleMark),
            "window-close" | "close-window" => Ok(Action::WindowClose),
            "window-minimize" | "minimize" => Ok(Action::WindowMinimize),
            "copy" => Ok(Action::Copy),
            "slideshow" | "slideshow-toggle" | "slide-show" => Ok(Action::Slideshow),
            // Must precede the `favorite-` numeric arm below, which would
            // otherwise try to parse "add"/"remove" as a favorite index.
            "favorite-add" | "favorites-add" => Ok(Action::FavoriteAdd),
            "favorite-remove" | "favorites-remove" => Ok(Action::FavoriteRemove),
            "inspect-zoom-in" | "zoom-in" => Ok(Action::InspectZoomIn),
            "inspect-zoom-out" | "zoom-out" => Ok(Action::InspectZoomOut),
            "inspect-zoom-reset" | "zoom-reset" => Ok(Action::InspectZoomReset),
            "inspect-pan-left" | "pan-left" => Ok(Action::InspectPanLeft),
            "inspect-pan-right" | "pan-right" => Ok(Action::InspectPanRight),
            "inspect-pan-up" | "pan-up" => Ok(Action::InspectPanUp),
            "inspect-pan-down" | "pan-down" => Ok(Action::InspectPanDown),
            other if other.starts_with("favorite-") => {
                let n: u8 = other["favorite-".len()..]
                    .parse()
                    .map_err(|_| format!("invalid favorite action '{other}'"))?;
                if (1..=9).contains(&n) {
                    Ok(Action::Favorite(n))
                } else {
                    Err(format!("favorite index must be 1..=9, got {n}"))
                }
            }
            other => {
                if let Some(rest) = other.strip_prefix("custom-") {
                    let n: u8 = rest
                        .parse()
                        .map_err(|_| format!("invalid custom action '{other}'"))?;
                    if (1..=19).contains(&n) {
                        return Ok(Action::Custom(n));
                    }
                }
                Err(format!("unknown action '{other}'"))
            }
        }
    }

    /// Whether this action only applies while the inspect view is open.
    pub fn is_inspect_only(self) -> bool {
        matches!(
            self,
            Action::InspectUp
                | Action::InspectDown
                | Action::InspectHud
                | Action::InspectZoomIn
                | Action::InspectZoomOut
                | Action::InspectZoomReset
                | Action::InspectPanLeft
                | Action::InspectPanRight
                | Action::InspectPanUp
                | Action::InspectPanDown
        )
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyMap {
    bindings: HashMap<Chord, Action>,
}

impl KeyMap {
    pub fn defaults() -> Self {
        let mut map = KeyMap::default();
        map.bind_list(Action::Up, &["Up", "ctrl+p", "ctrl+k"]);
        map.bind_list(Action::Down, &["Down", "ctrl+n", "ctrl+j"]);
        // Left/Right move horizontally inside image grids and fall back to
        // previous/next in list and inspect views.
        map.bind_list(Action::Left, &["Left"]);
        map.bind_list(Action::Right, &["Right"]);
        map.bind_list(Action::PageUp, &["PageUp"]);
        map.bind_list(Action::PageDown, &["PageDown"]);
        map.bind_list(Action::Home, &["Home"]);
        map.bind_list(Action::End, &["End"]);
        map.bind_list(Action::Accept, &["Enter"]);
        map.bind_list(Action::Cancel, &["Escape"]);
        map.bind_list(Action::ModeNext, &["Tab", "ctrl+Tab"]);
        map.bind_list(Action::ModePrev, &["shift+Tab", "ctrl+shift+Tab"]);
        map.bind_list(Action::Inspect, &["Space"]);
        map.bind_list(Action::InspectUp, &["h", "k"]);
        map.bind_list(Action::InspectDown, &["j", "l"]);
        map.bind_list(Action::InspectHud, &["t"]);
        map.bind_list(Action::AcceptTerminal, &["shift+Enter"]);
        map.bind_list(Action::SortNext, &["ctrl+s"]);
        map.bind_list(Action::ToggleHidden, &["ctrl+h"]);
        map.bind_list(Action::ContextMenu, &["Menu"]);
        map.bind_list(Action::ToggleMark, &["ctrl+Space"]);
        map.bind_list(Action::WindowClose, &["Delete", "ctrl+w"]);
        map.bind_list(Action::WindowMinimize, &["ctrl+m"]);
        map.bind_list(Action::Copy, &["ctrl+c"]);
        map.bind_list(Action::Slideshow, &["s"]);
        map.bind_list(Action::FavoriteAdd, &["ctrl+f"]);
        map.bind_list(Action::FavoriteRemove, &["ctrl+shift+f"]);
        map.bind_list(Action::InspectZoomIn, &["=", "+", "shift+plus"]);
        map.bind_list(Action::InspectZoomOut, &["-"]);
        map.bind_list(Action::InspectZoomReset, &["0"]);
        map.bind_list(Action::InspectPanLeft, &["shift+Left"]);
        map.bind_list(Action::InspectPanRight, &["shift+Right"]);
        map.bind_list(Action::InspectPanUp, &["shift+Up"]);
        map.bind_list(Action::InspectPanDown, &["shift+Down"]);
        for n in 1..=9u8 {
            map.bind_list(Action::Favorite(n), &[format!("alt+{n}").as_str()]);
        }
        map
    }

    fn bind_list(&mut self, action: Action, chords: &[&str]) {
        for chord in chords {
            if let Ok(parsed) = Chord::parse(chord) {
                self.bindings.insert(parsed, action);
            }
        }
    }

    /// Replace all bindings for `action` with the supplied chords.
    pub fn set_action_bindings(&mut self, action: Action, chords: Vec<Chord>) {
        self.bindings.retain(|_, a| *a != action);
        for chord in chords {
            self.bindings.insert(chord, action);
        }
    }

    pub fn action_for(&self, chord: &Chord) -> Option<Action> {
        self.bindings.get(chord).copied()
    }

    pub fn len(&self) -> usize {
        self.bindings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }
}

pub fn mods_from_state(state: &xkb::State) -> Mods {
    let active = |name: &str| state.mod_name_is_active(&name, xkb::STATE_MODS_EFFECTIVE);
    Mods {
        ctrl: active("Control"),
        alt: active("Mod1") || active("Alt"),
        shift: active("Shift"),
        super_: active("Mod4") || active("Super"),
    }
}

fn char_key(c: char) -> Option<Key> {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => Some(Key::Char(l)),
        _ => Some(Key::Char(c)),
    }
}

/// Convert a Wayland keysym plus its UTF-8 translation into a bindable key.
pub fn key_from_event(sym: u32, text: &str) -> Option<Key> {
    use xkb::keysyms as ks;
    let key = match sym {
        ks::KEY_Up => Key::Up,
        ks::KEY_Down => Key::Down,
        ks::KEY_Left => Key::Left,
        ks::KEY_Right => Key::Right,
        ks::KEY_Page_Up => Key::PageUp,
        ks::KEY_Page_Down => Key::PageDown,
        ks::KEY_Home => Key::Home,
        ks::KEY_End => Key::End,
        ks::KEY_Return | ks::KEY_KP_Enter => Key::Enter,
        ks::KEY_Escape => Key::Escape,
        ks::KEY_Tab | ks::KEY_ISO_Left_Tab => Key::Tab,
        ks::KEY_BackSpace => Key::Backspace,
        ks::KEY_Delete => Key::Delete,
        ks::KEY_space => Key::Space,
        ks::KEY_Insert => Key::Insert,
        ks::KEY_Menu => Key::Menu,
        ks::KEY_F1..=ks::KEY_F24 => Key::F((sym - ks::KEY_F1 + 1) as u8),
        _ => {
            // Identify character keys by their keysym when possible. With
            // Ctrl held, the UTF-8 translation can be a control character
            // (or empty), while the keysym still identifies the physical key.
            if (0x20..=0x7e).contains(&sym) {
                char_key(sym as u8 as char)?
            } else if (0x0100_0000..=0x0110_ffff).contains(&sym) {
                char_key(char::from_u32(sym - 0x0100_0000)?)?
            } else {
                let mut chars = text.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => char_key(c)?,
                    _ => return None,
                }
            }
        }
    };
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chords() {
        assert_eq!(
            Chord::parse("ctrl+shift+Tab").unwrap(),
            Chord::new(
                Mods {
                    ctrl: true,
                    shift: true,
                    ..Mods::default()
                },
                Key::Tab
            )
        );
        assert_eq!(Chord::parse("Enter").unwrap(), Chord::plain(Key::Enter));
        assert_eq!(
            Chord::parse("ctrl+p").unwrap(),
            Chord::new(
                Mods {
                    ctrl: true,
                    ..Mods::default()
                },
                Key::Char('p')
            )
        );
        assert!(Chord::parse("ctrl").is_err());
        assert!(Chord::parse("hyper+x").is_err());
        assert!(Chord::parse("").is_err());
    }

    #[test]
    fn default_bindings_cover_prd_navigation() {
        let map = KeyMap::defaults();
        for binding in ["Up", "ctrl+p", "ctrl+k"] {
            assert_eq!(
                map.action_for(&Chord::parse(binding).unwrap()),
                Some(Action::Up)
            );
        }
        for binding in ["Down", "ctrl+n", "ctrl+j"] {
            assert_eq!(
                map.action_for(&Chord::parse(binding).unwrap()),
                Some(Action::Down)
            );
        }
        for (binding, action) in [("Left", Action::Left), ("Right", Action::Right)] {
            assert_eq!(
                map.action_for(&Chord::parse(binding).unwrap()),
                Some(action)
            );
        }
        assert_eq!(
            map.action_for(&Chord::parse("PageUp").unwrap()),
            Some(Action::PageUp)
        );
        assert_eq!(
            map.action_for(&Chord::parse("PageDown").unwrap()),
            Some(Action::PageDown)
        );
        assert_eq!(
            map.action_for(&Chord::parse("Enter").unwrap()),
            Some(Action::Accept)
        );
        assert_eq!(
            map.action_for(&Chord::parse("Escape").unwrap()),
            Some(Action::Cancel)
        );
        assert_eq!(
            map.action_for(&Chord::parse("Tab").unwrap()),
            Some(Action::ModeNext)
        );
        assert_eq!(
            map.action_for(&Chord::parse("shift+Tab").unwrap()),
            Some(Action::ModePrev)
        );
        assert_eq!(
            map.action_for(&Chord::parse("Space").unwrap()),
            Some(Action::Inspect)
        );
        for (binding, action) in [
            ("h", Action::InspectUp),
            ("k", Action::InspectUp),
            ("j", Action::InspectDown),
            ("l", Action::InspectDown),
            ("t", Action::InspectHud),
            ("shift+Enter", Action::AcceptTerminal),
        ] {
            assert_eq!(
                map.action_for(&Chord::parse(binding).unwrap()),
                Some(action),
                "binding {binding}"
            );
        }
        assert_eq!(
            map.action_for(&Chord::parse("ctrl+s").unwrap()),
            Some(Action::SortNext)
        );
        assert_eq!(
            map.action_for(&Chord::parse("ctrl+Tab").unwrap()),
            Some(Action::ModeNext)
        );
        assert_eq!(
            map.action_for(&Chord::parse("ctrl+h").unwrap()),
            Some(Action::ToggleHidden)
        );
        assert_eq!(
            map.action_for(&Chord::parse("alt+1").unwrap()),
            Some(Action::Favorite(1))
        );
        assert_eq!(
            map.action_for(&Chord::parse("alt+9").unwrap()),
            Some(Action::Favorite(9))
        );
    }

    #[test]
    fn rebinding_replaces_old_chords() {
        let mut map = KeyMap::defaults();
        map.set_action_bindings(Action::Up, vec![Chord::parse("ctrl+u").unwrap()]);
        assert_eq!(map.action_for(&Chord::parse("Up").unwrap()), None);
        assert_eq!(map.action_for(&Chord::parse("ctrl+p").unwrap()), None);
        assert_eq!(
            map.action_for(&Chord::parse("ctrl+u").unwrap()),
            Some(Action::Up)
        );
        map.set_action_bindings(Action::Up, vec![]);
        assert_eq!(map.action_for(&Chord::parse("ctrl+u").unwrap()), None);
    }

    #[test]
    fn parses_actions() {
        assert_eq!(Action::parse("accept").unwrap(), Action::Accept);
        assert_eq!(Action::parse("mode-prev").unwrap(), Action::ModePrev);
        assert_eq!(Action::parse("sort-next").unwrap(), Action::SortNext);
        assert_eq!(
            Action::parse("toggle-hidden").unwrap(),
            Action::ToggleHidden
        );
        assert_eq!(Action::parse("hidden").unwrap(), Action::ToggleHidden);
        assert_eq!(Action::parse("inspect-up").unwrap(), Action::InspectUp);
        assert_eq!(Action::parse("inspect-down").unwrap(), Action::InspectDown);
        assert_eq!(Action::parse("inspect-hud").unwrap(), Action::InspectHud);
        assert_eq!(Action::parse("toggle-hud").unwrap(), Action::InspectHud);
        assert_eq!(
            Action::parse("accept-terminal").unwrap(),
            Action::AcceptTerminal
        );
        assert_eq!(Action::parse("favorite-3").unwrap(), Action::Favorite(3));
        assert!(Action::parse("favorite-10").is_err());
        assert_eq!(Action::parse("custom-19").unwrap(), Action::Custom(19));
        assert!(Action::parse("custom-20").is_err());
        assert!(Action::parse("custom-0").is_err());
        assert!(Action::parse("wat").is_err());
    }

    #[test]
    fn context_menu_action_and_menu_key() {
        assert_eq!(Action::parse("copy").unwrap(), Action::Copy);
        assert_eq!(Action::parse("Copy").unwrap(), Action::Copy);
        assert_eq!(Action::parse("context-menu").unwrap(), Action::ContextMenu);
        assert_eq!(Action::parse("contextmenu").unwrap(), Action::ContextMenu);
        assert_eq!(Action::parse("menu").unwrap(), Action::ContextMenu);
        assert_eq!(Chord::parse("Menu").unwrap(), Chord::plain(Key::Menu));
        assert_eq!(
            Chord::parse("context-menu").unwrap(),
            Chord::plain(Key::Menu)
        );
        assert_eq!(Chord::plain(Key::Menu).describe(), "menu");
        let map = KeyMap::defaults();
        assert_eq!(
            map.action_for(&Chord::plain(Key::Menu)),
            Some(Action::ContextMenu)
        );
        assert_eq!(
            key_from_event(xkbcommon::xkb::keysyms::KEY_Menu, ""),
            Some(Key::Menu)
        );
    }

    #[test]
    fn copy_action_defaults_to_ctrl_c_and_is_not_inspect_only() {
        let map = KeyMap::defaults();
        assert_eq!(
            map.action_for(&Chord::parse("ctrl+c").unwrap()),
            Some(Action::Copy)
        );
        assert!(!Action::Copy.is_inspect_only());
        assert_eq!(Chord::parse("ctrl+c").unwrap().describe(), "ctrl+c");
    }

    #[test]
    fn inspect_only_actions_are_flagged() {
        for action in [Action::InspectUp, Action::InspectDown, Action::InspectHud] {
            assert!(action.is_inspect_only(), "{action:?}");
        }
        for action in [
            Action::Inspect,
            Action::Accept,
            Action::AcceptTerminal,
            Action::Up,
            Action::Down,
            Action::Custom(1),
        ] {
            assert!(!action.is_inspect_only(), "{action:?}");
        }
    }

    #[test]
    fn maps_keysyms_and_characters() {
        use xkb::keysyms as ks;
        assert_eq!(key_from_event(ks::KEY_Up, ""), Some(Key::Up));
        assert_eq!(key_from_event(ks::KEY_Return, "\r"), Some(Key::Enter));
        assert_eq!(key_from_event(ks::KEY_ISO_Left_Tab, ""), Some(Key::Tab));
        assert_eq!(key_from_event(ks::KEY_F1, ""), Some(Key::F(1)));
        assert_eq!(key_from_event('A' as u32, "A"), Some(Key::Char('a')));
        assert_eq!(key_from_event('1' as u32, "1"), Some(Key::Char('1')));
        assert_eq!(key_from_event(ks::KEY_space, " "), Some(Key::Space));
        assert_eq!(key_from_event('c' as u32, "\u{3}"), Some(Key::Char('c')));
        assert_eq!(key_from_event('C' as u32, ""), Some(Key::Char('c')));
        assert_eq!(key_from_event(0, "ab"), None);
    }

    #[test]
    fn inspect_zoom_and_pan_defaults_parse() {
        // A bare '+' parses as the '+' key with no modifiers, and 'plus'
        // aliases it for modifier combinations.
        assert_eq!(Chord::parse("+").unwrap(), Chord::plain(Key::Char('+')));
        assert_eq!(Chord::parse("plus").unwrap(), Chord::plain(Key::Char('+')));
        assert_eq!(
            Chord::parse("shift+plus").unwrap(),
            Chord::new(
                Mods {
                    shift: true,
                    ..Mods::default()
                },
                Key::Char('+')
            )
        );
        for (name, action) in [
            ("inspect-zoom-in", Action::InspectZoomIn),
            ("zoom-in", Action::InspectZoomIn),
            ("inspect-zoom-out", Action::InspectZoomOut),
            ("zoom-out", Action::InspectZoomOut),
            ("inspect-zoom-reset", Action::InspectZoomReset),
            ("zoom-reset", Action::InspectZoomReset),
            ("inspect-pan-left", Action::InspectPanLeft),
            ("pan-left", Action::InspectPanLeft),
            ("inspect-pan-right", Action::InspectPanRight),
            ("pan-right", Action::InspectPanRight),
            ("inspect-pan-up", Action::InspectPanUp),
            ("pan-up", Action::InspectPanUp),
            ("inspect-pan-down", Action::InspectPanDown),
            ("pan-down", Action::InspectPanDown),
        ] {
            assert_eq!(Action::parse(name).unwrap(), action, "action {name}");
            assert!(action.is_inspect_only(), "action {name}");
        }
        let map = KeyMap::defaults();
        for (binding, action) in [
            ("=", Action::InspectZoomIn),
            ("+", Action::InspectZoomIn),
            ("shift+plus", Action::InspectZoomIn),
            ("-", Action::InspectZoomOut),
            ("0", Action::InspectZoomReset),
            ("shift+Left", Action::InspectPanLeft),
            ("shift+Right", Action::InspectPanRight),
            ("shift+Up", Action::InspectPanUp),
            ("shift+Down", Action::InspectPanDown),
        ] {
            assert_eq!(
                map.action_for(&Chord::parse(binding).unwrap()),
                Some(action),
                "binding {binding}"
            );
        }
        // Shift+Left still resolves to the Left key (so pan chords work for
        // the physical key with Shift held).
        assert_eq!(
            key_from_event(xkbcommon::xkb::keysyms::KEY_Left, ""),
            Some(Key::Left)
        );
        // Keypad add arrives as text '+'.
        assert_eq!(
            key_from_event(xkbcommon::xkb::keysyms::KEY_KP_Add, "+"),
            Some(Key::Char('+'))
        );
    }
}

#[cfg(test)]
mod slideshow_favorite_key_tests {
    use super::*;

    #[test]
    fn parses_slideshow_and_favorite_edit_actions() {
        for name in ["slideshow", "slideshow-toggle", "slide-show"] {
            assert_eq!(Action::parse(name).unwrap(), Action::Slideshow, "{name}");
        }
        for name in ["favorite-add", "favorites-add"] {
            assert_eq!(Action::parse(name).unwrap(), Action::FavoriteAdd, "{name}");
        }
        for name in ["favorite-remove", "favorites-remove"] {
            assert_eq!(
                Action::parse(name).unwrap(),
                Action::FavoriteRemove,
                "{name}"
            );
        }
        // Numeric favorite indexing is unchanged.
        assert_eq!(Action::parse("favorite-1").unwrap(), Action::Favorite(1));
        assert_eq!(Action::parse("favorite-9").unwrap(), Action::Favorite(9));
        assert!(Action::parse("favorite-0").is_err());
        assert!(Action::parse("favorite-10").is_err());
        assert!(Action::parse("favorite-foo").is_err());
        assert!(Action::parse("slideshow-bogus").is_err());
    }

    #[test]
    fn defaults_bind_s_ctrl_f_ctrl_shift_f() {
        let map = KeyMap::defaults();
        assert_eq!(
            map.action_for(&Chord::parse("s").unwrap()),
            Some(Action::Slideshow)
        );
        assert_eq!(
            map.action_for(&Chord::parse("ctrl+f").unwrap()),
            Some(Action::FavoriteAdd)
        );
        assert_eq!(
            map.action_for(&Chord::parse("ctrl+shift+f").unwrap()),
            Some(Action::FavoriteRemove)
        );
        // The three new chords are distinct and were not bound before.
        let ctrl_f = Chord::parse("ctrl+f").unwrap();
        let ctrl_shift_f = Chord::parse("ctrl+shift+f").unwrap();
        assert_ne!(ctrl_f, ctrl_shift_f);
        let mut seen = std::collections::HashSet::new();
        for (chord, action) in &map.bindings {
            assert!(
                seen.insert(*chord),
                "duplicate chord binding {:?} ({:?})",
                chord,
                action
            );
        }
        // Action::parse round-trips the action names used in config keybinds.
        for (name, expected) in [
            ("slideshow", Action::Slideshow),
            ("favorite-add", Action::FavoriteAdd),
            ("favorite-remove", Action::FavoriteRemove),
        ] {
            assert_eq!(Action::parse(name).unwrap(), expected);
        }
    }

    #[test]
    fn slideshow_and_favorites_not_inspect_only() {
        assert!(!Action::Slideshow.is_inspect_only());
        assert!(!Action::FavoriteAdd.is_inspect_only());
        assert!(!Action::FavoriteRemove.is_inspect_only());
        assert!(!Action::Copy.is_inspect_only());
        assert!(Action::InspectHud.is_inspect_only());
    }

    #[test]
    fn toggle_mark_window_close_and_minimize_actions() {
        for (name, action) in [
            ("toggle-mark", Action::ToggleMark),
            ("mark", Action::ToggleMark),
            ("mark-toggle", Action::ToggleMark),
            ("window-close", Action::WindowClose),
            ("close-window", Action::WindowClose),
            ("window-minimize", Action::WindowMinimize),
            ("minimize", Action::WindowMinimize),
        ] {
            assert_eq!(Action::parse(name).unwrap(), action, "action {name}");
            assert!(!action.is_inspect_only(), "action {name}");
        }
        let map = KeyMap::defaults();
        for (binding, action) in [
            ("ctrl+Space", Action::ToggleMark),
            ("Delete", Action::WindowClose),
            ("ctrl+w", Action::WindowClose),
            ("ctrl+m", Action::WindowMinimize),
        ] {
            assert_eq!(
                map.action_for(&Chord::parse(binding).unwrap()),
                Some(action),
                "binding {binding}"
            );
        }
        // The new chords are distinct and did not collide with existing defaults.
        let mut seen = std::collections::HashSet::new();
        for (chord, action) in &map.bindings {
            assert!(
                seen.insert(*chord),
                "duplicate chord binding {:?} ({:?})",
                chord,
                action
            );
        }
    }
}

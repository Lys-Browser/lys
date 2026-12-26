//! Keyboard shortcuts of the app, which the user can change.
use crate::{
    app::{Action, Tool},
    engine::Shared,
    keys::*,
};
use std::{
    collections::{BTreeMap, HashMap},
    sync::LazyLock,
};

/// Shortcuts that the user chose, by command. An empty one switches the command off.
pub type Changes = BTreeMap<String, String>;

pub struct Command {
    /// Also the name of its text.
    pub name: &'static str,
    /// Title it is listed under in the settings.
    pub group: &'static str,
    /// Separated by spaces. Only the first one is shown.
    keys: &'static str,
    pub action: Action,
}
const fn command(name: &'static str, group: &'static str, keys: &'static str, action: Action) -> Command {
    Command { name, group, keys, action }
}
pub const COMMANDS: [Command; 37] = [
    command("new_tab", "tabs", "Ctrl+T", Action::NewTab),
    command("new_window", "tabs", "Ctrl+N", Action::NewWindow),
    command("new_private_window", "tabs", "Ctrl+Shift+N", Action::NewPrivateWindow),
    command("close_tab", "tabs", "Ctrl+W", Action::CloseActive),
    command("reopen_closed", "tabs", "Ctrl+Shift+T", Action::ReopenClosed),
    command("next_tab", "tabs", "Ctrl+Tab", Action::Cycle(1)),
    command("previous_tab", "tabs", "Ctrl+Shift+Tab", Action::Cycle(-1)),
    command("move_tab_up", "tabs", "Ctrl+Shift+PageUp", Action::MoveActive(-1)),
    command("move_tab_down", "tabs", "Ctrl+Shift+PageDown", Action::MoveActive(1)),
    command("split_new", "tabs", "Ctrl+Shift+E", Action::SplitNew),
    command("next_space", "spaces", "Ctrl+Alt+PageDown", Action::CycleSpace(1)),
    command("previous_space", "spaces", "Ctrl+Alt+PageUp", Action::CycleSpace(-1)),
    command("new_space", "spaces", "", Action::NewSpace),
    command("go_to_address", "navigation", "Ctrl+L Ctrl+K Alt+D", Action::FocusAddress),
    command("home_page", "navigation", "Alt+Home", Action::Home),
    command("full_screen", "navigation", "F11", Action::FullScreen),
    command("next_part", "navigation", "F6", Action::FocusPart(1)),
    command("previous_part", "navigation", "Shift+F6", Action::FocusPart(-1)),
    command("find", "page_tools", "Ctrl+F", Action::Find),
    command("find_next", "page_tools", "F3 Ctrl+G", Action::FindStep(true)),
    command("find_previous", "page_tools", "Shift+F3 Ctrl+Shift+G", Action::FindStep(false)),
    command("reader", "page_tools", "F9", Action::Tool(Tool::Reader)),
    command("read_aloud", "page_tools", "Ctrl+Shift+U", Action::Tool(Tool::Speak)),
    command("float_video", "page_tools", "", Action::Tool(Tool::Float)),
    command("shoot_area", "page_tools", "Ctrl+Shift+S", Action::Tool(Tool::ShootArea)),
    command("add_favorite", "menu", "Ctrl+D", Action::ToggleFavorite),
    command("favorite_all_tabs", "menu", "Ctrl+Shift+D", Action::FavoriteAllTabs),
    command("reading", "menu", "Ctrl+Shift+O", Action::OpenReading),
    command("favorites_bar", "menu", "Ctrl+Shift+B", Action::ToggleFavoritesBar),
    command("history", "menu", "Ctrl+H", Action::OpenHistory),
    command("downloads", "menu", "Ctrl+J", Action::OpenDownloads),
    command("task_manager", "menu", "Shift+Esc", Action::OpenTasks),
    command("library", "menu", "Ctrl+Shift+H", Action::OpenLibrary),
    command("toggle_sidebar", "menu", "Ctrl+B", Action::ToggleSidebar),
    command("toggle_compact", "menu", "Ctrl+Alt+C", Action::ToggleCompact),
    command("play_pause", "menu", "", Action::Player(crate::app::PlayerKey::Toggle)),
    command("settings", "menu", "Ctrl+,", Action::OpenSettings),
];

/// What the engine or the pages do with these.
const OF_PAGES: [&str; 15] = [
    "Ctrl+A", "Ctrl+C", "Ctrl+P", "Ctrl+R", "Ctrl+S", "Ctrl+U", "Ctrl+V", "Ctrl+X", "Ctrl+Y", "Ctrl+Z", "Ctrl+0",
    "Ctrl++", "Ctrl+-", "F5", "F12",
];

static KEYS: LazyLock<Shared<HashMap<String, Action>>> = LazyLock::new(Shared::default);
static CHANGES: LazyLock<Shared<Changes>> = LazyLock::new(Shared::default);
/// The settings page waits for a new shortcut, so keys must reach it.
pub static RECORDING: Shared<bool> = Shared::new(false);

/// Follows the settings.
pub fn apply(changes: &Changes) {
    let of = |c: &'static Command| all_keys(c, changes).into_iter().map(move |k| (k, c.action));
    KEYS.set(COMMANDS_REF.iter().flat_map(of).collect());
    CHANGES.set(changes.clone());
}
static COMMANDS_REF: &[Command] = &COMMANDS;

fn all_keys(c: &Command, changes: &Changes) -> Vec<String> {
    let keys = changes.get(c.name).map_or(c.keys, |k| k.as_str());
    keys.split(' ').filter(|k| !k.is_empty()).map(String::from).collect()
}
/// Shortcut shown for a command, empty when it has none.
pub fn shown(c: &Command, changes: &Changes) -> String {
    all_keys(c, changes).into_iter().next().unwrap_or_default()
}
/// The same for the menus.
pub fn of(name: &str) -> String {
    let c = COMMANDS_REF.iter().find(|c| c.name == name);
    c.map_or(String::new(), |c| CHANGES.with_borrow(|v| shown(c, v)))
}

#[derive(PartialEq, Debug)]
pub enum Conflict {
    None,
    /// Name of the other command.
    Command(&'static str),
    Page,
}
pub fn conflict(name: &str, keys: &str, changes: &Changes) -> Conflict {
    let other = COMMANDS_REF.iter().find(|c| c.name != name && all_keys(c, changes).iter().any(|k| k == keys));
    if let Some(c) = other {
        Conflict::Command(c.name)
    } else if keys.strip_prefix("Ctrl+").is_some_and(|k| k.len() == 1 && ("1"..="9").contains(&k)) {
        Conflict::Command("tab_by_number")
    } else if OF_PAGES.contains(&keys) {
        Conflict::Page
    } else {
        Conflict::None
    }
}
/// Gives a shortcut to a command, or its usual one with `None`. The command that had it goes without.
pub fn set(name: &str, keys: Option<String>, changes: &mut Changes) {
    let Some(command) = COMMANDS_REF.iter().find(|c| c.name == name) else { return };
    match keys {
        Some(k) => changes.insert(name.into(), k),
        None => changes.remove(name),
    };
    for k in all_keys(command, changes) {
        for c in COMMANDS_REF.iter().filter(|c| c.name != name) {
            let mut left = all_keys(c, changes);
            let before = left.len();
            left.retain(|x| *x != k);
            if left.len() < before {
                changes.insert(c.name.into(), left.join(" "));
            }
        }
    }
}

/// Writes a shortcut down. `None` for the keys that cannot be one.
pub fn write(ctrl: bool, alt: bool, shift: bool, key: u32) -> Option<String> {
    let k = KeyCode(u16::try_from(key).ok()?);
    let name = match k {
        VK_TAB => "Tab".into(),
        VK_ESCAPE => "Esc".into(),
        VK_SPACE => "Space".into(),
        VK_PRIOR => "PageUp".into(),
        VK_NEXT => "PageDown".into(),
        VK_HOME => "Home".into(),
        VK_END => "End".into(),
        VK_LEFT => "Left".into(),
        VK_RIGHT => "Right".into(),
        VK_UP => "Up".into(),
        VK_DOWN => "Down".into(),
        VK_INSERT => "Insert".into(),
        VK_DELETE => "Delete".into(),
        VK_OEM_COMMA => ",".into(),
        VK_OEM_PERIOD => ".".into(),
        VK_OEM_PLUS => "+".into(),
        VK_OEM_MINUS => "-".into(),
        _ if (VK_F1.0..=VK_F24.0).contains(&k.0) => format!("F{}", k.0 - VK_F1.0 + 1),
        _ => char::from_u32(key).filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit())?.to_string(),
    };
    let held = [(ctrl, "Ctrl+"), (alt, "Alt+"), (shift, "Shift+")];
    let held: String = held.into_iter().filter(|x| x.0).map(|x| x.1).collect();
    Some(held + &name)
}
/// Whether a shortcut does not get in the way of typing.
pub fn is_usable(keys: &str) -> bool {
    let key = keys.trim_start_matches("Shift+");
    let is_function = key.len() > 1 && key.starts_with('F') && key[1..].parse::<u32>().is_ok();
    keys.starts_with("Ctrl+") || keys.starts_with("Alt+") || is_function || keys == "Shift+Esc"
}

/// Command of a key that was just pressed.
pub fn pressed(ctrl: bool, alt: bool, shift: bool, key: u32) -> Option<Action> {
    if RECORDING.get() {
        return None;
    }
    let keys = write(ctrl, alt, shift, key)?;
    if let Some(a) = KEYS.with_borrow(|v| v.get(&keys).copied()) {
        return Some(a);
    }
    match keys.strip_prefix("Ctrl+")?.as_bytes() {
        [n @ b'1'..=b'9'] => Some(Action::SelectNth((n - b'1') as usize)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_shortcuts_do_not_overlap() {
        let none = Changes::new();
        for c in &COMMANDS {
            for k in all_keys(c, &none) {
                assert_eq!(conflict(c.name, &k, &none), Conflict::None, "{k}");
                assert!(is_usable(&k), "{k}");
            }
        }
    }
    #[test]
    fn a_shortcut_has_one_command() {
        let mut v = Changes::new();
        assert_eq!(conflict("history", "Ctrl+K", &v), Conflict::Command("go_to_address"));
        assert_eq!(conflict("history", "Ctrl+3", &v), Conflict::Command("tab_by_number"));
        assert_eq!(conflict("history", "Ctrl+P", &v), Conflict::Page);
        set("history", Some("Ctrl+T".into()), &mut v);
        assert_eq!((v["history"].as_str(), v["new_tab"].as_str()), ("Ctrl+T", ""));
        // The usual shortcut comes back to its command.
        set("new_tab", None, &mut v);
        assert_eq!((v.get("new_tab"), v["history"].as_str()), (None, ""));
        // Losing one shortcut leaves the others.
        set("history", Some("Ctrl+L".into()), &mut v);
        assert_eq!(v["go_to_address"], "Ctrl+K Alt+D");
    }
    #[test]
    fn writes_shortcuts() {
        assert_eq!(write(true, false, true, 'N' as u32).as_deref(), Some("Ctrl+Shift+N"));
        assert_eq!(write(false, false, false, 0x7a).as_deref(), Some("F11"));
        assert_eq!(write(true, false, false, 0x10), None);
        assert!(!is_usable("Shift+A") && !is_usable("F") && is_usable("Shift+F6"));
    }
}

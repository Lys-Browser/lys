//! Describes the interface to Orca and other screen readers. Chromium describes the pages itself.
use crate::{
    app::{App, GROUPS, Node, Role, Zone},
    draw::R,
    i18n::{self, t},
    window,
    x11::{self, Handle},
};
use accesskit::{
    Action, ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler, Live, Node as Element, NodeId, Rect,
    Role as Kind, Toggled, TreeId, TreeInfo, TreeUpdate,
};
use accesskit_unix::Adapter;
use std::{cell::RefCell, collections::HashMap, sync::Mutex};

const ROOT: NodeId = NodeId(0);
/// What is read aloud while the keyboard stays in the text field or in the page.
const SPOKEN: NodeId = NodeId(1);
const FIELD: NodeId = NodeId(2);
/// First of the groups, then of the windows over the main one.
const FIRST_GROUP: u64 = 10;
const FIRST_WINDOW: u64 = 20;

enum News {
    /// A screen reader wants the whole tree.
    Started(Handle),
    Asked(Handle, NodeId, Action),
}
static NEWS: Mutex<Vec<News>> = Mutex::new(vec![]);
fn tell(n: News) {
    if let Ok(mut v) = NEWS.lock() {
        v.push(n);
    }
    window::wake_ui();
}

/// Called from the thread of the adapter.
struct Listener(Handle);
impl ActivationHandler for Listener {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        tell(News::Started(self.0));
        None
    }
}
impl ActionHandler for Listener {
    fn do_action(&mut self, r: ActionRequest) {
        tell(News::Asked(self.0, r.target_node, r.action));
    }
}
impl DeactivationHandler for Listener {
    fn deactivate_accessibility(&mut self) {}
}

struct Known {
    adapter: Adapter,
    /// The elements by number, with their window.
    zones: HashMap<NodeId, (Handle, Zone)>,
}
thread_local!(static WINDOWS: RefCell<HashMap<Handle, Known>> = RefCell::default());

/// Number of an element, which stays the same while it moves.
fn number(part: u64, z: Zone) -> NodeId {
    let (kind, n) = z.key();
    NodeId((part + 1) << 60 | (kind as u64 & 0xfff) << 48 | n as u64 & 0xffff_ffff_ffff)
}
fn element(a: &App, n: &Node, part: Handle, origin: (i32, i32)) -> Element {
    let mut e = Element::new(match n.role {
        Role::Button | Role::Switch(_) => Kind::Button,
        Role::Tab => Kind::Tab,
        Role::Edit => Kind::TextInput,
        Role::Text => Kind::Label,
        Role::MenuItem => Kind::MenuItem,
        Role::ListItem => Kind::ListItem,
        Role::Folder(_) => Kind::TreeItem,
        Role::Splitter => Kind::Splitter,
    });
    e.set_label(n.name.as_str());
    if let Some(area) = bounds(a, &n.area, part, origin) {
        e.set_bounds(area);
    }
    match n.role {
        Role::Tab => e.set_selected(a.is_selected(n.zone)),
        Role::Switch(on) => e.set_toggled(if on { Toggled::True } else { Toggled::False }),
        Role::Folder(open) => e.set_expanded(open),
        _ => {}
    }
    match n.role {
        Role::Text => {}
        Role::Splitter => e.add_action(Action::Focus),
        Role::Folder(open) => {
            e.add_action(if open { Action::Collapse } else { Action::Expand });
            e.add_action(Action::Click);
            e.add_action(Action::Focus);
        }
        _ => {
            e.add_action(Action::Click);
            e.add_action(Action::Focus);
        }
    }
    e
}
/// Place in the main window, in pixels. Rows that the list has scrolled away have none.
fn bounds(a: &App, r: &R, part: Handle, origin: (i32, i32)) -> Option<Rect> {
    let k = a.dpi / 96.0;
    // Mirrored, the end of the element is on its left.
    let edge = if i18n::is_rtl() { r.right } else { r.left };
    let (x, y) = x11::origin(part);
    let left = (window::turned(part, (edge * k) as i32) + x - origin.0) as f64;
    let top = (y - origin.1) as f64 + (r.top * k) as f64;
    let (width, height) = (((r.right - r.left) * k) as f64, ((r.bottom - r.top) * k) as f64);
    (width > 0.0).then(|| Rect { x0: left, y0: top, x1: left + width, y1: top + height })
}
fn describe(a: &mut App, zones: &mut HashMap<NodeId, (Handle, Zone)>) -> TreeUpdate {
    zones.clear();
    let origin = x11::origin(a.hwnd);
    let mut nodes: Vec<(NodeId, Element)> = vec![];
    let (mut children, mut focus, mut spoken) = (vec![], ROOT, String::new());
    let over = [
        (a.glance_hwnd, Kind::Pane, "page_controls"),
        (a.bar_hwnd, Kind::Pane, "address"),
        (a.popover_hwnd, Kind::Menu, "menu"),
    ];
    let main = a.nodes(a.hwnd);
    for (g, name) in GROUPS.iter().enumerate() {
        let of: Vec<_> = main.iter().filter(|n| n.group == g).collect();
        if of.is_empty() {
            continue;
        }
        let mut e = Element::new(if g == 0 { Kind::TabList } else { Kind::Toolbar });
        e.set_label(t(name));
        e.set_children(of.iter().map(|n| number(0, n.zone)).collect::<Vec<_>>());
        children.push(NodeId(FIRST_GROUP + g as u64));
        nodes.push((NodeId(FIRST_GROUP + g as u64), e));
    }
    for n in &main {
        let id = number(0, n.zone);
        zones.insert(id, (a.hwnd, n.zone));
        nodes.push((id, element(a, n, a.hwnd, origin)));
        if n.focused {
            focus = id;
        }
    }
    for (i, (h, kind, name)) in over.into_iter().enumerate() {
        if !x11::is_shown(h) {
            continue;
        }
        let (part, id) = (i as u64 + 1, NodeId(FIRST_WINDOW + i as u64));
        let mut list = vec![];
        if h == a.bar_hwnd {
            let mut e = Element::new(Kind::TextInput);
            e.set_label(a.placeholder());
            e.set_value(window::text(a.edit));
            nodes.push((FIELD, e));
            list.push(FIELD);
            focus = FIELD;
        }
        for n in a.nodes(h) {
            let id = number(part, n.zone);
            zones.insert(id, (h, n.zone));
            nodes.push((id, element(a, &n, h, origin)));
            list.push(id);
            if n.focused && (h == a.bar_hwnd || h == a.popover_hwnd && a.is_choosing_recent()) {
                spoken = n.name;
            } else if n.focused {
                focus = id;
            }
        }
        let mut e = Element::new(kind);
        e.set_label(t(name));
        e.set_children(list);
        nodes.push((id, e));
        children.push(id);
    }
    let mut e = Element::new(Kind::Label);
    e.set_live(Live::Assertive);
    e.set_label(spoken);
    nodes.push((SPOKEN, e));
    children.push(SPOKEN);
    let mut e = Element::new(Kind::Window);
    e.set_label(window::APP_NAME);
    e.set_children(children);
    nodes.push((ROOT, e));
    TreeUpdate { nodes, tree: Some(TreeInfo::new(ROOT)), tree_id: TreeId::ROOT, focus }
}

/// The window now shows something else. No `App` may be borrowed.
pub fn changed(h: Handle) {
    WINDOWS.with_borrow_mut(|v| {
        let known = v.entry(h).or_insert_with(|| Known {
            adapter: Adapter::new(Listener(h), Listener(h), Listener(h)),
            zones: HashMap::new(),
        });
        let zones = &mut known.zones;
        known.adapter.update_if_active(|| {
            window::with_app(h, |a| describe(a, zones)).unwrap_or_else(|| {
                let nodes = vec![(ROOT, Element::new(Kind::Window))];
                TreeUpdate { nodes, tree: Some(TreeInfo::new(ROOT)), tree_id: TreeId::ROOT, focus: ROOT }
            })
        });
    });
}
/// Says where the keyboard is now.
pub fn announce(h: Handle) {
    changed(x11::top(h));
}
/// The interface of this window has the keyboard, or lost it.
pub fn focused(h: Handle, on: bool) {
    WINDOWS.with_borrow_mut(|v| {
        if let Some(known) = v.get_mut(&h) {
            let ((x, y), (width, height)) = (x11::origin(h), x11::size(h));
            let (x, y) = (x as f64, y as f64);
            let area = Rect { x0: x, y0: y, x1: x + width as f64, y1: y + height as f64 };
            known.adapter.set_root_window_bounds(area, area);
            known.adapter.update_window_focus_state(on);
        }
    });
}
pub fn forget(h: Handle) {
    WINDOWS.with_borrow_mut(|v| v.remove(&h));
}
/// Does what screen readers have asked. No `App` may be borrowed.
pub fn settle() {
    let news = NEWS.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default();
    for n in news {
        match n {
            News::Started(h) => {
                changed(h);
            }
            News::Asked(main, id, action) => {
                let place = WINDOWS.with_borrow(|v| v.get(&main)?.zones.get(&id).copied());
                let Some((h, z)) = place else { continue };
                match action {
                    Action::Click | Action::Expand | Action::Collapse => window::press(h, z),
                    Action::Focus if h == main => drop(window::with_app(h, |a| a.focus_zone(z))),
                    _ => {}
                }
            }
        }
    }
}

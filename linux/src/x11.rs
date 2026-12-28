//! The X11 side: windows, focus, cursors, the clipboard and the keyboard. Everything here belongs to the
//! thread of the interface, except the connection.
use cairo::ImageSurface;
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    error::Error,
    ffi::OsStr,
    sync::{
        OnceLock,
        atomic::{AtomicU32, Ordering},
    },
    thread::LocalKey,
    time::{Duration, Instant},
};
use x11rb::{
    COPY_FROM_PARENT, CURRENT_TIME, NONE,
    connection::{Connection, RequestConnection},
    cursor, properties,
    protocol::{
        Event,
        randr::ConnectionExt as _,
        shape::{ConnectionExt as _, SK, SO},
        xkb::{self as server, ConnectionExt as _},
        xproto::*,
    },
    resource_manager,
    wrapper::ConnectionExt as _,
    xcb_ffi::XCBConnection,
};
use xkbcommon::xkb;

pub type Outcome<T = ()> = Result<T, Box<dyn Error>>;

/// A window of Lys, or zero.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Handle(pub u32);

/// Rectangle in pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}
impl Rect {
    pub fn moved(self, x: i32, y: i32) -> Self {
        Rect { left: self.left + x, top: self.top + y, right: self.right + x, bottom: self.bottom + y }
    }
}
/// The part of these rectangles that is inside of another one.
pub fn common(shape: &[Rect], inside: Rect) -> Vec<Rect> {
    let cut = |a: &Rect| Rect {
        left: a.left.max(inside.left),
        top: a.top.max(inside.top),
        right: a.right.min(inside.right),
        bottom: a.bottom.min(inside.bottom),
    };
    shape.iter().map(cut).filter(|a| a.right > a.left && a.bottom > a.top).collect()
}
/// A rectangle with round corners, row by row where it is round.
pub fn rounded(w: i32, h: i32, radius: i32) -> Vec<Rect> {
    let radius = radius.min(w / 2).min(h / 2).max(0);
    let mut v = vec![Rect { left: 0, top: radius, right: w, bottom: h - radius }];
    for y in 0..radius {
        let d = radius as f32 - y as f32 - 0.5;
        let x = (radius as f32 - ((radius * radius) as f32 - d * d).max(0.0).sqrt()).round() as i32;
        v.push(Rect { left: x, top: y, right: w - x, bottom: y + 1 });
        v.push(Rect { left: x, top: h - y - 1, right: w - x, bottom: h - y });
    }
    v
}

x11rb::atom_manager! {
    pub Atoms: AtomsCookie {
        WM_PROTOCOLS, WM_DELETE_WINDOW, WM_CHANGE_STATE, UTF8_STRING, CLIPBOARD, TARGETS, LYS_PASTE,
        PNG: b"image/png",
        SECRET: b"x-kde-passwordManagerHint",
        _NET_ACTIVE_WINDOW, _NET_WM_NAME, _NET_WM_ICON, _NET_WM_PID, _NET_WM_STATE, _NET_WM_STATE_HIDDEN, _NET_WM_STATE_MAXIMIZED_VERT,
        _NET_WM_STATE_MAXIMIZED_HORZ, _NET_WM_STATE_FULLSCREEN, _NET_WM_MOVERESIZE, _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_POPUP_MENU, _NET_WM_CM_S0, _MOTIF_WM_HINTS, _GTK_SHOW_WINDOW_MENU,
        _KDE_NET_WM_BLUR_BEHIND_REGION,
    }
}

pub struct Server {
    pub c: XCBConnection,
    pub root: Window,
    pub atoms: Atoms,
    /// Colors with an opacity, when a compositor shows them.
    see_through: Option<(Visualid, Colormap)>,
    plain: (Visualid, Colormap),
    cursors: cursor::Handle,
    number: usize,
}
static SERVER: OnceLock<Server> = OnceLock::new();
pub fn server() -> &'static Server {
    SERVER.get().expect("no screen")
}

/// Edges that resize a window, in the order of `_NET_WM_MOVERESIZE`.
const EDGES: [&str; 8] =
    ["nw-resize", "n-resize", "ne-resize", "e-resize", "se-resize", "s-resize", "sw-resize", "w-resize"];
const MOVE: u32 = 8;

#[derive(Default)]
struct Win {
    parent: Handle,
    gc: Gcontext,
    /// In the parent, or on the screen.
    place: Rect,
    /// Outside of full screen and of the maximized state.
    normal: Rect,
    shown: bool,
    see_through: bool,
    corner: Option<f64>,
    /// Must be painted again, and whether the window lost what it showed.
    dirty: bool,
    damaged: bool,
    /// Only for the main windows.
    edges: Vec<Window>,
    keys: Window,
    /// Holds a page of Chromium.
    page: bool,
    icon: bool,
    maximized: bool,
    full: bool,
    cursor: &'static str,
}
#[derive(Default)]
struct Copied {
    text: String,
    picture: Vec<u8>,
    secret: bool,
}
thread_local! {
    static WINDOWS: RefCell<HashMap<Handle, Win>> = RefCell::default();
    static CURSORS: RefCell<HashMap<&'static str, Cursor>> = RefCell::default();
    static COPIED: RefCell<Copied> = RefCell::default();
    /// Last text selected with the mouse or the keyboard, for the middle button.
    static SELECTED: RefCell<Copied> = RefCell::default();
    /// Events that were read while waiting for another one.
    static LATER: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
}
/// The bits of the scale, which Chromium reads from its thread.
static SCALE: AtomicU32 = AtomicU32::new(0x3f80_0000);

pub fn connect() -> Outcome {
    let (c, number) = XCBConnection::connect(None)?;
    let screen = c.setup().roots[number].clone();
    let root = screen.root;
    if screen.root_depth != 24 {
        return Err("this screen does not use 24 bit colors".into());
    }
    let atoms = Atoms::new(&c)?.reply()?;
    let resources = resource_manager::new_from_default(&c)?;
    let cursors = cursor::Handle::new(&c, number, &resources)?.reply()?;
    let composited = c.get_selection_owner(atoms._NET_WM_CM_S0)?.reply()?.owner != NONE;
    let deep = screen.allowed_depths.iter().find(|d| d.depth == 32);
    let deep =
        deep.and_then(|d| d.visuals.iter().find(|v| v.class == VisualClass::TRUE_COLOR && v.red_mask == 0xff0000));
    let see_through = match deep.filter(|_| composited) {
        Some(v) => {
            let map = c.generate_id()?;
            c.create_colormap(ColormapAlloc::NONE, map, root, v.visual_id)?;
            Some((v.visual_id, map))
        }
        None => None,
    };
    let news = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
    c.change_window_attributes(root, &news)?;
    let plain = (screen.root_visual, screen.default_colormap);
    let _ = SERVER.set(Server { c, root, atoms, see_through, plain, cursors, number });
    read_scale();
    Ok(())
}
/// Reads the resolution that the desktop asks for. Returns whether it changed.
pub fn read_scale() -> bool {
    let s = server();
    let dpi = resource_manager::new_from_default(&s.c).ok().and_then(|r| r.get_value("Xft.dpi", "").ok().flatten());
    let scale = (dpi.unwrap_or(96.0_f32) / 96.0).clamp(1.0, 4.0);
    SCALE.swap(scale.to_bits(), Ordering::Relaxed) != scale.to_bits()
}
pub fn scale() -> f32 {
    f32::from_bits(SCALE.load(Ordering::Relaxed))
}
fn with<T>(h: Handle, f: impl FnOnce(&mut Win) -> T) -> Option<T> {
    WINDOWS.with_borrow_mut(|v| v.get_mut(&h).map(f))
}
pub fn exists(h: Handle) -> bool {
    WINDOWS.with_borrow(|v| v.contains_key(&h))
}
pub fn parent(h: Handle) -> Handle {
    with(h, |w| w.parent).unwrap_or_default()
}
fn size_of(a: Rect) -> (u16, u16) {
    ((a.right - a.left).clamp(1, 32000) as u16, (a.bottom - a.top).clamp(1, 32000) as u16)
}

/// Makes a window that is not on screen yet. `inner` ones are parts of their parent, the others lie over it.
fn create(owner: Handle, inner: bool, a: Rect, see_through: bool, mask: EventMask) -> Outcome<Handle> {
    let s = server();
    let (id, gc) = (s.c.generate_id()?, s.c.generate_id()?);
    let deep = s.see_through.filter(|_| see_through);
    let (visual, map) = deep.unwrap_or(s.plain);
    let depth = if deep.is_some() { 32 } else { 24 };
    let aux = CreateWindowAux::new()
        .bit_gravity(Gravity::NORTH_WEST)
        .border_pixel(0)
        .colormap(map)
        .event_mask(mask)
        .override_redirect((!inner && owner != Handle::default()) as u32);
    let (w, h) = size_of(a);
    let above = if inner { owner.0 } else { s.root };
    let class = WindowClass::INPUT_OUTPUT;
    s.c.create_window(depth, id, above, a.left as i16, a.top as i16, w, h, 0, class, visual, &aux)?;
    s.c.create_gc(gc, id, &CreateGCAux::new().graphics_exposures(0))?;
    let win = Win { parent: owner, gc, place: a, normal: a, see_through: deep.is_some(), ..Default::default() };
    WINDOWS.with_borrow_mut(|v| v.insert(Handle(id), win));
    Ok(Handle(id))
}
/// What a window with an interface of its own listens to.
fn interface() -> EventMask {
    EventMask::EXPOSURE
        | EventMask::BUTTON_PRESS
        | EventMask::BUTTON_RELEASE
        | EventMask::POINTER_MOTION
        | EventMask::ENTER_WINDOW
        | EventMask::LEAVE_WINDOW
}
/// A window of the desktop. Without a place, the desktop chooses one.
pub fn main_window(at: Option<[i32; 4]>, usual: (i32, i32), least: (i32, i32), class: &str) -> Outcome<Handle> {
    let s = server();
    let [x, y, w, h] = at.unwrap_or([0, 0, usual.0, usual.1]);
    let mask = interface() | EventMask::STRUCTURE_NOTIFY | EventMask::PROPERTY_CHANGE | EventMask::FOCUS_CHANGE;
    let id = create(Handle::default(), false, Rect { left: x, top: y, right: x + w, bottom: y + h }, true, mask)?;
    let (c, a, set) = (&s.c, &s.atoms, PropMode::REPLACE);
    c.change_property32(set, id.0, a.WM_PROTOCOLS, AtomEnum::ATOM, &[a.WM_DELETE_WINDOW])?;
    c.change_property32(set, id.0, a._NET_WM_PID, AtomEnum::CARDINAL, &[std::process::id()])?;
    let name = format!("{class}\0{class}\0");
    c.change_property8(set, id.0, AtomEnum::WM_CLASS, AtomEnum::STRING, name.as_bytes())?;
    // Lys draws its own title bar.
    c.change_property32(set, id.0, a._MOTIF_WM_HINTS, a._MOTIF_WM_HINTS, &[2, 0, 0, 0, 0])?;
    let mut hints = properties::WmHints::new();
    hints.input = Some(true);
    hints.set(c, id.0)?;
    let mut limits = properties::WmSizeHints::new();
    limits.min_size = Some(least);
    if at.is_some() {
        limits.position = Some((properties::WmSizeHintsSpecification::UserSpecified, x, y));
    }
    limits.set_normal_hints(c, id.0)?;
    let mut edges = vec![];
    for name in EDGES {
        let e = c.generate_id()?;
        let aux = CreateWindowAux::new().event_mask(EventMask::BUTTON_PRESS).cursor(pointer(name));
        c.create_window(0, e, id.0, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, COPY_FROM_PARENT, &aux)?;
        edges.push(e);
    }
    // Gets the keys of the interface. X sends those of the main window to whatever is under the pointer.
    let keys = c.generate_id()?;
    let aux = CreateWindowAux::new().event_mask(EventMask::KEY_PRESS | EventMask::KEY_RELEASE);
    c.create_window(0, keys, id.0, -9, -9, 1, 1, 0, WindowClass::INPUT_ONLY, COPY_FROM_PARENT, &aux)?;
    c.map_window(keys)?;
    with(id, |w| (w.edges, w.keys) = (edges, keys));
    place_edges(id);
    Ok(id)
}
/// A part of a window that holds pages.
pub fn child(parent: Handle, listens: bool) -> Outcome<Handle> {
    let s = server();
    let mask = if listens { interface() } else { EventMask::NO_EVENT };
    let id = create(parent, true, Rect { right: 1, bottom: 1, ..Default::default() }, false, mask)?;
    let keep = EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION;
    s.c.change_window_attributes(id.0, &ChangeWindowAttributesAux::new().do_not_propogate_mask(keep))?;
    raise_edges(parent);
    Ok(id)
}
/// A window over the others, without a frame. The mouse can go through it.
pub fn popup(owner: Handle, solid: bool) -> Outcome<Handle> {
    let s = server();
    let mask = if solid { interface() } else { EventMask::EXPOSURE };
    let id = create(owner, false, Rect { right: 1, bottom: 1, ..Default::default() }, true, mask)?;
    let (kind, menu) = (s.atoms._NET_WM_WINDOW_TYPE, s.atoms._NET_WM_WINDOW_TYPE_POPUP_MENU);
    s.c.change_property32(PropMode::REPLACE, id.0, kind, AtomEnum::ATOM, &[menu])?;
    s.c.change_property32(PropMode::REPLACE, id.0, AtomEnum::WM_TRANSIENT_FOR, AtomEnum::WINDOW, &[owner.0])?;
    if !solid {
        s.c.shape_rectangles(SO::SET, SK::INPUT, ClipOrdering::UNSORTED, id.0, 0, 0, &[])?;
    }
    with(id, |w| w.corner = Some(8.0 * scale() as f64));
    Ok(id)
}
/// Makes the window of a page.
pub fn page(parent: Handle) -> Outcome<Handle> {
    let s = server();
    let id = create(parent, true, Rect { right: 1, bottom: 1, ..Default::default() }, false, EventMask::NO_EVENT)?;
    // A click gives the keyboard to the page. It waits until `let_click` lets it through.
    for button in [ButtonIndex::M1, ButtonIndex::M2, ButtonIndex::M3] {
        let (held, free, press) = (GrabMode::SYNC, GrabMode::ASYNC, EventMask::BUTTON_PRESS);
        s.c.grab_button(false, id.0, press, held, free, NONE, NONE, button, ModMask::ANY)?;
    }
    with(id, |w| w.page = true);
    raise_edges(top(parent));
    // Chromium uses another connection, so the window has to exist before it looks for it.
    s.c.sync()?;
    Ok(id)
}
pub fn destroy(h: Handle) {
    let s = server();
    let inside: Vec<_> = WINDOWS.with_borrow(|v| v.iter().filter(|w| w.1.parent == h).map(|w| *w.0).collect());
    inside.into_iter().for_each(destroy);
    if let Some(w) = WINDOWS.with_borrow_mut(|v| v.remove(&h)) {
        let _ = s.c.free_gc(w.gc);
        let _ = s.c.destroy_window(h.0);
    }
}
/// The main window that holds this one, or that is under it.
pub fn top(h: Handle) -> Handle {
    let mut h = h;
    while let Some(p) = with(h, |w| w.parent).filter(|p| *p != Handle::default()) {
        h = p;
    }
    h
}

/// Size of a window in pixels.
pub fn size(h: Handle) -> (i32, i32) {
    let a = with(h, |w| w.place).unwrap_or_default();
    let (w, h) = size_of(a);
    (w as i32, h as i32)
}
pub fn place(h: Handle, a: Rect, above: bool) {
    let Some(before) = with(h, |w| std::mem::replace(&mut w.place, a)) else { return };
    let c = &server().c;
    if before != a {
        let (w, tall) = size_of(a);
        let aux = ConfigureWindowAux::new().x(a.left).y(a.top).width(w as u32).height(tall as u32);
        let _ = c.configure_window(h.0, &aux);
        if size_of(before) != size_of(a) {
            redraw(h);
        }
    }
    if above {
        let _ = c.configure_window(h.0, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
        raise_edges(top(h));
    }
}
/// Moves a page, with the window that Chromium made inside.
pub fn place_page(h: Handle, a: Rect) {
    let c = &server().c;
    place(h, a, false);
    let ((w, tall), tree) = (size_of(a), c.query_tree(h.0).ok().and_then(|t| t.reply().ok()));
    for page in tree.into_iter().flat_map(|t| t.children) {
        let aux = ConfigureWindowAux::new().x(0).y(0).width(w as u32).height(tall as u32);
        let _ = c.configure_window(page, &aux);
    }
}
/// Gives the window that Chromium has just made the size of its page.
pub fn fit(h: Handle) {
    if let Some(a) = with(h, |w| w.place) {
        place_page(h, a);
    }
}
/// Whether pages are still inside of this window.
pub fn has_pages(h: Handle) -> bool {
    let pages: Vec<_> = WINDOWS.with_borrow(|v| v.iter().filter(|w| w.1.page).map(|w| *w.0).collect());
    pages.into_iter().any(|p| top(p) == h)
}
/// Corner of a page in the window that holds it.
pub fn corner_of(h: Handle) -> (i32, i32) {
    with(h, |w| (w.place.left, w.place.top)).unwrap_or_default()
}
/// A window that does not take the mouse, with all that it holds, leaves it to its parent.
pub fn enable(h: Handle, on: bool) {
    let c = &server().c;
    let _ = if on {
        c.shape_mask(SO::SET, SK::INPUT, h.0, 0, 0, NONE)
    } else {
        c.shape_rectangles(SO::SET, SK::INPUT, ClipOrdering::UNSORTED, h.0, 0, 0, &[])
    };
}
pub fn set_parent(h: Handle, parent: Handle) {
    if with(h, |w| std::mem::replace(&mut w.parent, parent) != parent) == Some(true) {
        let at = with(h, |w| w.place).unwrap_or_default();
        let _ = server().c.reparent_window(h.0, parent.0, at.left as i16, at.top as i16);
        // Reparenting shows the window again on some servers.
        if with(h, |w| w.shown) == Some(false) {
            let _ = server().c.unmap_window(h.0);
        }
        raise_edges(top(parent));
    }
}
/// Tells Chromium whether its window is on screen. It does not see that the one around it is hidden.
pub fn tell_shown(window: u32, on: bool) {
    let s = server();
    let state: &[u32] = if on { &[] } else { &[s.atoms._NET_WM_STATE_HIDDEN] };
    let _ = s.c.change_property32(PropMode::REPLACE, window, s.atoms._NET_WM_STATE, AtomEnum::ATOM, state);
    let _ = s.c.flush();
}
pub fn show(h: Handle, on: bool) {
    let Some(before) = with(h, |w| std::mem::replace(&mut w.shown, on)) else { return };
    let c = &server().c;
    if on != before {
        let _ = if on { c.map_window(h.0) } else { c.unmap_window(h.0) };
        if on && parent(h) != Handle::default() && !is_inner(h) {
            let _ = c.configure_window(h.0, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
        }
        redraw(h);
    }
}
fn is_inner(h: Handle) -> bool {
    // Only the windows that lie over the others have round corners.
    with(h, |w| w.corner.is_none()) == Some(true)
}
pub fn is_shown(h: Handle) -> bool {
    with(h, |w| w.shown) == Some(true)
}
/// Cuts a window. `None` gives it back its whole rectangle.
pub fn shape(h: Handle, parts: Option<Vec<Rect>>) {
    let c = &server().c;
    let Some(parts) = parts else {
        let _ = c.shape_mask(SO::SET, SK::BOUNDING, h.0, 0, 0, NONE);
        return;
    };
    let part = |a: &Rect| {
        let (width, height) = size_of(*a);
        Rectangle { x: a.left as i16, y: a.top as i16, width, height }
    };
    let v: Vec<_> = parts.iter().map(part).collect();
    let _ = c.shape_rectangles(SO::SET, SK::BOUNDING, ClipOrdering::UNSORTED, h.0, 0, 0, &v);
}
/// Radius of the corners that the window paints itself.
pub fn corner(h: Handle) -> Option<f64> {
    with(h, |w| w.corner).flatten()
}
pub fn is_see_through(h: Handle) -> bool {
    with(h, |w| w.see_through) == Some(true)
}
/// Corners of a window that nothing else can round, because there is no compositor or because pages reach them.
pub fn round_corners(h: Handle) {
    let (w, tall) = size(h);
    let (is_main, fills) = with(h, |w| (!w.edges.is_empty(), w.maximized || w.full)).unwrap_or_default();
    if is_main && !fills || !is_main && !is_see_through(h) {
        shape(h, Some(rounded(w, tall, (8.0 * scale()) as i32)));
    } else {
        shape(h, None);
    }
}

pub fn redraw(h: Handle) {
    with(h, |w| w.dirty = true);
}
/// The window lost what it showed.
pub fn damage(h: Handle) {
    with(h, |w| (w.dirty, w.damaged) = (true, true));
}
pub fn take_damage(h: Handle) -> bool {
    with(h, |w| std::mem::take(&mut w.damaged)) == Some(true)
}
/// Windows on screen that must be painted again.
pub fn take_dirty() -> Vec<Handle> {
    WINDOWS.with_borrow_mut(|v| {
        v.iter_mut().filter_map(|(h, w)| (w.shown && std::mem::take(&mut w.dirty)).then_some(*h)).collect()
    })
}
pub fn is_any_dirty() -> bool {
    WINDOWS.with_borrow(|v| v.values().any(|w| w.shown && w.dirty))
}
/// Sends a part of a picture to a window, in pieces that fit in a request.
pub fn put(h: Handle, data: &[u8], stride: usize, (left, top, right, bottom): (usize, usize, usize, usize)) {
    let Some((gc, deep)) = with(h, |w| (w.gc, w.see_through)) else { return };
    let (c, wide) = (&server().c, (right - left) * 4);
    let rows = ((c.maximum_request_bytes() - 64) / wide).max(1);
    for from in (top..bottom).step_by(rows) {
        let count = rows.min(bottom - from);
        let mut part = Vec::with_capacity(count * wide);
        for y in from..from + count {
            part.extend_from_slice(&data[y * stride + left * 4..][..wide]);
        }
        let (depth, w) = (if deep { 32 } else { 24 }, (right - left) as u16);
        let format = ImageFormat::Z_PIXMAP;
        let _ = c.put_image(format, h.0, gc, w, count as u16, left as i16, from as i16, 0, depth, &part);
    }
}

/// Puts the edges back around the window, or hides them when it fills the screen.
pub fn place_edges(h: Handle) {
    let Some((edges, a, on)) = with(h, |w| (w.edges.clone(), w.place, !w.maximized && !w.full)) else { return };
    let ((w, tall), c) = (size_of(a), &server().c);
    let (w, tall) = (w as i32, tall as i32);
    let (k, corner) = ((5.0 * scale()) as i32, (12.0 * scale()) as i32);
    let far = w - corner;
    let places = [
        (0, 0, corner, k),
        (corner, 0, w - 2 * corner, k),
        (far, 0, corner, k),
        (w - k, corner, k, tall - 2 * corner),
        (far, tall - k, corner, k),
        (corner, tall - k, w - 2 * corner, k),
        (0, tall - k, corner, k),
        (0, corner, k, tall - 2 * corner),
    ];
    for (e, (x, y, w, tall)) in edges.iter().zip(places) {
        let aux = ConfigureWindowAux::new().x(x).y(y).width(w.max(1) as u32).height(tall.max(1) as u32);
        let _ = c.configure_window(*e, &aux);
        let _ = if on { c.map_window(*e) } else { c.unmap_window(*e) };
    }
}
fn raise_edges(h: Handle) {
    for e in with(h, |w| w.edges.clone()).unwrap_or_default() {
        let _ = server().c.configure_window(e, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
    }
}
/// The main window and the edge that this window is, or the window whose keys it gets.
pub fn edge(id: Window) -> Option<(Handle, u32)> {
    WINDOWS.with_borrow(|v| v.iter().find_map(|(h, w)| w.edges.iter().position(|e| *e == id).map(|i| (*h, i as u32))))
}
pub fn window_of_keys(id: Window) -> Option<Handle> {
    WINDOWS.with_borrow(|v| v.iter().find(|w| w.1.keys == id && id != 0).map(|w| *w.0))
}

fn ask_manager(h: Handle, kind: Atom, data: [u32; 5]) {
    let s = server();
    let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
    let _ = s.c.send_event(false, s.root, mask, ClientMessageEvent::new(32, h.0, kind, data));
}
/// Lets the desktop move the window, or resize it by one of its edges.
pub fn drag(h: Handle, e: &ButtonPressEvent, edge: Option<u32>) {
    let s = server();
    let _ = s.c.ungrab_pointer(e.time);
    let data = [e.root_x as u32, e.root_y as u32, edge.unwrap_or(MOVE), e.detail as u32, 1];
    ask_manager(h, s.atoms._NET_WM_MOVERESIZE, data);
}
/// Shows the menu that the desktop has for its windows.
pub fn system_menu(h: Handle, (x, y): (i32, i32)) {
    let s = server();
    let _ = s.c.ungrab_pointer(CURRENT_TIME);
    ask_manager(h, s.atoms._GTK_SHOW_WINDOW_MENU, [0, x as u32, y as u32, 0, 0]);
}
/// Asks the desktop to bring the window to the front.
pub fn activate(h: Handle) {
    let _ = server().c.map_window(h.0);
    ask_manager(h, server().atoms._NET_ACTIVE_WINDOW, [1, CURRENT_TIME, 0, 0, 0]);
}
pub fn minimize(h: Handle) {
    ask_manager(h, server().atoms.WM_CHANGE_STATE, [3, 0, 0, 0, 0]);
}
pub fn toggle_maximized(h: Handle) {
    let a = &server().atoms;
    ask_manager(h, a._NET_WM_STATE, [2, a._NET_WM_STATE_MAXIMIZED_VERT, a._NET_WM_STATE_MAXIMIZED_HORZ, 1, 0]);
}
/// For a window that is not on screen yet.
pub fn open_maximized(h: Handle) {
    let (a, set) = (&server().atoms, PropMode::REPLACE);
    let v = [a._NET_WM_STATE_MAXIMIZED_VERT, a._NET_WM_STATE_MAXIMIZED_HORZ];
    let _ = server().c.change_property32(set, h.0, a._NET_WM_STATE, AtomEnum::ATOM, &v);
}
pub fn full_screen(h: Handle, on: bool) {
    let a = &server().atoms;
    ask_manager(h, a._NET_WM_STATE, [on as u32, a._NET_WM_STATE_FULLSCREEN, 0, 1, 0]);
}
/// Reads the state that the desktop gave to the window. Returns whether it changed.
pub fn read_state(h: Handle) -> bool {
    let s = server();
    let read = s.c.get_property(false, h.0, s.atoms._NET_WM_STATE, AtomEnum::ATOM, 0, 64);
    let reply = read.ok().and_then(|r| r.reply().ok());
    let v: Vec<u32> = reply.iter().filter_map(|r| r.value32()).flatten().collect();
    let on = |a| v.contains(&a);
    let now = (on(s.atoms._NET_WM_STATE_MAXIMIZED_VERT), on(s.atoms._NET_WM_STATE_FULLSCREEN));
    let changed = with(h, |w| (w.maximized, w.full) != now) == Some(true);
    with(h, |w| (w.maximized, w.full) = now);
    if changed {
        place_edges(h);
        round_corners(h);
    }
    changed
}
pub fn is_maximized(h: Handle) -> bool {
    with(h, |w| w.maximized) == Some(true)
}
/// The desktop moved or resized a main window. Returns whether it moved, and whether it was resized.
pub fn configured(h: Handle, e: &ConfigureNotifyEvent) -> (bool, bool) {
    let s = server();
    // The place inside of a frame says nothing. Only the events of the desktop itself are about the screen.
    let at = s.c.translate_coordinates(h.0, s.root, 0, 0).ok().and_then(|r| r.reply().ok());
    let (x, y) = at.map_or((e.x as i32, e.y as i32), |a| (a.dst_x as i32, a.dst_y as i32));
    let now = Rect { left: x, top: y, right: x + e.width as i32, bottom: y + e.height as i32 };
    let Some(before) = with(h, |w| {
        let before = std::mem::replace(&mut w.place, now);
        if !w.maximized && !w.full {
            w.normal = now;
        }
        before
    }) else {
        return (false, false);
    };
    let resized = size_of(before) != size_of(now);
    if resized {
        place_edges(h);
        round_corners(h);
        redraw(h);
    }
    ((before.left, before.top) != (now.left, now.top), resized)
}
pub fn normal_rect(h: Handle) -> Option<[i32; 4]> {
    let a = with(h, |w| w.normal)?;
    Some([a.left, a.top, a.right - a.left, a.bottom - a.top])
}
/// Place of a window on the screen.
pub fn origin(h: Handle) -> (i32, i32) {
    let (mut x, mut y, mut h) = (0, 0, h);
    while let Some((a, inner, parent)) = with(h, |w| (w.place, w.corner.is_none(), w.parent)) {
        (x, y) = (x + a.left, y + a.top);
        if !inner || parent == Handle::default() {
            break;
        }
        h = parent;
    }
    (x, y)
}
/// Screens of this computer.
fn screens() -> Vec<Rect> {
    let s = server();
    let list = s.c.randr_get_monitors(s.root, true).ok().and_then(|r| r.reply().ok()).map(|r| r.monitors);
    let place = |x: i32, y: i32, w: i32, h: i32| Rect { left: x, top: y, right: x + w, bottom: y + h };
    let v: Vec<_> =
        list.into_iter().flatten().map(|m| place(m.x as i32, m.y as i32, m.width as i32, m.height as i32)).collect();
    let all = &s.c.setup().roots[s.number];
    if v.is_empty() { vec![place(0, 0, all.width_in_pixels as i32, all.height_in_pixels as i32)] } else { v }
}
pub fn is_on_screen([x, y, w, h]: &[i32; 4]) -> bool {
    screens().iter().any(|s| x + w > s.left && *x < s.right && y + h > s.top && *y < s.bottom)
}
/// The screen that holds this point, or the first one.
pub fn screen_at((x, y): (i32, i32)) -> Rect {
    let v = screens();
    *v.iter().find(|s| x >= s.left && x < s.right && y >= s.top && y < s.bottom).unwrap_or(&v[0])
}

/// The mouse on the screen, and the buttons and keys held.
pub fn mouse() -> ((i32, i32), KeyButMask) {
    let s = server();
    let p = s.c.query_pointer(s.root).ok().and_then(|r| r.reply().ok());
    p.map_or(((-1, -1), KeyButMask::default()), |p| ((p.root_x as i32, p.root_y as i32), p.mask))
}
/// Can be asked from any thread. Tests hold the key with a file.
pub fn is_alt_held() -> bool {
    let test = std::env::var_os("LYS_TEST_ALT").filter(|_| cfg!(debug_assertions));
    test.is_some_and(|f| std::path::Path::new(&f).exists()) || mouse().1.contains(KeyButMask::MOD1)
}
/// The main window that shows at this point of the screen.
pub fn window_at((x, y): (i32, i32)) -> Option<Handle> {
    let s = server();
    let mut under = s.root;
    loop {
        let r = s.c.translate_coordinates(s.root, under, x as i16, y as i16).ok()?.reply().ok()?;
        if r.child == NONE {
            return None;
        }
        under = r.child;
        if exists(Handle(under)) {
            return Some(top(Handle(under)));
        }
    }
}

/// The keys go to the interface of this main window.
pub fn take_keys(h: Handle) {
    if let Some(keys) = with(h, |w| w.keys) {
        focus_now(keys);
    }
}
/// Whether the desktop gave them to the window itself. Lys only gives them to what is inside.
pub fn has_frame_keys(h: Handle) -> bool {
    focused() == h.0
}
fn focus_now(id: Window) {
    let c = &server().c;
    // Asking twice would close the menu that a right click opens.
    if focused() != id {
        let _ = c.set_input_focus(InputFocus::PARENT, id, CURRENT_TIME);
    }
}
fn focused() -> Window {
    server().c.get_input_focus().ok().and_then(|f| f.reply().ok()).map_or(NONE, |f| f.focus)
}
/// The keys go to a page.
pub fn give_keys(h: Handle) {
    let tree = server().c.query_tree(h.0).ok().and_then(|t| t.reply().ok());
    focus_now(tree.and_then(|t| t.children.first().copied()).unwrap_or(h.0));
}
/// The window of Lys that has the keys: a page, a main window, or nothing.
pub fn holder_of_keys() -> Option<Handle> {
    let (c, mut id) = (&server().c, focused());
    // One is the pointer root, which means that no window has them.
    while id > 1 {
        if let Some(h) = window_of_keys(id) {
            return Some(h);
        }
        if exists(Handle(id)) {
            return Some(Handle(id));
        }
        id = c.query_tree(id).ok()?.reply().ok()?.parent;
    }
    None
}
/// Lets the page have the click that was held.
pub fn let_click(e: &ButtonPressEvent) {
    let _ = server().c.allow_events(Allow::REPLAY_POINTER, e.time);
}
/// Everything goes to this window until `release`.
pub fn grab(h: Handle) -> bool {
    let c = &server().c;
    let mask = EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION;
    let (free, arrow) = (GrabMode::ASYNC, pointer("left_ptr"));
    let r = c.grab_pointer(true, h.0, mask, free, free, NONE, arrow, CURRENT_TIME).ok().and_then(|r| r.reply().ok());
    r.is_some_and(|r| r.status == GrabStatus::SUCCESS)
}
pub fn release() {
    let _ = server().c.ungrab_pointer(CURRENT_TIME);
}

fn pointer(name: &'static str) -> Cursor {
    let s = server();
    let find = || s.cursors.load_cursor(&s.c, name).unwrap_or(NONE);
    CURSORS.with_borrow_mut(|v| *v.entry(name).or_insert_with(find))
}
pub fn set_cursor(h: Handle, name: &'static str) {
    if with(h, |w| std::mem::replace(&mut w.cursor, name) != name) == Some(true) {
        let aux = ChangeWindowAttributesAux::new().cursor(pointer(name));
        let _ = server().c.change_window_attributes(h.0, &aux);
    }
}
pub fn set_title(h: Handle, s: &str) {
    let (x, set) = (server(), PropMode::REPLACE);
    for name in [x.atoms._NET_WM_NAME, AtomEnum::WM_NAME.into()] {
        let _ = x.c.change_property8(set, h.0, name, x.atoms.UTF8_STRING, s.as_bytes());
    }
}
/// Color that shows before the window paints itself.
pub fn set_background(h: Handle, pixel: u32) {
    let _ = server().c.change_window_attributes(h.0, &ChangeWindowAttributesAux::new().background_pixel(pixel));
}
pub fn set_icon(h: Handle, pictures: &[ImageSurface]) {
    let mut data = vec![];
    for p in pictures {
        data.extend([p.width() as u32, p.height() as u32]);
        let _ = p.with_data(|d| data.extend(d.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))));
    }
    let (s, set) = (server(), PropMode::REPLACE);
    let _ = s.c.change_property32(set, h.0, s.atoms._NET_WM_ICON, AtomEnum::CARDINAL, &data);
    with(h, |w| w.icon = true);
}
/// Asks for the blur that some desktops can add behind a window.
pub fn blur(h: Handle, on: bool) {
    let (s, a) = (server(), server().atoms._KDE_NET_WM_BLUR_BEHIND_REGION);
    let _ = if on {
        s.c.change_property32(PropMode::REPLACE, h.0, a, AtomEnum::CARDINAL, &[]).map(drop)
    } else {
        s.c.delete_property(h.0, a).map(drop)
    };
}

/// The next event, if there is one.
pub fn next_event() -> Option<Event> {
    if let Some(e) = LATER.with_borrow_mut(VecDeque::pop_front) {
        return Some(e);
    }
    server().c.poll_for_event().ok().flatten()
}
pub fn flush() {
    let _ = server().c.flush();
}
/// Whether the screen is gone, as when the session ends.
pub fn is_lost() -> bool {
    server().c.flush().is_err()
}
pub fn has_events() -> bool {
    LATER.with_borrow(|v| !v.is_empty())
        || server().c.poll_for_event().ok().flatten().map(|e| LATER.with_borrow_mut(|v| v.push_back(e))).is_some()
}

// Clipboard
/// What Lys gives for this selection of the desktop.
fn held(selection: Atom) -> &'static LocalKey<RefCell<Copied>> {
    if selection == u32::from(AtomEnum::PRIMARY) { &SELECTED } else { &COPIED }
}
fn own(h: Handle, copied: Copied) {
    COPIED.set(copied);
    let _ = server().c.set_selection_owner(h.0, server().atoms.CLIPBOARD, CURRENT_TIME);
}
/// Keeps the text that was just selected, which the middle button pastes anywhere.
pub fn select_text(h: Handle, text: &str) {
    SELECTED.set(Copied { text: text.into(), ..Default::default() });
    let _ = server().c.set_selection_owner(h.0, AtomEnum::PRIMARY.into(), CURRENT_TIME);
}
/// `secret` asks the clipboard managers not to keep it.
pub fn copy_text(h: Handle, text: &str, secret: bool) {
    own(h, Copied { text: text.into(), secret, ..Default::default() });
}
pub fn copy_picture(h: Handle, png: &[u8]) {
    own(h, Copied { picture: png.into(), ..Default::default() });
}
/// Another program copied or selected something.
pub fn forget_copied(selection: Atom) {
    held(selection).take();
}
/// Reads the copied text, which another program may take a moment to send.
pub fn copied_text(h: Handle) -> Option<String> {
    read_text(h, server().atoms.CLIPBOARD)
}
/// The same with the last selected text.
pub fn selected_text(h: Handle) -> Option<String> {
    read_text(h, AtomEnum::PRIMARY.into())
}
fn read_text(h: Handle, selection: Atom) -> Option<String> {
    let (s, a) = (server(), &server().atoms);
    let owner = s.c.get_selection_owner(selection).ok()?.reply().ok()?.owner;
    if owner == NONE {
        return None;
    }
    if exists(Handle(owner)) {
        return held(selection).with_borrow(|c| Some(c.text.clone()).filter(|t| !t.is_empty()));
    }
    s.c.convert_selection(h.0, selection, a.UTF8_STRING, a.LYS_PASTE, CURRENT_TIME).ok()?;
    s.c.flush().ok()?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(400) {
        match s.c.poll_for_event().ok()? {
            Some(Event::SelectionNotify(e)) if e.requestor == h.0 => {
                if e.property == NONE {
                    return None;
                }
                let read = s.c.get_property(true, h.0, e.property, AtomEnum::ANY, 0, 1 << 20).ok()?.reply().ok()?;
                return (read.type_ == a.UTF8_STRING).then(|| String::from_utf8(read.value).ok()).flatten();
            }
            Some(e) => LATER.with_borrow_mut(|v| v.push_back(e)),
            None => std::thread::sleep(Duration::from_millis(2)),
        }
    }
    None
}
/// Gives what was copied to another program.
pub fn give(e: &SelectionRequestEvent) {
    let (s, a, set) = (server(), &server().atoms, PropMode::REPLACE);
    let place = if e.property == NONE { e.target } else { e.property };
    let done = held(e.selection).with_borrow(|c| {
        let is_text = c.picture.is_empty();
        if e.target == a.TARGETS {
            let mut v = vec![a.TARGETS, if is_text { a.UTF8_STRING } else { a.PNG }];
            v.extend(c.secret.then_some(a.SECRET));
            s.c.change_property32(set, e.requestor, place, AtomEnum::ATOM, &v).is_ok()
        } else if e.target == a.SECRET && c.secret {
            s.c.change_property8(set, e.requestor, place, e.target, b"secret").is_ok()
        } else {
            let data = if is_text { c.text.as_bytes() } else { &c.picture };
            let asked = e.target == if is_text { a.UTF8_STRING } else { a.PNG };
            let fits = data.len() + 64 < s.c.maximum_request_bytes();
            asked && fits && s.c.change_property8(set, e.requestor, place, e.target, data).is_ok()
        }
    });
    let answer = SelectionNotifyEvent {
        response_type: SELECTION_NOTIFY_EVENT,
        sequence: 0,
        time: e.time,
        requestor: e.requestor,
        selection: e.selection,
        target: e.target,
        property: if done { place } else { NONE },
    };
    let _ = s.c.send_event(false, e.requestor, EventMask::NO_EVENT, answer);
}

/// Reads keys with the layout of the user, dead keys included.
pub struct Keyboard {
    context: xkb::Context,
    state: xkb::State,
    compose: Option<xkb::compose::State>,
}
impl Keyboard {
    pub fn new() -> Outcome<Self> {
        use xkb::x11::*;
        let c = &server().c;
        let (major, minor, flags) = (MIN_MAJOR_XKB_VERSION, MIN_MINOR_XKB_VERSION, SetupXkbExtensionFlags::NoFlags);
        // The version and the numbers that the server gives are of no use here.
        let (a, b, d, e) = (&mut 0, &mut 0, &mut 0, &mut 0);
        if !setup_xkb_extension(c, major, minor, flags, a, b, d, e) {
            return Err("no keyboard extension".into());
        }
        let news = server::EventType::NEW_KEYBOARD_NOTIFY | server::EventType::MAP_NOTIFY;
        let (device, none) = (server::ID::USE_CORE_KBD.into(), server::EventType::from(0u16));
        let (parts, aux) = (server::MapPart::from(0xffu16), server::SelectEventsAux::new());
        c.xkb_select_events(device, none, news, parts, parts, &aux)?;
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let state = Self::read(&context);
        let set = |k: &&str| std::env::var_os(k).filter(|v| !v.is_empty());
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"].iter().find_map(set).unwrap_or_else(|| OsStr::new("C").into());
        let table = xkb::compose::Table::new_from_locale(&context, &locale, xkb::compose::COMPILE_NO_FLAGS);
        let compose = table.ok().map(|t| xkb::compose::State::new(&t, xkb::compose::STATE_NO_FLAGS));
        Ok(Keyboard { context, state, compose })
    }
    fn read(context: &xkb::Context) -> xkb::State {
        let c = &server().c;
        let device = xkb::x11::get_core_keyboard_device_id(c);
        xkb::State::new(&xkb::x11::keymap_new_from_device(context, c, device, xkb::KEYMAP_COMPILE_NO_FLAGS))
    }
    /// The user chose another layout.
    pub fn changed(&mut self) {
        self.state = Self::read(&self.context);
    }
    /// The key and the text that it types.
    pub fn key(&mut self, e: &KeyPressEvent) -> (u32, String) {
        let state = u16::from(e.state) as u32;
        self.state.update_mask(state & 0xff, 0, 0, 0, 0, state >> 13 & 3);
        let code = xkb::Keycode::new(e.detail as u32);
        let sym = self.state.key_get_one_sym(code);
        if let Some(c) = &mut self.compose {
            c.feed(sym);
            match c.status() {
                xkb::compose::Status::Composing => return (0, String::new()),
                xkb::compose::Status::Cancelled => {
                    c.reset();
                    return (0, String::new());
                }
                xkb::compose::Status::Composed => {
                    let text = c.utf8().unwrap_or_default();
                    c.reset();
                    return (0, text);
                }
                _ => {}
            }
        }
        (sym.raw(), self.state.key_get_utf8(code))
    }
    /// The digit printed on a key, which some layouts only give with Shift.
    pub fn digit(&self, e: &KeyPressEvent) -> Option<u32> {
        // The keys of the row of digits have the same codes on every keyboard.
        (10..=19).contains(&e.detail).then(|| (e.detail as u32 - 9) % 10)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cuts_shapes() {
        let a = Rect { left: 0, top: 0, right: 100, bottom: 50 };
        let right = Rect { left: 40, top: 0, right: 500, bottom: 500 };
        assert_eq!(common(&[a], right), [Rect { left: 40, ..a }]);
        assert!(common(&[a], right.moved(100, 0)).is_empty());
        let v = rounded(100, 50, 8);
        assert_eq!(v.len(), 17);
        assert!(v.iter().all(|p| p.left >= 0 && p.right <= 100 && p.top >= 0 && p.bottom <= 50));
        assert!(v[1].left > v[3].left);
    }
}

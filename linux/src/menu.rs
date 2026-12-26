//! The menus of a right click. X11 has none, so Lys draws them over its windows.
use crate::{
    colors::Theme,
    draw::{Canvas, Painter, R, contains, r},
    i18n::is_rtl,
    keys::{self, *},
    window,
    x11::{self, Handle, Keyboard, Rect},
};
use std::{cell::RefCell, rc::Rc};
use x11rb::protocol::Event;

const ROW: f32 = 30.0;
const LINE: f32 = 9.0;
const EDGE: f32 = 4.0;

pub enum Item {
    /// Its text, and whether it can be chosen.
    Command(String, bool),
    Menu(String, Vec<Item>),
    Line,
}
impl Item {
    fn height(&self) -> f32 {
        if matches!(self, Item::Line) { LINE } else { ROW }
    }
    fn can_be_chosen(&self) -> bool {
        matches!(self, Item::Command(_, true) | Item::Menu(..))
    }
}
/// One menu, with the others that opened from it after it.
struct Level {
    h: Handle,
    items: Vec<Item>,
    /// Number of the first command.
    first: usize,
    on: Option<usize>,
    canvas: Option<Canvas>,
}
struct Menu {
    owner: Handle,
    levels: Vec<Level>,
    theme: Theme,
    contrast: bool,
    painter: Rc<Painter>,
    done: Box<dyn FnOnce(usize)>,
    /// A release only chooses once the mouse has moved, because the menu opens under it.
    moved: bool,
    start: (i32, i32),
}
thread_local!(static OPEN: RefCell<Option<Menu>> = const { RefCell::new(None) });

fn count(items: &[Item]) -> usize {
    items
        .iter()
        .map(|i| if let Item::Menu(_, v) = i { count(v) } else { matches!(i, Item::Command(..)) as usize })
        .sum()
}
/// Opens a menu at this point of the screen. `done` gets the place of the command among all of them, menus included.
pub fn open(
    owner: Handle,
    (x, y): (i32, i32),
    items: Vec<Item>,
    look: (Theme, bool, Rc<Painter>),
    done: impl FnOnce(usize) + 'static,
) {
    close();
    if items.is_empty() {
        return;
    }
    let mut m = Menu {
        owner,
        levels: vec![],
        theme: look.0,
        contrast: look.1,
        painter: look.2,
        done: Box::new(done),
        moved: false,
        start: (x, y),
    };
    m.push(items, 0, Rect { left: x, top: y, right: x, bottom: y });
    if m.levels.is_empty() || !x11::grab(m.levels[0].h) {
        m.levels.iter().for_each(|l| x11::destroy(l.h));
        return;
    }
    OPEN.set(Some(m));
}
pub fn close() {
    let m = OPEN.take();
    if let Some(m) = m {
        x11::release();
        m.levels.iter().for_each(|l| x11::destroy(l.h));
    }
}
pub fn is_open() -> bool {
    OPEN.with_borrow(|m| m.is_some())
}
pub fn owns(h: Handle) -> bool {
    OPEN.with_borrow(|m| m.as_ref().is_some_and(|m| m.levels.iter().any(|l| l.h == h)))
}
pub fn paint(h: Handle) {
    OPEN.with_borrow_mut(|m| {
        if let Some(m) = m {
            m.paint(h);
        }
    });
}

impl Menu {
    fn scale(&self) -> f32 {
        window::ui_dpi(self.owner) / 96.0
    }
    /// Shows a menu beside this rectangle of the screen, which is a point for the first one.
    fn push(&mut self, items: Vec<Item>, first: usize, beside: Rect) {
        let (k, d) = (self.scale(), &self.painter);
        let text = |i: &Item| match i {
            Item::Command(s, _) | Item::Menu(s, _) => d.measure(s, &d.small),
            Item::Line => 0.0,
        };
        let width = items.iter().map(text).fold(110.0, f32::max).min(420.0) + 58.0;
        let height = items.iter().map(Item::height).sum::<f32>() + 2.0 * EDGE;
        let (w, h) = ((width * k).ceil() as i32, (height * k).ceil() as i32);
        let screen = x11::screen_at((beside.left, beside.top));
        let (before, after) = (beside.left - w, beside.right);
        let (wanted, other) = if is_rtl() { (before, after) } else { (after, before) };
        let fits = |x: i32| x >= screen.left && x + w <= screen.right;
        let x = if fits(wanted) || !fits(other) { wanted } else { other };
        let x = x.min(screen.right - w).max(screen.left);
        let y = if beside.top + h > screen.bottom && self.levels.is_empty() { beside.top - h } else { beside.top };
        let y = y.min(screen.bottom - h).max(screen.top);
        let Ok(id) = x11::popup(self.owner, true) else { return };
        x11::place(id, Rect { left: x, top: y, right: x + w, bottom: y + h }, true);
        x11::round_corners(id);
        x11::show(id, true);
        self.levels.push(Level { h: id, items, first, on: None, canvas: None });
    }
    fn rows(items: &[Item], width: f32) -> impl Iterator<Item = (usize, R)> {
        let mut y = EDGE;
        items.iter().enumerate().map(move |(i, x)| {
            let a = r(EDGE, y, width - 2.0 * EDGE, x.height());
            y += x.height();
            (i, a)
        })
    }
    fn paint(&mut self, h: Handle) {
        let (k, c, contrast) = (self.scale(), &self.theme, self.contrast);
        let width = x11::size(h).0 as f32 / k;
        let Some(l) = self.levels.iter_mut().find(|l| l.h == h) else { return };
        if l.canvas.is_none() {
            l.canvas = self.painter.canvas(h, k * 96.0, false).ok();
        }
        let (Some(tl), d) = (&l.canvas, &self.painter) else { return };
        tl.begin(c.raised);
        for (i, a) in Self::rows(&l.items, width) {
            let (s, ink) = match &l.items[i] {
                Item::Line => {
                    tl.line(a.left + 6.0, a.right - 6.0, a.top + LINE / 2.0, c.surface);
                    continue;
                }
                Item::Command(s, true) | Item::Menu(s, _) => (s, c.ink),
                Item::Command(s, false) => (s, c.muted),
            };
            if l.on == Some(i) {
                tl.fill(a, 6.0, c.surface);
                if contrast {
                    tl.outline(a, 6.0, 2.0, c.accent);
                }
            }
            tl.text(s, R { left: a.left + 12.0, right: a.right - 26.0, ..a }, &d.small, ink);
            if matches!(l.items[i], Item::Menu(..)) {
                tl.text("\u{E76C}", R { left: a.right - 26.0, ..a }, &d.tiny, c.muted);
            }
        }
        tl.frame(if contrast { c.ink } else { c.surface });
        if !tl.end() {
            l.canvas = None;
            x11::redraw(h);
        }
    }
    /// The menu and the entry at this point of the screen.
    fn at(&self, (x, y): (i32, i32)) -> Option<(usize, Option<usize>)> {
        let k = self.scale();
        let level = self.levels.iter().rposition(|l| {
            let ((left, top), (w, h)) = (x11::origin(l.h), x11::size(l.h));
            x >= left && x < left + w && y >= top && y < top + h
        })?;
        let l = &self.levels[level];
        let ((left, top), w) = (x11::origin(l.h), x11::size(l.h).0);
        let px = if is_rtl() { left + w - x } else { x - left };
        let (px, py) = (px as f32 / k, (y - top) as f32 / k);
        let on = Self::rows(&l.items, w as f32 / k).find(|(_, a)| contains(a, px, py)).map(|x| x.0);
        Some((level, on.filter(|i| l.items[*i].can_be_chosen())))
    }
    fn keep(&mut self, level: usize) {
        self.levels.drain(level + 1..).for_each(|l| x11::destroy(l.h));
    }
    /// Lights an entry, and shows the menu that it holds.
    fn light(&mut self, level: usize, on: Option<usize>, open: bool) {
        let l = &mut self.levels[level];
        let same = l.on == on;
        l.on = on;
        x11::redraw(l.h);
        if same && self.levels.len() > level + 1 {
            return;
        }
        self.keep(level);
        let k = self.scale();
        let Some(i) = on.filter(|_| open) else { return };
        let l = &mut self.levels[level];
        let Item::Menu(_, inside) = &mut l.items[i] else { return };
        let inside: Vec<Item> = copy(inside);
        let first = l.first + count(&l.items[..i]);
        let ((left, top), (w, _)) = (x11::origin(l.h), x11::size(l.h));
        let row = Self::rows(&l.items, 100.0).nth(i).map_or(0.0, |x| x.1.top);
        let y = top + ((row - EDGE) * k) as i32;
        self.push(inside, first, Rect { left: left + 4, top: y, right: left + w - 4, bottom: y });
    }
    /// Number of the command that is lit, if it is one.
    fn chosen(&self, level: usize) -> Option<usize> {
        let l = self.levels.get(level)?;
        let i = l.on?;
        matches!(l.items[i], Item::Command(_, true)).then(|| l.first + count(&l.items[..i]))
    }
    /// The entry above or below the one that is lit.
    fn step(&mut self, down: bool) {
        let level = self.levels.len() - 1;
        let l = &self.levels[level];
        let n = l.items.len();
        let from = l.on.unwrap_or(if down { n - 1 } else { 0 });
        let next = (1..=n).map(|d| if down { (from + d) % n } else { (from + n - d) % n });
        let on = next.into_iter().find(|i| l.items[*i].can_be_chosen());
        self.light(level, on, false);
    }
    /// Returns what was chosen, or nothing when the menu closes without a choice. `Err` keeps it open.
    fn key(&mut self, k: KeyCode, text: &str) -> Result<Option<usize>, ()> {
        let level = self.levels.len() - 1;
        let (inside, outside) = if is_rtl() { (VK_LEFT, VK_RIGHT) } else { (VK_RIGHT, VK_LEFT) };
        match k {
            VK_DOWN | VK_TAB => self.step(true),
            VK_UP => self.step(false),
            VK_ESCAPE if level == 0 => return Ok(None),
            _ if (k == VK_ESCAPE || k == outside) && level > 0 => self.keep(level - 1),
            _ if k == VK_RETURN || k == VK_SPACE || k == inside => {
                if let Some(n) = self.chosen(level).filter(|_| k != inside) {
                    return Ok(Some(n));
                }
                let on = self.levels[level].on;
                self.light(level, on, true);
                if self.levels.len() > level + 1 {
                    self.step(true);
                }
            }
            // The first letter of an entry goes to it.
            _ => {
                let Some(c) = text.chars().next().filter(|c| c.is_alphanumeric()) else { return Err(()) };
                let starts = |i: &Item| match i {
                    Item::Command(s, true) | Item::Menu(s, _) => {
                        s.chars().next().is_some_and(|x| x.to_lowercase().eq(c.to_lowercase()))
                    }
                    _ => false,
                };
                let l = &self.levels[level];
                let from = l.on.map_or(0, |i| i + 1);
                let n = l.items.len();
                if let Some(i) = (0..n).map(|d| (from + d) % n).find(|i| starts(&l.items[*i])) {
                    self.light(level, Some(i), false);
                }
            }
        }
        Err(())
    }
    fn event(&mut self, e: &Event, keyboard: &mut Keyboard) -> Result<Option<usize>, ()> {
        match e {
            Event::MotionNotify(e) => {
                let at = (e.root_x as i32, e.root_y as i32);
                self.moved |= (at.0 - self.start.0).abs() + (at.1 - self.start.1).abs() > 3;
                if let Some((level, on)) = self.at(at) {
                    if self.levels[level].on != on && self.moved {
                        self.light(level, on, true);
                    }
                }
            }
            Event::ButtonPress(e) if (1..=3).contains(&e.detail) => {
                self.moved = true;
                if self.at((e.root_x as i32, e.root_y as i32)).is_none() {
                    return Ok(None);
                }
            }
            Event::ButtonRelease(e) if (1..=3).contains(&e.detail) && self.moved => {
                if let Some((level, on)) = self.at((e.root_x as i32, e.root_y as i32)) {
                    self.light(level, on, true);
                    if let Some(n) = self.chosen(level) {
                        return Ok(Some(n));
                    }
                }
            }
            Event::KeyPress(e) => {
                let (sym, text) = keyboard.key(e);
                return self.key(keys::of_symbol(sym), &text);
            }
            _ => {}
        }
        Err(())
    }
}
fn copy(v: &[Item]) -> Vec<Item> {
    v.iter()
        .map(|i| match i {
            Item::Command(s, on) => Item::Command(s.clone(), *on),
            Item::Menu(s, v) => Item::Menu(s.clone(), copy(v)),
            Item::Line => Item::Line,
        })
        .collect()
}
/// The mouse and the keyboard are for the menu while it is open. Returns whether it took the event.
pub fn take(e: &Event, keyboard: &mut Keyboard) -> bool {
    let used = matches!(
        e,
        Event::MotionNotify(_)
            | Event::ButtonPress(_)
            | Event::ButtonRelease(_)
            | Event::KeyPress(_)
            | Event::LeaveNotify(_)
    );
    if !used || !is_open() {
        return false;
    }
    let answer = OPEN.with_borrow_mut(|m| m.as_mut().map_or(Err(()), |m| m.event(e, keyboard)));
    if let Ok(chosen) = answer {
        let done = OPEN.with_borrow_mut(|m| m.as_mut().map(|m| std::mem::replace(&mut m.done, Box::new(|_| ()))));
        close();
        if let (Some(n), Some(f)) = (chosen, done) {
            f(n);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbers_the_commands() {
        let c = || Item::Command(String::new(), true);
        let v = [c(), Item::Line, Item::Menu(String::new(), vec![c(), c()]), c()];
        assert_eq!((count(&v), count(&v[..2]), count(&v[..3])), (4, 1, 3));
    }
}

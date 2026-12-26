//! Eased values for the native interface. Frames are only drawn while something moves.
use crate::{app::Zone, colors::Color, desktop};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    time::Instant,
};

/// Time constants, in seconds. A value covers most of its way in twice that time.
pub const QUICK: f32 = 0.035;
pub const SMOOTH: f32 = 0.06;
pub const SLOW: f32 = 0.11;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    Hover(Zone),
    Press(Zone),
    /// Selected or switched on.
    On(Zone),
    /// Position along the tab list.
    Start(Zone),
    Length(Zone),
    Appear(u64),
    /// Tabs of a space that has just been entered.
    Slide(u64),
    /// State of a toolbar button for one tab, so that switching tabs does not replay it.
    Star(u64),
    Shield(u64),
    Progress,
    Open,
    Row,
}

struct Value {
    now: f32,
    seen: u32,
}

#[derive(Default)]
pub struct Motion {
    values: RefCell<HashMap<Key, Value>>,
    last: Cell<Option<Instant>>,
    /// Seconds since the previous frame.
    step: Cell<f32>,
    frame: Cell<u32>,
    still: Cell<bool>,
    moving: Cell<bool>,
}
impl Motion {
    /// Starts a frame. When `still`, every value goes straight to its target.
    pub fn begin(&self, still: bool) {
        let previous = self.last.replace(Some(Instant::now())).filter(|_| self.moving.get());
        self.step.set(previous.map_or(1.0 / 60.0, |t| t.elapsed().as_secs_f32()).min(0.05));
        self.frame.set(self.frame.get().wrapping_add(1));
        self.still.set(still);
        self.moving.set(false);
    }
    /// Moves a value towards `target`. A key that was not in the previous frame begins at `start`.
    pub fn ease(&self, key: Key, start: f32, target: f32, time: f32) -> f32 {
        let mut values = self.values.borrow_mut();
        let v = values.entry(key).or_insert(Value { now: start, seen: 0 });
        v.seen = self.frame.get();
        v.now += (target - v.now) * (1.0 - (-self.step.get() / time).exp());
        if self.still.get() || (target - v.now).abs() < 0.01 {
            v.now = target;
        } else {
            self.moving.set(true);
        }
        v.now
    }
    /// From 0 to 1 while `on`, then back.
    pub fn switch(&self, key: Key, on: bool, time: f32) -> f32 {
        self.ease(key, 0.0, on as u8 as f32, time)
    }
    /// Ends the frame, and tells if another one is needed.
    pub fn end(&self) -> bool {
        self.values.borrow_mut().retain(|_, v| v.seen == self.frame.get());
        self.moving.get()
    }
}

/// Follows the setting of the desktop, as web pages do.
pub fn allowed() -> bool {
    desktop::look().animated
}

pub fn fade(c: Color, opacity: f32) -> Color {
    Color { a: c.a * opacity, ..c }
}
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let f = |a: f32, b: f32| a + (b - a) * t;
    Color { r: f(a.r, b.r), g: f(a.g, b.g), b: f(a.b, b.b), a: f(a.a, b.a) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reaches_its_target_then_rests() {
        let m = Motion::default();
        m.begin(true);
        assert_eq!(m.switch(Key::Open, false, SMOOTH), 0.0);
        assert!(!m.end());
        let mut frames = 0;
        loop {
            m.begin(false);
            m.step.set(1.0 / 60.0);
            let v = m.switch(Key::Open, true, SMOOTH);
            frames += 1;
            if !m.end() {
                assert_eq!(v, 1.0);
                break;
            }
            assert!(v > 0.0 && v < 1.0);
        }
        assert!((10..30).contains(&frames), "{frames}");
        // A key that is no longer drawn is forgotten.
        m.begin(false);
        m.end();
        assert!(m.values.borrow().is_empty());
    }
}

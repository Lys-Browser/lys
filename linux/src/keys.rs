//! Keys by the numbers that Windows and Chromium give them, whatever the layout of the keyboard.

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct KeyCode(pub u16);

macro_rules! keys { ($($name:ident = $code:literal;)*) => { $(pub const $name: KeyCode = KeyCode($code);)* }; }
keys! {
    VK_BACK = 0x08; VK_TAB = 0x09; VK_RETURN = 0x0d;
    VK_ESCAPE = 0x1b; VK_SPACE = 0x20; VK_PRIOR = 0x21; VK_NEXT = 0x22; VK_END = 0x23; VK_HOME = 0x24;
    VK_LEFT = 0x25; VK_UP = 0x26; VK_RIGHT = 0x27; VK_DOWN = 0x28; VK_INSERT = 0x2d; VK_DELETE = 0x2e;
    VK_APPS = 0x5d; VK_F1 = 0x70; VK_F2 = 0x71; VK_F10 = 0x79; VK_F24 = 0x87;
    VK_OEM_PLUS = 0xbb; VK_OEM_COMMA = 0xbc; VK_OEM_MINUS = 0xbd; VK_OEM_PERIOD = 0xbe;
}

/// Code of an X11 key symbol, zero when Lys has no use for it.
pub fn of_symbol(sym: u32) -> KeyCode {
    match sym {
        // Letters and digits, then the digits of the keypad.
        0x61..=0x7a => KeyCode(sym as u16 - 0x20),
        0x41..=0x5a | 0x30..=0x39 => KeyCode(sym as u16),
        0xffb0..=0xffb9 => KeyCode((sym - 0xffb0) as u16 + 0x30),
        0xffbe..=0xffd5 => KeyCode((sym - 0xffbe) as u16 + VK_F1.0),
        0xff08 => VK_BACK,
        // With Shift, Tab has a symbol of its own.
        0xff09 | 0xfe20 | 0xff89 => VK_TAB,
        0xff0d | 0xff8d => VK_RETURN,
        0xff1b => VK_ESCAPE,
        0x20 | 0xff80 => VK_SPACE,
        0xff55 | 0xff9a => VK_PRIOR,
        0xff56 | 0xff9b => VK_NEXT,
        0xff57 | 0xff9c => VK_END,
        0xff50 | 0xff95 => VK_HOME,
        0xff51 | 0xff96 => VK_LEFT,
        0xff52 | 0xff97 => VK_UP,
        0xff53 | 0xff98 => VK_RIGHT,
        0xff54 | 0xff99 => VK_DOWN,
        0xff63 | 0xff9e => VK_INSERT,
        0xffff | 0xff9f => VK_DELETE,
        0xff67 => VK_APPS,
        0x2b | 0x3d | 0xffab => VK_OEM_PLUS,
        0x2d | 0xffad => VK_OEM_MINUS,
        0x2c => VK_OEM_COMMA,
        0x2e => VK_OEM_PERIOD,
        _ => KeyCode(0),
    }
}

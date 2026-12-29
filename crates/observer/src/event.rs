//! Backend-agnostic keyboard, mouse, and resize input events for the MVU core.
//!
//! Decouples [`crate::model`], [`crate::input`], [`crate::mouse`], and
//! [`crate::update`] from `crossterm` so the exact same MVU engine compiles
//! unchanged for both native terminals (`feature = "native"`) and browser WASM.

#[cfg(feature = "native")]
use ratatui::crossterm::event as ct;

/// Keyboard modifier bitflags (`Ctrl`, `Shift`, `Alt`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct KeyModifiers(u8);

impl KeyModifiers {
    /// No modifier keys pressed.
    pub const NONE: Self = Self(0);
    /// Control modifier (`Ctrl`).
    pub const CONTROL: Self = Self(1 << 0);
    /// Shift modifier (`Shift`).
    pub const SHIFT: Self = Self(1 << 1);
    /// Alt / Option modifier (`Alt`).
    pub const ALT: Self = Self(1 << 2);

    /// Combine two modifier sets.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Return `true` if every bit in `other` is set in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
}

/// Key press lifecycle kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyEventKind {
    /// Initial key press.
    #[default]
    Press,
    /// Auto-repeated key press while held.
    Repeat,
    /// Key release event (ignored by observer bindings).
    Release,
}

/// Logical key code handled by `relega-observer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyCode {
    /// Printable character.
    Char(char),
    /// Enter / Return.
    Enter,
    /// Escape.
    Esc,
    /// Backspace.
    Backspace,
    /// Forward Delete.
    Delete,
    /// Tab.
    Tab,
    /// Shift+Tab.
    BackTab,
    /// Arrow Up.
    Up,
    /// Arrow Down.
    Down,
    /// Arrow Left.
    Left,
    /// Arrow Right.
    Right,
    /// Page Up.
    PageUp,
    /// Page Down.
    PageDown,
    /// Home.
    Home,
    /// End.
    End,
}

/// Normalized keyboard event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyEvent {
    /// Pressed key code.
    pub code: KeyCode,
    /// Active modifiers (`Ctrl`, `Shift`, `Alt`).
    pub modifiers: KeyModifiers,
    /// Press / repeat / release kind.
    pub kind: KeyEventKind,
}

impl KeyEvent {
    /// Construct a [`KeyEventKind::Press`] event with the given `code` and `modifiers`.
    #[must_use]
    pub const fn new(code: KeyCode, modifiers: KeyModifiers) -> Self {
        Self {
            code,
            modifiers,
            kind: KeyEventKind::Press,
        }
    }
}

/// Mouse button identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    /// Primary (left) mouse button.
    Left,
    /// Secondary (right) mouse button.
    Right,
    /// Middle mouse button.
    Middle,
}

/// Mouse interaction kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseEventKind {
    /// Mouse button pressed down.
    Down(MouseButton),
    /// Mouse button released.
    Up(MouseButton),
    /// Mouse wheel scrolled up.
    ScrollUp,
    /// Mouse wheel scrolled down.
    ScrollDown,
    /// Pointer moved without pressing.
    Moved,
}

/// Normalized grid-coordinate mouse event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MouseEvent {
    /// Interaction kind.
    pub kind: MouseEventKind,
    /// Zero-based terminal column.
    pub column: u16,
    /// Zero-based terminal row.
    pub row: u16,
    /// Active keyboard modifiers.
    pub modifiers: KeyModifiers,
}

/// Top-level input event entering [`crate::input::message`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InputEvent {
    /// Keyboard event.
    Key(KeyEvent),
    /// Mouse event.
    Mouse(MouseEvent),
    /// Terminal viewport resized to `(cols, rows)`.
    Resize(u16, u16),
}

#[cfg(feature = "native")]
impl From<ct::KeyModifiers> for KeyModifiers {
    fn from(mods: ct::KeyModifiers) -> Self {
        let mut out = Self::NONE;
        if mods.contains(ct::KeyModifiers::CONTROL) {
            out = out.union(Self::CONTROL);
        }
        if mods.contains(ct::KeyModifiers::SHIFT) {
            out = out.union(Self::SHIFT);
        }
        if mods.contains(ct::KeyModifiers::ALT) {
            out = out.union(Self::ALT);
        }
        out
    }
}

#[cfg(feature = "native")]
impl From<ct::KeyEventKind> for KeyEventKind {
    fn from(kind: ct::KeyEventKind) -> Self {
        match kind {
            ct::KeyEventKind::Press => Self::Press,
            ct::KeyEventKind::Repeat => Self::Repeat,
            ct::KeyEventKind::Release => Self::Release,
        }
    }
}

#[cfg(feature = "native")]
impl TryFrom<ct::KeyCode> for KeyCode {
    type Error = ();

    fn try_from(code: ct::KeyCode) -> Result<Self, Self::Error> {
        match code {
            ct::KeyCode::Char(c) => Ok(Self::Char(c)),
            ct::KeyCode::Enter => Ok(Self::Enter),
            ct::KeyCode::Esc => Ok(Self::Esc),
            ct::KeyCode::Backspace => Ok(Self::Backspace),
            ct::KeyCode::Delete => Ok(Self::Delete),
            ct::KeyCode::Tab => Ok(Self::Tab),
            ct::KeyCode::BackTab => Ok(Self::BackTab),
            ct::KeyCode::Up => Ok(Self::Up),
            ct::KeyCode::Down => Ok(Self::Down),
            ct::KeyCode::Left => Ok(Self::Left),
            ct::KeyCode::Right => Ok(Self::Right),
            ct::KeyCode::PageUp => Ok(Self::PageUp),
            ct::KeyCode::PageDown => Ok(Self::PageDown),
            ct::KeyCode::Home => Ok(Self::Home),
            ct::KeyCode::End => Ok(Self::End),
            _ => Err(()),
        }
    }
}

#[cfg(feature = "native")]
impl TryFrom<ct::KeyEvent> for KeyEvent {
    type Error = ();

    fn try_from(ev: ct::KeyEvent) -> Result<Self, Self::Error> {
        Ok(Self {
            code: KeyCode::try_from(ev.code)?,
            modifiers: KeyModifiers::from(ev.modifiers),
            kind: KeyEventKind::from(ev.kind),
        })
    }
}

#[cfg(feature = "native")]
impl From<ct::MouseButton> for MouseButton {
    fn from(btn: ct::MouseButton) -> Self {
        match btn {
            ct::MouseButton::Left => Self::Left,
            ct::MouseButton::Right => Self::Right,
            ct::MouseButton::Middle => Self::Middle,
        }
    }
}

#[cfg(feature = "native")]
impl TryFrom<ct::MouseEventKind> for MouseEventKind {
    type Error = ();

    fn try_from(kind: ct::MouseEventKind) -> Result<Self, Self::Error> {
        match kind {
            ct::MouseEventKind::Down(b) => Ok(Self::Down(MouseButton::from(b))),
            ct::MouseEventKind::Up(b) => Ok(Self::Up(MouseButton::from(b))),
            ct::MouseEventKind::ScrollUp => Ok(Self::ScrollUp),
            ct::MouseEventKind::ScrollDown => Ok(Self::ScrollDown),
            ct::MouseEventKind::Moved => Ok(Self::Moved),
            _ => Err(()),
        }
    }
}

#[cfg(feature = "native")]
impl TryFrom<ct::MouseEvent> for MouseEvent {
    type Error = ();

    fn try_from(ev: ct::MouseEvent) -> Result<Self, Self::Error> {
        Ok(Self {
            kind: MouseEventKind::try_from(ev.kind)?,
            column: ev.column,
            row: ev.row,
            modifiers: KeyModifiers::from(ev.modifiers),
        })
    }
}

#[cfg(feature = "native")]
impl TryFrom<&ct::Event> for InputEvent {
    type Error = ();

    fn try_from(ev: &ct::Event) -> Result<Self, Self::Error> {
        match ev {
            ct::Event::Key(key) => KeyEvent::try_from(*key).map(Self::Key),
            ct::Event::Mouse(mouse) => MouseEvent::try_from(*mouse).map(Self::Mouse),
            ct::Event::Resize(cols, rows) => Ok(Self::Resize(*cols, *rows)),
            _ => Err(()),
        }
    }
}

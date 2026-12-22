//! Abstrakte Tasten, unabhängig vom verwendeten Terminal-Backend.

/// Eine gedrückte Taste (nicht benötigte Modifikatoren werden ignoriert).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Enter,
    Tab,
    Backspace,
    Delete,
    Esc,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
    /// Erkannte, aber nicht belegte Taste; wird ignoriert.
    Unknown,
}

/// Eine Eingabe des Benutzers: Tastendruck oder eingefügter Text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserInput {
    Key(Key),
    Paste(String),
}

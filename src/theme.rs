//! Farbpalette: Catppuccin Mocha.

use crate::render::Rgb;

pub const BASE: Rgb = Rgb(30, 30, 46);
pub const MANTLE: Rgb = Rgb(24, 24, 37);
pub const CRUST: Rgb = Rgb(17, 17, 27);
pub const SURFACE0: Rgb = Rgb(49, 50, 68);
pub const SURFACE1: Rgb = Rgb(69, 71, 90);
pub const SURFACE2: Rgb = Rgb(88, 91, 112);
pub const OVERLAY0: Rgb = Rgb(108, 112, 134);
pub const SUBTEXT0: Rgb = Rgb(166, 173, 200);
pub const TEXT: Rgb = Rgb(205, 214, 244);

pub const BLUE: Rgb = Rgb(137, 180, 250);
pub const LAVENDER: Rgb = Rgb(180, 190, 254);
pub const MAUVE: Rgb = Rgb(203, 166, 247);
pub const GREEN: Rgb = Rgb(166, 227, 161);
pub const RED: Rgb = Rgb(243, 139, 168);
pub const YELLOW: Rgb = Rgb(249, 226, 175);
pub const PEACH: Rgb = Rgb(250, 179, 135);
pub const TEAL: Rgb = Rgb(148, 226, 213);
pub const PINK: Rgb = Rgb(245, 194, 231);

/// Mischt `a` mit `b`; `t` = 0 ergibt `a`, `t` = 100 ergibt `b`.
pub fn mix(a: Rgb, b: Rgb, t: u16) -> Rgb {
    let blend = |x: u8, y: u8| {
        let value = (u16::from(x) * (100 - t) + u16::from(y) * t) / 100;
        u8::try_from(value).unwrap_or(u8::MAX)
    };
    Rgb(blend(a.0, b.0), blend(a.1, b.1), blend(a.2, b.2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_endpoints() {
        assert_eq!(mix(BLUE, BASE, 0), BLUE);
        assert_eq!(mix(BLUE, BASE, 100), BASE);
    }

    #[test]
    fn mix_midpoint() {
        assert_eq!(mix(Rgb(0, 0, 0), Rgb(100, 200, 50), 50), Rgb(50, 100, 25));
    }
}

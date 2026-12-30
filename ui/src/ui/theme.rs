//! Colours of the UI, from the mock's light and dark palettes. Follows the system appearance.

use crate::botlook;
use gpui::{Hsla, hsla, rgb};

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub bg: Hsla,
    pub panel: Hsla,
    pub line: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub ok: Hsla,
    pub bad: Hsla,
    pub warn: Hsla,
    pub violet: Hsla,
    pub bot_colours: [Hsla; botlook::COLOURS],
    pub user_bubble: Hsla,
    pub notice_bg: Hsla,
    pub overlay: Hsla,
    /// The shadow along the right edge of a table that has more to the right.
    pub shade: Hsla,
    pub dark: bool,
}

impl Theme {
    pub fn bot_colour(&self, place: usize) -> Hsla {
        self.bot_colours[place]
    }
    pub fn light() -> Theme {
        Theme {
            bg: c(0xffffff),
            panel: c(0xf5f5f7),
            line: c(0xe5e5e8),
            text: c(0x1d1d1f),
            muted: c(0x7a7a80),
            accent: c(0x2f6fed),
            ok: c(0x1f8a4c),
            bad: c(0xc9372c),
            warn: c(0xb7791f),
            violet: c(0x6b46c1),
            bot_colours: [c(0xbd172d), c(0x994911), c(0x536705), c(0x106e37), c(0x096b67), c(0x185bc1), c(0x6b46c1), c(0xb11f74)],
            user_bubble: c(0x2f6fed),
            notice_bg: c(0xfbeeec),
            overlay: hsla(0., 0., 0., 0.28),
            shade: hsla(0., 0., 0., 0.10),
            dark: false,
        }
    }

    pub fn dark() -> Theme {
        Theme {
            bg: c(0x1b1b1d),
            panel: c(0x242427),
            line: c(0x343438),
            text: c(0xf1f1f3),
            muted: c(0x9a9aa1),
            accent: c(0x5b8def),
            ok: c(0x4cc27a),
            bad: c(0xff6b5e),
            warn: c(0xe3a63b),
            violet: c(0xa78bfa),
            bot_colours: [c(0xffb3bd), c(0xffb27a), c(0xd9e04b), c(0x6fe69a), c(0x5fd9d4), c(0xa3c4ff), c(0xd0b6ff), c(0xffadf0)],
            user_bubble: c(0x2f6fed),
            notice_bg: c(0x2a1d1c),
            overlay: hsla(0., 0., 0., 0.5),
            shade: hsla(0., 0., 0., 0.55),
            dark: true,
        }
    }

    /// A translucent tint of a colour over the background (chip backgrounds).
    pub fn tint(&self, c: Hsla, alpha: f32) -> Hsla {
        c.opacity(alpha)
    }
}

/// A colour at a lower opacity (for tints over the background).
pub fn fade(c: Hsla, alpha: f32) -> Hsla {
    c.opacity(alpha)
}

/// A palette hex (`#rrggbb`) as GPUI has it; unknown text is the accent.
pub fn hex(s: &str) -> Hsla {
    let h = s.trim_start_matches('#');
    if h.len() == 6 {
        if let Ok(v) = u32::from_str_radix(h, 16) {
            return rgb(v).into();
        }
    }
    c(0x2f6fed)
}

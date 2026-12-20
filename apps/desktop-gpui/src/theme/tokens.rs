//! Fixed UI colors. Dynamic application tones remain in `super::Colors`.
//! RGB values use 0xRRGGBB; opacity belongs to the consuming surface/animation.

use gpui_kit::Hsla;

pub const BLACK: u32 = 0x000000;
pub const WHITE: u32 = 0xffffff;
pub const DEFAULT_PRIMARY: u32 = 0xfe7971;

// Next's SButton/STag/SToast (Uno presetWind3): red-500, amber-500/600, green-600.
pub const ERROR: u32 = 0xef4444;
pub const WARNING: u32 = 0xf59e0b;
pub const WARNING_INK: u32 = 0xd97706;
pub const SUCCESS: u32 = 0x16a34a;

pub const GLASS_BACKGROUND: Hsla = Hsla {
    h: 0.,
    s: 0.,
    l: 0.,
    a: 0.55,
};
/// SPlayer cover popovers use a 24 DIP blur and 160% saturation.
pub fn cover_glass(scale: f32) -> gpui_kit::Background {
    gpui_kit::Background::frosted(GLASS_BACKGROUND, 24. * scale, 1.6)
}

pub const GLASS_BORDER: Hsla = Hsla {
    h: 0.,
    s: 0.,
    l: 1.,
    a: 0.1,
};

pub mod player {
    pub const FALLBACK_INK: u32 = 0xefefef;
    pub const FALLBACK_BACKGROUND: u32 = 0x14141c;
    pub const QUEUE_INK: u32 = 0x070709;
    pub const COVER_TOP: u32 = 0x565656;
    pub const COVER_BOTTOM: u32 = 0x171717;
}

pub mod desktop_lyrics {
    pub const PLAYED: u32 = super::DEFAULT_PRIMARY;
    pub const LOGO_DISC: u32 = 0xf55e55;
    pub const LOGO_NOTE: u32 = 0xf9bbb8;
}

// QR codes need a fixed light surface even in dark mode.
pub const QR_INK: u32 = 0x52525b;
pub const CHECKERBOARD: u32 = 0xcccccc;
pub const STARTUP_BACKGROUND: u32 = 0x111111;
pub const STARTUP_INK: u32 = 0xeeeeee;

/// The tray follows the OS appearance, independently of the app theme/tint.
#[derive(Clone, Copy)]
pub struct TrayColors {
    pub background: u32,
    pub ink: u32,
    pub disabled: u32,
    pub hover: u32,
    pub separator: u32,
    pub radio: u32,
    pub radio_unchecked: u32,
}

impl TrayColors {
    pub const fn new(dark: bool) -> Self {
        let radio_unchecked = 0x80868b;
        if dark {
            // Dark artwork is authoritative; dark surface values remain pending
            // a same-version dark-mode capture. Light values below are sampled.
            Self {
                background: 0x292a2d,
                ink: 0xe3e3e3,
                disabled: 0x9aa0a6,
                hover: 0x3c4043,
                separator: 0x3c4043,
                radio: 0xa8c7fa,
                radio_unchecked,
            }
        } else {
            Self {
                background: WHITE,
                ink: 0x1f1f1f,
                disabled: 0x5f6368,
                hover: 0xf2f2f2,
                separator: 0xd3e3fd,
                radio: 0x0b57d0,
                radio_unchecked,
            }
        }
    }
}

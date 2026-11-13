use serde::{Deserialize, Serialize};

/// Persisted sRGB color with an independent, unquantized alpha channel.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Color {
    pub rgb: u32,
    pub alpha: f32,
}
impl Color {
    pub const fn new(rgb: u32, alpha: f32) -> Self {
        Self { rgb, alpha }
    }
    pub fn normalize(&mut self) {
        self.rgb &= 0xffffff;
        self.alpha = if self.alpha.is_finite() {
            self.alpha.clamp(0., 1.)
        } else {
            1.
        };
    }
    pub fn css(self) -> String {
        let [r, g, b] = [self.rgb >> 16 & 255, self.rgb >> 8 & 255, self.rgb & 255];
        if self.alpha == 1. {
            format!("rgb({r}, {g}, {b})")
        } else {
            format!(
                "rgba({r}, {g}, {b}, {})",
                (self.alpha * 1000.).round() / 1000.
            )
        }
    }
    pub fn parse(input: &str) -> Option<Self> {
        let input = input.trim();
        if let Some(hex) = input.strip_prefix('#') {
            if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            let value = u32::from_str_radix(hex, 16).ok()?;
            return match hex.len() {
                3 | 4 => {
                    let rgba = hex.len() == 4;
                    let rgb = if rgba { value >> 4 } else { value };
                    Some(Self::new(
                        ((rgb >> 8 & 15) * 17) << 16
                            | ((rgb >> 4 & 15) * 17) << 8
                            | ((rgb & 15) * 17),
                        if rgba { (value & 15) as f32 / 15. } else { 1. },
                    ))
                }
                6 => Some(Self::new(value, 1.)),
                8 => Some(Self::new(value >> 8, (value & 255) as f32 / 255.)),
                _ => None,
            };
        }
        let (args, alpha) = if let Some(args) = input.strip_prefix("rgba(") {
            (args, true)
        } else {
            (input.strip_prefix("rgb(")?, false)
        };
        let values: Vec<_> = args.strip_suffix(')')?.split(',').map(str::trim).collect();
        if values.len() != if alpha { 4 } else { 3 } {
            return None;
        }
        let channel = |s: &str| s.parse::<u8>().ok().map(u32::from);
        let opacity = if alpha {
            values[3].parse::<f32>().ok()?
        } else {
            1.
        };
        if !opacity.is_finite() || !(0. ..=1.).contains(&opacity) {
            return None;
        }
        Some(Self::new(
            channel(values[0])? << 16 | channel(values[1])? << 8 | channel(values[2])?,
            opacity,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn css_inputs_preserve_transparency_and_reject_incomplete_edits() {
        for input in [
            "#",
            "#12",
            "#+fffff",
            "#１２３４５６",
            "rgba(0,0,0,NaN)",
            "rgba(0,0,0,1.1)",
            "rgb(256,0,0)",
            "rgb(1,2)",
        ] {
            assert!(Color::parse(input).is_none(), "{input}");
        }
        assert_eq!(Color::parse("#abc"), Some(Color::new(0xaabbcc, 1.)));
        assert_eq!(Color::parse("#1230"), Some(Color::new(0x112233, 0.)));
        assert_eq!(
            Color::parse("#12345680"),
            Some(Color::new(0x123456, 128. / 255.))
        );
        for color in [
            Color::new(0x123456, 1.),
            Color::new(0, 0.3),
            Color::new(0xffffff, 0.),
        ] {
            assert_eq!(Color::parse(&color.css()), Some(color));
        }
    }
}

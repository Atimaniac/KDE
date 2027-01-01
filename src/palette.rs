//! The colours of everything Delfin draws: COSMIC's, or what was chosen in
//! Settings › Personalization › Customize theme. One place for the windows
//! (`ui/theme.slint`), the header bars (`shell/deco.rs`) and Windows' own title
//! bars (`shell/frames.rs`).

/// Chosen instead of COSMIC's own, for the light or the dark mode (0xRRGGBB).
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Own {
    pub accent: Option<u32>,
    /// Of windows; of cards, lists and fields on them.
    pub bg: Option<u32>,
    pub card: Option<u32>,
    pub text: Option<u32>,
}

impl Own {
    /// As it stands in the settings: `63d0df,-,-,-`.
    pub fn write(&self) -> String {
        [self.accent, self.bg, self.card, self.text].map(|c| c.map_or("-".into(), |c| format!("{c:06x}"))).join(",")
    }

    pub fn read(s: &str) -> Own {
        let mut c = s.split(',').map(hex);
        let mut next = || c.next().flatten();
        Own { accent: next(), bg: next(), card: next(), text: next() }
    }
}

/// `#63d0df`, `63d0df`, with two more digits for how see-through it is (left out), or `#abc`.
pub fn hex(s: &str) -> Option<u32> {
    let s = s.trim().trim_start_matches('#');
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match s.len() {
        3 => s.chars().try_fold(0, |v, c| Some(v << 8 | c.to_digit(16)? * 17)),
        6 | 8 => u32::from_str_radix(&s[..6], 16).ok(),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Palette {
    pub dark: bool,
    pub accent: u32,
    /// Text on the accent colour.
    pub bright: u32,
    pub bg: u32,
    pub card: u32,
    /// The selected row of a list, something pressed.
    pub chosen: u32,
    pub line: u32,
    pub text: u32,
    pub dim: u32,
    /// Over the glass.
    pub mist: u32,
}

impl Default for Palette {
    fn default() -> Self {
        Palette::new(true, 0x63d0df, Own::default())
    }
}

pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let c = |s: u32| ((a >> s & 255) as f32 * (1.0 - t) + (b >> s & 255) as f32 * t).round() as u32;
    c(16) << 16 | c(8) << 8 | c(0)
}

/// How bright it looks: 0 to 1.
pub fn luminance(c: u32) -> f32 {
    let part = |s: u32| {
        let v = (c >> s & 255) as f32 / 255.0;
        if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
}

pub fn contrast(a: u32, b: u32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// A tint as COSMIC takes it: the colour of the text, but as light or dark as it must be to be read.
fn readable(tint: u32, on: u32) -> u32 {
    let end = if contrast(0xffffff, on) >= contrast(0, on) { 0xffffff } else { 0 };
    (0..=20).map(|i| mix(tint, end, i as f32 / 20.0)).find(|c| contrast(*c, on) >= 9.0).unwrap_or(end)
}

impl Palette {
    pub fn new(dark: bool, preset: u32, own: Own) -> Palette {
        let accent = own.accent.unwrap_or(preset);
        let usual = if dark {
            Palette { dark, accent, bright: 0, bg: 0x1b1b1b, card: 0x2e2e2e, chosen: 0x4a4a4a, line: 0x444444, text: 0xe7e7e7, dim: 0x9e9e9e, mist: 0x14141c }
        } else {
            Palette { dark, accent, bright: 0xffffff, bg: 0xd7d7d7, card: 0xf5f5f5, chosen: 0xdedede, line: 0xb0b0b0, text: 0x121212, dim: 0x484848, mist: 0xf4f4fa }
        };
        let mut p = usual;
        if own.accent.is_some() {
            p.bright = if contrast(0, accent) >= contrast(0xffffff, accent) { 0 } else { 0xffffff };
        }
        if let Some(bg) = own.bg {
            (p.bg, p.mist) = (bg, bg);
        }
        if own.bg.is_some() || own.text.is_some() {
            p.text = own.text.map_or_else(|| readable(usual.text, p.bg), |t| readable(t, p.bg));
            p.dim = mix(p.text, p.bg, if dark { 0.36 } else { 0.27 });
        }
        if own.bg.is_some() {
            // As far from it as COSMIC's are from COSMIC's.
            p.card = if dark { mix(p.bg, p.text, 0.093) } else { mix(p.bg, 0xffffff, 0.75) };
            p.chosen = if dark { mix(p.bg, p.text, 0.23) } else { mix(p.bg, 0xffffff, 0.18) };
            p.line = mix(p.bg, p.text, 0.2);
        }
        if let Some(card) = own.card {
            p.card = card;
            p.chosen = mix(card, p.text, if dark { 0.15 } else { 0.1 });
            p.line = mix(card, p.text, if dark { 0.13 } else { 0.25 });
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usual_colours_stay() {
        let p = Palette::new(true, 0x63d0df, Own::default());
        assert_eq!((p.bg, p.card, p.text, p.accent, p.bright), (0x1b1b1b, 0x2e2e2e, 0xe7e7e7, 0x63d0df, 0));
        assert_eq!(Palette::new(false, 0x00525a, Own::default()).bright, 0xffffff);
    }

    #[test]
    fn own_colours_can_be_read() {
        for bg in [0x000000, 0x242324, 0x1e1e2e, 0x2d3b2f, 0xfaf4ed, 0xffffff, 0x808080] {
            for text in [None, Some(0xffe6c0), Some(0x202020), Some(0x3366ff)] {
                let p = Palette::new(luminance(bg) < 0.2, 0xff9f1c, Own { bg: Some(bg), text, ..Own::default() });
                assert!(contrast(p.text, p.bg) >= 4.5, "{bg:06x} {text:?}: {:06x}", p.text);
            }
        }
        assert_eq!(Palette::new(true, 0, Own { accent: Some(0xffe000), ..Own::default() }).bright, 0);
        assert_eq!(Palette::new(true, 0, Own { accent: Some(0x202080), ..Own::default() }).bright, 0xffffff);
    }

    #[test]
    fn written_and_read() {
        let o = Own { accent: Some(0xff9f1c), bg: None, card: Some(0x313031), text: None };
        assert_eq!(o.write(), "ff9f1c,-,313031,-");
        assert_eq!(Own::read(&o.write()), o);
        assert_eq!((hex("#abc"), hex("#11223344"), hex("red"), hex("-"), hex("żżż")), (Some(0xaabbcc), Some(0x112233), None, None, None));
    }
}

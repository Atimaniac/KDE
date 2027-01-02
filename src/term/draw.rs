//! Draws a terminal into a picture: letters with Windows' own text drawing, the
//! signs that lines and bars are made of by hand, so that they meet without gaps.

use super::vt::*;
use crate::palette::{contrast, mix, Palette};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::*;

/// What is drawn in the 16 colours that programs name, and the rest.
#[derive(Clone, PartialEq)]
pub struct Colours {
    pub text: u32,
    pub bg: u32,
    pub chosen: u32,
    pub found: u32,
    pub accent: u32,
    pub bright: u32,
    named: [u32; 16],
}

const DARK: [u32; 16] = [
    0x2b2b2b, 0xff7b76, 0x74c68c, 0xe5b454, 0x74aaff, 0xcf92f2, 0x5fc9d8, 0xc8c8c8, 0x7f7f7f, 0xffa39d, 0x95dfa9, 0xf7d06f, 0xa0c6ff, 0xe3b5ff, 0x8de6f2, 0xf4f4f4,
];
const LIGHT: [u32; 16] = [
    0x1c1c1c, 0xa11f1f, 0x1b6a36, 0x775000, 0x1a4f9f, 0x772a98, 0x00595f, 0xbdbdbd, 0x5f5f5f, 0x8a0d16, 0x0d5527, 0x5f3f00, 0x0e3d85, 0x5f1a80, 0x00474d, 0xf4f4f4,
];

impl Colours {
    pub fn new(p: &Palette) -> Colours {
        let found = if p.dark { 0xe5b454 } else { 0xf0c040 };
        Colours { text: p.text, bg: p.bg, chosen: mix(p.bg, p.accent, 0.38), found: mix(p.bg, found, 0.45), accent: p.accent, bright: p.bright, named: if p.dark { DARK } else { LIGHT } }
    }

    /// With a scheme of its own instead of the colours of the theme.
    pub fn with(p: &Palette, s: &super::prefs::Scheme) -> Colours {
        let found = if crate::palette::luminance(s.bg) < 0.3 { 0xe5b454 } else { 0xf0c040 };
        Colours { text: s.text, bg: s.bg, chosen: mix(s.bg, p.accent, 0.38), found: mix(s.bg, found, 0.45), named: s.named, ..Colours::new(p) }
    }

    fn of(&self, n: u8) -> u32 {
        match n {
            0..=15 => self.named[n as usize],
            16..=231 => {
                let n = n as u32 - 16;
                let step = |v: u32| if v == 0 { 0 } else { 55 + 40 * v };
                step(n / 36) << 16 | step(n / 6 % 6) << 8 | step(n % 6)
            }
            _ => (8 + 10 * (n as u32 - 232)) * 0x010101,
        }
    }

    /// The colours of a cell: letters, background.
    fn pair(&self, c: &Cell) -> (u32, u32) {
        let pick = |i: Ink, usual: u32| match i {
            Ink::Usual => usual,
            Ink::Number(n) => self.of(n),
            Ink::Rgb([r, g, b]) => (r as u32) << 16 | (g as u32) << 8 | b as u32,
        };
        let (mut fg, mut bg) = (pick(c.fg, self.text), pick(c.bg, self.bg));
        // White on the light theme, black on the dark one: programs don't know which it is.
        if matches!(c.fg, Ink::Number(0..=15)) && c.bg == Ink::Usual && c.look & INVERSE == 0 && contrast(fg, bg) < 2.2 {
            fg = mix(fg, self.text, 0.6);
        }
        if c.look & INVERSE != 0 {
            (fg, bg) = (bg, fg);
        }
        if c.look & DIM != 0 {
            fg = mix(fg, bg, 0.4);
        }
        if c.look & HIDDEN != 0 {
            fg = bg;
        }
        (fg, bg)
    }
}

/// A sign as it is to be drawn.
#[derive(Clone, Copy, PartialEq)]
struct Spot {
    c: char,
    mark: char,
    fg: u32,
    bg: u32,
    look: u8,
}

/// The cursor on a row: where, how wide, its shape; None: hollow (the window is not in use).
#[derive(Clone, Copy, PartialEq)]
struct Here(usize, usize, Option<Shape>);

/// The font of a terminal, in all its looks.
pub struct Font {
    fonts: [HFONT; 4],
    pub w: usize,
    pub h: usize,
    /// Where letters stand, from the top.
    base: usize,
}

impl Font {
    /// `size`: in pixels.
    pub fn new(name: &str, size: f32) -> Font {
        let face = crate::shell::win::wide(name);
        let make = |bold: bool, slant: bool| unsafe {
            CreateFontW(-(size.round().max(6.0) as i32), 0, 0, 0, if bold { 700 } else { 400 }, slant as u32, 0, 0, 1, 0, 0, ANTIALIASED_QUALITY as u32, 0x31, face.as_ptr())
        };
        let fonts = [make(false, false), make(true, false), make(false, true), make(true, true)];
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let old = SelectObject(dc, fonts[0] as _);
            let mut m: TEXTMETRICW = std::mem::zeroed();
            GetTextMetricsW(dc, &mut m);
            let mut s = SIZE { cx: 0, cy: 0 };
            GetTextExtentPoint32W(dc, [b'M' as u16].as_ptr(), 1, &mut s);
            SelectObject(dc, old);
            DeleteDC(dc);
            // A little air between the lines.
            let air = (m.tmHeight as f32 * 0.08).round() as usize;
            Font { fonts, w: (s.cx as usize).max(1), h: m.tmHeight.max(1) as usize + air, base: m.tmAscent as usize + air / 2 }
        }
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        self.fonts.iter().for_each(|f| unsafe {
            DeleteObject(*f as _);
        });
    }
}

/// What else is seen besides the text.
pub struct View<'a> {
    /// The first line that is seen (counted from the oldest).
    pub top: usize,
    pub chosen: &'a dyn Fn(usize, usize) -> bool,
    /// 0 no, 1 found, 2 the one of them.
    pub found: &'a dyn Fn(usize, usize) -> u8,
    /// Underlined: a link under the mouse.
    pub link: &'a dyn Fn(usize, usize) -> bool,
    pub active: bool,
}

pub struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    pub w: usize,
    pub h: usize,
    /// What is on it.
    rows: Vec<(Vec<Spot>, Option<Here>)>,
    clean: bool,
    /// The same for the window: the one it has and the one before, which is free again,
    /// each with the lines (of pixels) that are out of date in it.
    pictures: [(slint::SharedPixelBuffer<slint::Rgb8Pixel>, Vec<(usize, usize)>); 2],
    now: usize,
}

impl Canvas {
    pub fn new(w: usize, h: usize) -> Canvas {
        let (w, h) = (w.max(1), h.max(1));
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w as i32, biHeight: -(h as i32), biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            let old = SelectObject(dc, bitmap as _);
            SetBkMode(dc, TRANSPARENT as _);
            SetTextAlign(dc, TA_BASELINE);
            Canvas { dc, bitmap, old, bits: bits as *mut u32, w, h, rows: Vec::new(), clean: false, pictures: [(); 2].map(|_| (slint::SharedPixelBuffer::new(w as u32, h as u32), vec![(0, h)])), now: 0 }
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        if self.bits.is_null() {
            return &mut [];
        }
        unsafe { std::slice::from_raw_parts_mut(self.bits, self.w * self.h) }
    }

    fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, c: u32) {
        let (all_w, all_h) = (self.w, self.h);
        let px = self.pixels();
        if px.is_empty() {
            return;
        }
        for y in y.min(all_h)..(y + h).min(all_h) {
            px[y * all_w + x.min(all_w)..y * all_w + (x + w).min(all_w)].fill(c);
        }
    }

    fn out_of_date(&mut self, from: usize, to: usize) {
        let all = self.h;
        for p in &mut self.pictures {
            // (One that isn't asked for keeps no endless list.)
            if p.1.len() > 200 {
                p.1 = vec![(0, all)];
            }
            p.1.push((from, to));
        }
    }

    /// Everything is drawn anew next time (another font, other colours).
    pub fn forget(&mut self) {
        self.rows.clear();
        self.clean = false;
    }

    /// Draw what changed; false when nothing did.
    pub fn draw(&mut self, t: &Term, f: &Font, c: &Colours, v: &View) -> bool {
        let mut any = !self.clean;
        if !self.clean {
            self.fill(0, 0, self.w, self.h, c.bg);
            self.clean = true;
            self.out_of_date(0, self.h);
        }
        let (cx, cy) = t.cursor();
        let blank = (Vec::new(), None);
        self.rows.resize(t.h, blank);
        for y in 0..t.h {
            let at = v.top + y;
            let Some(l) = t.line(at) else { continue };
            let here = (t.shown && at == t.past() + cy).then(|| {
                let on_tail = l.cells.get(cx).is_some_and(|c| c.look & TAIL != 0) && cx > 0;
                let x = cx - on_tail as usize;
                let wide = l.cells.get(x + 1).is_some_and(|c| c.look & TAIL != 0);
                Here(x, 1 + wide as usize, v.active.then_some(t.shape))
            });
            let block = here.filter(|h| h.2 == Some(Shape::Block));
            // (Lines of the history keep the width they had.)
            let spots: Vec<Spot> = (0..t.w)
                .map(|x| {
                    let cell = l.cells.get(x).copied().unwrap_or_default();
                    let (mut fg, mut bg) = c.pair(&cell);
                    let mut look = cell.look & (BOLD | ITALIC | UNDER | STRUCK | TAIL);
                    match (v.found)(at, x) {
                        0 => {}
                        1 => (fg, bg) = (c.text, c.found),
                        _ => (fg, bg) = (c.bright, c.accent),
                    }
                    if (v.chosen)(at, x) {
                        bg = c.chosen;
                        if contrast(fg, bg) < 2.5 {
                            fg = c.text;
                        }
                    }
                    if (v.link)(at, x) {
                        look |= UNDER;
                        fg = c.accent;
                    }
                    if block.is_some_and(|b| (b.0..b.0 + b.1).contains(&x)) {
                        (fg, bg) = (c.bg, c.text);
                    }
                    Spot { c: cell.c, mark: cell.mark, fg, bg, look }
                })
                .collect();
            if self.rows[y].0 != spots || self.rows[y].1 != here {
                self.row(y, &spots, here, f, c);
                self.rows[y] = (spots, here);
                self.out_of_date(y * f.h, (y + 1) * f.h);
                any = true;
            }
        }
        unsafe { GdiFlush() };
        any
    }

    fn row(&mut self, y: usize, s: &[Spot], here: Option<Here>, f: &Font, c: &Colours) {
        let top = y * f.h;
        let mut x = 0;
        while x < s.len() {
            let n = s[x..].iter().take_while(|o| o.bg == s[x].bg).count();
            self.fill(x * f.w, top, n * f.w, f.h, s[x].bg);
            x += n;
        }
        // ---- letters, as many at once as look alike
        let mut x = 0;
        while x < s.len() {
            let a = s[x];
            if a.c == ' ' && a.mark == '\0' || a.look & TAIL != 0 {
                x += 1;
                continue;
            }
            if self.sign(a.c, x * f.w, top, f, a.fg, a.bg) {
                x += 1;
                continue;
            }
            let looks = |l: u8| l & (BOLD | ITALIC);
            let (mut text, mut steps): (Vec<u16>, Vec<i32>) = (Vec::new(), Vec::new());
            let from = x;
            while let Some(o) = s.get(x).filter(|o| o.fg == a.fg && looks(o.look) == looks(a.look) && !by_hand(o.c)) {
                if o.look & TAIL != 0 {
                    if let Some(n) = steps.iter_mut().rev().find(|n| **n > 0) {
                        *n += f.w as i32;
                    }
                } else {
                    let mut b = [0u16; 2];
                    let (c, mark) = together(o.c, o.mark);
                    // (What moves comes after what stands: a sign's width belongs to its last part.)
                    for (i, u) in c.encode_utf16(&mut b).iter().enumerate() {
                        text.push(*u);
                        steps.push(if i == 0 { f.w as i32 } else { 0 });
                    }
                    if mark != '\0' {
                        for u in mark.encode_utf16(&mut b) {
                            text.push(*u);
                            steps.push(0);
                        }
                    }
                }
                x += 1;
            }
            let font = f.fonts[(a.look & BOLD != 0) as usize + 2 * (a.look & ITALIC != 0) as usize];
            let clip = RECT { left: (from * f.w) as i32, top: top as i32, right: (x * f.w) as i32, bottom: (top + f.h) as i32 };
            unsafe {
                SelectObject(self.dc, font as _);
                SetTextColor(self.dc, a.fg >> 16 & 255 | a.fg & 0xff00 | (a.fg & 255) << 16);
                ExtTextOutW(self.dc, clip.left, (top + f.base) as i32, ETO_CLIPPED, &clip, text.as_ptr(), text.len() as u32, steps.as_ptr());
            }
        }
        unsafe { GdiFlush() };
        // ---- lines under and through, and the cursor
        let thick = (f.h / 16).max(1);
        for (x, o) in s.iter().enumerate() {
            if o.look & UNDER != 0 {
                self.fill(x * f.w, top + (f.base + thick + 1).min(f.h - thick), f.w, thick, o.fg);
            }
            if o.look & STRUCK != 0 {
                self.fill(x * f.w, top + f.base * 2 / 3, f.w, thick, o.fg);
            }
        }
        if let Some(Here(x, n, shape)) = here {
            let (x, w, line) = (x * f.w, n * f.w, (f.h / 10).max(2));
            match shape {
                Some(Shape::Block) => {}
                Some(Shape::Under) => self.fill(x, top + f.h - line, w, line, c.text),
                Some(Shape::Bar) => self.fill(x, top, line, f.h, c.text),
                None => {
                    self.fill(x, top, w, 1, c.text);
                    self.fill(x, top + f.h - 1, w, 1, c.text);
                    self.fill(x, top, 1, f.h, c.text);
                    self.fill(x + w - 1, top, 1, f.h, c.text);
                }
            }
        }
    }

    /// Lines and blocks; false when it is none of them.
    fn sign(&mut self, c: char, x: usize, y: usize, f: &Font, fg: u32, bg: u32) -> bool {
        if !by_hand(c) {
            return false;
        }
        unsafe { GdiFlush() };
        let (w, h, n) = (f.w, f.h, c as u32);
        let part = |of: usize, n: usize| (of * n + 4) / 8;
        match n {
            0x2500..=0x257f => self.lines(n, x, y, f, fg, bg),
            0x2580 => self.fill(x, y, w, part(h, 4), fg),
            0x2581..=0x2588 => {
                let k = part(h, n as usize - 0x2580).max(1);
                self.fill(x, y + h - k, w, k, fg);
            }
            0x2589..=0x258f => self.fill(x, y, part(w, 0x2590 - n as usize).max(1), h, fg),
            0x2590 => self.fill(x + part(w, 4), y, w - part(w, 4), h, fg),
            0x2591..=0x2593 => self.fill(x, y, w, h, mix(bg, fg, (n - 0x2590) as f32 * 0.25)),
            0x2594 => self.fill(x, y, w, part(h, 1).max(1), fg),
            0x2595 => self.fill(x + w - part(w, 1).max(1), y, part(w, 1).max(1), h, fg),
            _ => {
                // Quarters: upper left 1, upper right 2, lower left 4, lower right 8.
                let q = [4u8, 8, 1, 13, 9, 7, 11, 2, 6, 14][(n - 0x2596) as usize];
                let (mw, mh) = (part(w, 4), part(h, 4));
                for (bit, px, py, pw, ph) in [(1, 0, 0, mw, mh), (2, mw, 0, w - mw, mh), (4, 0, mh, mw, h - mh), (8, mw, mh, w - mw, h - mh)] {
                    if q & bit != 0 {
                        self.fill(x + px, y + py, pw, ph, fg);
                    }
                }
            }
        }
        true
    }

    fn lines(&mut self, n: u32, x: usize, y: usize, f: &Font, fg: u32, bg: u32) {
        let (w, h) = (f.w as i32, f.h as i32);
        let thin = (f.h as i32 / 16).max(1);
        let a = ARMS[(n - 0x2500) as usize];
        let arm = |i: u32| (a >> (2 * i) & 3) as i32;
        let (up, right, down, left) = (arm(0), arm(1), arm(2), arm(3));
        // The middle line.
        let (mx, my) = ((w - thin) / 2, (h - thin) / 2);
        if (0x256d..=0x2570).contains(&n) {
            return self.arc(n, x, y, f, fg, bg);
        }
        let mut rect = |x0: i32, y0: i32, x1: i32, y1: i32| {
            let (x0, y0, x1, y1) = (x0.max(0), y0.max(0), x1.min(w), y1.min(h));
            if x1 > x0 && y1 > y0 {
                self.fill(x + x0 as usize, y + y0 as usize, (x1 - x0) as usize, (y1 - y0) as usize, fg);
            }
        };
        // How far the two of a double line are from the middle.
        let off = thin.max(1) + (thin + 1) / 2;
        let dashes = match n {
            0x2504..=0x2507 => 3,
            0x2508..=0x250b => 4,
            0x254c..=0x254f => 2,
            _ => 0,
        };
        if dashes > 0 {
            let (long, across) = if left > 0 { (w, false) } else { (h, true) };
            let t = if left.max(up) == 2 { thin * 2 } else { thin };
            for i in 0..dashes {
                let (a, b) = (long * i / dashes, long * (i + 1) / dashes);
                let (a, b) = (a + (b - a) / 4, b - (b - a) / 4);
                if across { rect((w - t) / 2, a, (w - t) / 2 + t, b) } else { rect(a, (h - t) / 2, b, (h - t) / 2 + t) }
            }
            return;
        }
        // Each arm from its edge to the middle. `before`, `after`: the arms across it.
        // `m`: the middle of its thickness; `c`: that of its length.
        let mut one = |kind: i32, before: i32, after: i32, m: i32, c: i32, end: i32, across: bool| {
            let far = end > 0;
            let mut put = |at: i32, t: i32, from: i32| {
                let (a, b) = if far { (from, end) } else { (0, from + thin) };
                if across { rect(at, a, at + t, b) } else { rect(a, at, b, at + t) }
            };
            let sign = if far { 1 } else { -1 };
            match kind {
                1 | 2 => {
                    let t = if kind == 2 { thin * 2 } else { thin };
                    // To the near one of a double line, or well into a thick one.
                    let from = match (before, after) {
                        (3, 3) => c + sign * off,
                        (3, _) | (_, 3) => c - sign * off,
                        (2, _) | (_, 2) => c - if far { thin / 2 } else { -(thin + 1) / 2 },
                        _ => c,
                    };
                    put(m - (t - thin) / 2, t, from);
                }
                3 => {
                    for (s, same, other) in [(-1, before, after), (1, after, before)] {
                        let from = if same == 3 { c + sign * off } else if other == 3 { c - sign * off } else { c };
                        put(m + s * off, thin, from);
                    }
                }
                _ => {}
            }
        };
        one(right, up, down, my, mx, w, false);
        one(left, up, down, my, mx, 0, false);
        one(down, left, right, mx, my, h, true);
        one(up, left, right, mx, my, 0, true);
    }

    /// The round corners ╭ ╮ ╯ ╰.
    fn arc(&mut self, n: u32, x: usize, y: usize, f: &Font, fg: u32, bg: u32) {
        let (w, h) = (f.w as f32, f.h as f32);
        let thin = (f.h as i32 / 16).max(1) as f32;
        let (mx, my) = (((w - thin) / 2.0).floor() + thin / 2.0, ((h - thin) / 2.0).floor() + thin / 2.0);
        let (right, down) = (matches!(n, 0x256d | 0x2570), matches!(n, 0x256d | 0x256e));
        let r = (w / 2.0).min(h / 2.0);
        let (sx, sy) = (if right { 1.0 } else { -1.0 }, if down { 1.0 } else { -1.0 });
        let (all_w, all_h) = (self.w, self.h);
        let px = self.pixels();
        for j in 0..f.h {
            for i in 0..f.w {
                // Seen so that the arms go right and down.
                let (u, v) = ((i as f32 + 0.5 - mx) * sx, (j as f32 + 0.5 - my) * sy);
                let d = if u >= r { v.abs() } else if v >= r { u.abs() } else { (((u - r).powi(2) + (v - r).powi(2)).sqrt() - r).abs() };
                let on = (thin / 2.0 + 0.5 - d).clamp(0.0, 1.0);
                if on > 0.0 && (u > -thin && v > -thin) && x + i < all_w && y + j < all_h && !px.is_empty() {
                    px[(y + j) * all_w + x + i] = mix(bg, fg, on);
                }
            }
        }
    }

    /// The picture for the window.
    pub fn image(&mut self) -> slint::Image {
        let (w, h) = (self.w, self.h);
        if !self.pictures[self.now].1.is_empty() && !self.bits.is_null() {
            self.now ^= 1;
            let from = unsafe { std::slice::from_raw_parts(self.bits, w * h) };
            let (picture, lines) = &mut self.pictures[self.now];
            let lines = std::mem::take(lines);
            let to = picture.make_mut_slice();
            for (a, b) in lines {
                let part = a.min(h) * w..b.min(h) * w;
                for (to, p) in to[part.clone()].iter_mut().zip(&from[part]) {
                    *to = slint::Rgb8Pixel { r: (p >> 16) as u8, g: (p >> 8) as u8, b: *p as u8 };
                }
            }
        }
        slint::Image::from_rgb8(self.pictures[self.now].0.clone())
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap as _);
            DeleteDC(self.dc);
        }
    }
}

/// A letter and its accent as one sign, where there is such a one.
fn together(c: char, mark: char) -> (char, char) {
    if mark == '\0' {
        return (c, mark);
    }
    let from: Vec<u16> = [c, mark].iter().collect::<String>().encode_utf16().collect();
    let mut to = [0u16; 8];
    let n = unsafe { windows_sys::Win32::Globalization::NormalizeString(windows_sys::Win32::Globalization::NormalizationC, from.as_ptr(), from.len() as i32, to.as_mut_ptr(), to.len() as i32) };
    let mut one = char::decode_utf16(to[..n.clamp(0, 8) as usize].iter().copied()).flatten();
    match (one.next(), one.next()) {
        (Some(c), None) => (c, '\0'),
        _ => (c, mark),
    }
}

fn by_hand(c: char) -> bool {
    matches!(c as u32, 0x2500..=0x2570 | 0x2574..=0x259f)
}

/// The lines U+2500 to U+257F are made of: up, right, down, left, two bits each:
/// 0 none, 1 thin, 2 thick, 3 double.
#[rustfmt::skip]
const ARMS: [u8; 128] = [
    0x44, 0x88, 0x11, 0x22, 0x44, 0x88, 0x11, 0x22, 0x44, 0x88, 0x11, 0x22, 0x14, 0x18, 0x24, 0x28,
    0x50, 0x90, 0x60, 0xa0, 0x05, 0x09, 0x06, 0x0a, 0x41, 0x81, 0x42, 0x82, 0x15, 0x19, 0x16, 0x25,
    0x26, 0x1a, 0x29, 0x2a, 0x51, 0x91, 0x52, 0x61, 0x62, 0x92, 0xa1, 0xa2, 0x54, 0x94, 0x58, 0x98,
    0x64, 0xa4, 0x68, 0xa8, 0x45, 0x85, 0x49, 0x89, 0x46, 0x86, 0x4a, 0x8a, 0x55, 0x95, 0x59, 0x99,
    0x56, 0x65, 0x66, 0x96, 0x5a, 0xa5, 0x69, 0x9a, 0xa9, 0xa6, 0x6a, 0xaa, 0x44, 0x88, 0x11, 0x22,
    0xcc, 0x33, 0x1c, 0x34, 0x3c, 0xd0, 0x70, 0xf0, 0x0d, 0x07, 0x0f, 0xc1, 0x43, 0xc3, 0x1d, 0x37,
    0x3f, 0xd1, 0x73, 0xf3, 0xdc, 0x74, 0xfc, 0xcd, 0x47, 0xcf, 0xdd, 0x77, 0xff, 0x14, 0x50, 0x41,
    0x05, 0x00, 0x00, 0x00, 0x40, 0x01, 0x04, 0x10, 0x80, 0x02, 0x08, 0x20, 0x48, 0x21, 0x84, 0x12,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_meet() {
        // Every sign with an arm to an edge touches that edge in its middle.
        let f = Font { fonts: [null_mut(); 4], w: 9, h: 19, base: 14 };
        for n in (0x2500..=0x257fu32).filter(|n| !matches!(n, 0x2504..=0x250b | 0x254c..=0x254f | 0x2571..=0x2573)) {
            let mut c = Canvas::new(9, 19);
            assert!(c.sign(char::from_u32(n).unwrap(), 0, 0, &f, 0xffffff, 0));
            let px = c.pixels().to_vec();
            let some = |v: Vec<u32>| v.iter().any(|p| *p != 0);
            let sides = [px[..9].to_vec(), (0..19).map(|y| px[y * 9 + 8]).collect(), px[18 * 9..].to_vec(), (0..19).map(|y| px[y * 9]).collect()];
            for (i, s) in sides.into_iter().enumerate() {
                let arm = ARMS[(n - 0x2500) as usize] >> (2 * i) & 3;
                assert_eq!(some(s), arm != 0, "U+{n:x}, side {i}");
            }
        }
    }

    #[test]
    fn accents() {
        assert_eq!((together('e', '\u{301}'), together('x', '\u{301}'), together('a', '\0')), (('é', '\0'), ('x', '\u{301}'), ('a', '\0')));
    }

    /// The two pictures that take turns are both right.
    #[test]
    fn pictures_keep_up() {
        let f = Font::new("DejaVu Sans Mono", 12.0);
        let c = Colours::new(&Palette::new(true, 0x63d0df, Default::default()));
        let (mut t, no) = (Term::new(12, 4), |_: usize, _: usize| false);
        let mut p = Canvas::new(12 * f.w, 4 * f.h);
        for i in 0..9 {
            t.feed(format!("\x1b[{};1H\x1b[4{}mab{i}", i % 4 + 1, i % 8).as_bytes());
            p.draw(&t, &f, &c, &View { top: 0, chosen: &no, found: &|_, _| 0, link: &no, active: i % 2 == 0 });
            let b = p.image().to_rgb8().unwrap();
            let same = b.as_slice().iter().zip(p.pixels().iter()).all(|(a, p)| (a.r as u32) << 16 | (a.g as u32) << 8 | a.b as u32 == p & 0xff_ffff);
            assert!(same, "picture {i}");
            assert!(p.image() == p.image(), "nothing new: the same picture");
        }
    }

    #[test]
    fn colours_can_be_read() {
        for dark in [true, false] {
            let c = Colours::new(&Palette::new(dark, 0x63d0df, Default::default()));
            for n in 0..16 {
                let (fg, bg) = c.pair(&Cell { fg: Ink::Number(n), ..Cell::default() });
                assert!(contrast(fg, bg) >= 2.2, "{dark} {n}: {fg:06x} on {bg:06x}");
            }
        }
        let c = Colours::new(&Palette::new(true, 0x63d0df, Default::default()));
        assert_eq!((c.of(16), c.of(21), c.of(231), c.of(232), c.of(255)), (0, 0x0000ff, 0xffffff, 0x080808, 0xeeeeee));
    }

    /// To look at: `DELFIN_PICTURE=out.ppm` (and `DELFIN_LIGHT`).
    #[test]
    fn a_picture() {
        let Some(out) = std::env::var_os("DELFIN_PICTURE") else { return };
        let c = Colours::new(&Palette::new(std::env::var_os("DELFIN_LIGHT").is_none(), 0x63d0df, Default::default()));
        let f = Font::new("DejaVu Sans Mono", 16.0);
        let mut t = Term::new(84, 27);
        let mut s = String::new();
        for n in 0..16 {
            s += &format!("\x1b[38;5;{n}m colour{n:<2}\x1b[m{}", if n % 8 == 7 { "\r\n" } else { "" });
        }
        (0..16).for_each(|n| s += &format!("\x1b[48;5;{n}m  {n:<3}\x1b[m"));
        s += "\r\n";
        (0..84).for_each(|n| s += &format!("\x1b[48;2;{};{};{}m ", 255 - n * 3, n * 3, 128));
        s += "\x1b[m\r\n\x1b[1mbold\x1b[m \x1b[3mitalic\x1b[m \x1b[4munder\x1b[m \x1b[9mstruck\x1b[m \x1b[2mdim\x1b[m \x1b[7minverse\x1b[m \x1b[1;3;4;35mall\x1b[m zażółć gęślą jaźń e\u{301} 漢字|\r\n";
        s += "╭──────┬──────╮ ┏━━━━━━┳━━━━━━┓ ╔══════╦══════╗ ┌──┰──┐ ╒══╤══╕ ╓──╥──╖\r\n│ one  │ two  │ ┃ one  ┃ two  ┃ ║ one  ║ two  ║ │  ┃  │ │  │  │ ║  ║  ║\r\n├──────┼──────┤ ┣━━━━━━╋━━━━━━┫ ╠══════╬══════╣ ┝━━╋━━┥ ╞══╪══╡ ╟──╫──╢\r\n╰──────┴──────╯ ┗━━━━━━┻━━━━━━┛ ╚══════╩══════╝ └──┸──┘ ╘══╧══╛ ╙──╨──╜\r\n";
        s += "▁▂▃▄▅▆▇█ ▏▎▍▌▋▊▉█ ░▒▓█ ▖▗▘▙▚▛▜▝▞▟ ▀▄▀▄ ┄┄┄┅┅┅┈┈┈╌╌╌ ╱╲╳ ⣿⣷⣄ → ✓ ●\r\n";
        t.feed(s.as_bytes());
        let mut p = Canvas::new(84 * f.w, 27 * f.h);
        let no = |_: usize, _: usize| false;
        p.draw(&t, &f, &c, &View { top: 0, chosen: &|l, x| l == 4 && (2..9).contains(&x), found: &|l, x| (l == 5 && x < 3) as u8 + (l == 6 && x < 3) as u8 * 2, link: &no, active: true });
        let mut b = format!("P6 {} {} 255\n", p.w, p.h).into_bytes();
        p.pixels().iter().for_each(|v| b.extend([(v >> 16) as u8, (v >> 8) as u8, *v as u8]));
        std::fs::write(out, b).unwrap();
    }

    /// What much output costs: `DELFIN_BENCH=1 cargo test --release speed -- --nocapture`.
    #[test]
    fn speed() {
        if std::env::var_os("DELFIN_BENCH").is_none() {
            return;
        }
        let c = Colours::new(&Palette::new(true, 0x63d0df, Default::default()));
        let f = Font::new("DejaVu Sans Mono", 15.0);
        let mut t = Term::new(200, 50);
        let line = "\x1b[32mdrwxr-xr-x\x1b[0m  1 user group   4096 Jan  2 06:10 \x1b[1;34msome-folder-with-a-name\x1b[0m zażółć\r\n";
        let all = line.repeat(8 * 1024 * 1024 / line.len());
        let now = std::time::Instant::now();
        t.feed(all.as_bytes());
        println!("feed: {:.0} MB/s", all.len() as f64 / 1048576.0 / now.elapsed().as_secs_f64());
        let bytes: usize = t.history.iter().map(|l| l.cells.capacity() * std::mem::size_of::<Cell>()).sum();
        println!("history: {:.1} MB, a cell {}", bytes as f64 / 1048576.0, std::mem::size_of::<Cell>());
        let mut p = Canvas::new(200 * f.w, 50 * f.h);
        let no = |_: usize, _: usize| false;
        let draw = |t: &Term, p: &mut Canvas| {
            let now = std::time::Instant::now();
            p.draw(t, &f, &c, &View { top: t.past(), chosen: &no, found: &|_, _| 0, link: &no, active: true });
            let a = now.elapsed();
            let i = p.image();
            let b = now.elapsed();
            drop(i);
            (a.as_secs_f64() * 1000.0, b.as_secs_f64() * 1000.0)
        };
        let whole = draw(&t, &mut p);
        t.feed(b"x");
        draw(&t, &mut p);
        t.feed(b"y");
        let one = draw(&t, &mut p);
        let none = draw(&t, &mut p);
        println!("all drawn {:.2} ms, with picture {:.2}; one letter {:.2}, {:.2}; nothing {:.2}, {:.2}", whole.0, whole.1, one.0, one.1, none.0, none.1);
    }
}

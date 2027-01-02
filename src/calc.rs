//! `delfin.exe --calc`: a calculator that takes a whole expression
//! (`2·(3+4)^2`, `200+10%`, `√2`, `sin(30)`).

use crate::i18n::{lang, tr, Lang};
use crate::ui::{CalcKey, CalcLine, Calculator};
use slint::{ComponentHandle, ModelRc, SharedString, Timer, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

// ---------------------------------------------------------------- working it out

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Problem {
    /// Not finished or not understood.
    Syntax,
    DivisionByZero,
    /// No real number (√−1, ln 0), or too large.
    NoNumber,
}

struct Parser<'a> {
    s: std::iter::Peekable<std::str::Chars<'a>>,
    degrees: bool,
    depth: u32,
}

type R = Result<f64, Problem>;

const FUNCTIONS: &[&str] = &["sin", "cos", "tan", "asin", "acos", "atan", "ln", "log", "sqrt", "abs", "exp"];

impl Parser<'_> {
    fn peek(&mut self) -> Option<char> {
        while self.s.peek().is_some_and(|c| c.is_whitespace()) {
            self.s.next();
        }
        self.s.peek().copied()
    }

    fn eat(&mut self, any: &[char]) -> Option<char> {
        let c = self.peek()?;
        any.contains(&c).then(|| {
            self.s.next();
            c
        })
    }

    /// `200 + 10%` means ten percent of the 200.
    fn sum(&mut self) -> R {
        let mut v = self.product()?.0;
        while let Some(c) = self.eat(&['+', '-', '−', '–']) {
            let (mut r, percent) = self.product()?;
            if percent {
                r *= v;
            }
            v = if c == '+' { v + r } else { v - r };
        }
        Ok(v)
    }

    /// Also: was it nothing but a number of percents?
    fn product(&mut self) -> Result<(f64, bool), Problem> {
        let (mut v, mut percent) = self.signed()?;
        loop {
            if let Some(c) = self.eat(&['*', '×', '·', '/', '÷', ':']) {
                let r = self.signed()?.0;
                if matches!(c, '/' | '÷' | ':') {
                    if r == 0.0 {
                        return Err(Problem::DivisionByZero);
                    }
                    v /= r;
                } else {
                    v *= r;
                }
                percent = false;
            } else if self.peek().is_some_and(|c| c == '(' || c == 'π' || c == '√' || c.is_alphabetic()) {
                // 2π, 3(4+1)
                v *= self.power()?.0;
                percent = false;
            } else {
                return Ok((v, percent));
            }
        }
    }

    fn signed(&mut self) -> Result<(f64, bool), Problem> {
        match self.eat(&['+', '-', '−', '–']) {
            Some('+') => self.deeper(|p| p.signed()),
            Some(_) => self.deeper(|p| p.signed().map(|(v, p)| (-v, p))),
            None => self.power(),
        }
    }

    fn deeper<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, Problem>) -> Result<T, Problem> {
        self.depth += 1;
        if self.depth > 200 {
            return Err(Problem::Syntax);
        }
        let r = f(self);
        self.depth -= 1;
        r
    }

    /// `-2^2` is −4, `2^3^2` is 2^9.
    fn power(&mut self) -> Result<(f64, bool), Problem> {
        let mut v = self.atom()?;
        let mut percent = false;
        loop {
            match self.peek() {
                Some('%') => {
                    self.s.next();
                    v /= 100.0;
                    percent = true;
                }
                Some('!') => {
                    self.s.next();
                    v = factorial(v)?;
                    percent = false;
                }
                Some('²') => {
                    self.s.next();
                    v *= v;
                    percent = false;
                }
                Some('^') => {
                    self.s.next();
                    let r = self.deeper(|p| p.signed())?.0;
                    if v == 0.0 && r < 0.0 {
                        return Err(Problem::DivisionByZero);
                    }
                    v = v.powf(r);
                    percent = false;
                }
                _ => return Ok((v, percent)),
            }
        }
    }

    fn atom(&mut self) -> R {
        let Some(c) = self.peek() else { return Err(Problem::Syntax) };
        if c == '(' {
            self.s.next();
            let v = self.deeper(|p| p.sum())?;
            // A bracket left open at the end is closed there.
            if self.eat(&[')']).is_none() && self.peek().is_some() {
                return Err(Problem::Syntax);
            }
            return Ok(v);
        }
        if c == '√' {
            self.s.next();
            let v = self.deeper(|p| p.atom())?;
            return Ok(v.sqrt());
        }
        if c == 'π' {
            self.s.next();
            return Ok(std::f64::consts::PI);
        }
        if c.is_ascii_digit() || c == '.' || c == ',' {
            return self.number();
        }
        if c.is_alphabetic() {
            let mut name = String::new();
            while let Some(c) = self.s.next_if(|c| c.is_alphabetic()) {
                name.extend(c.to_lowercase());
            }
            match name.as_str() {
                "e" => return Ok(std::f64::consts::E),
                "pi" => return Ok(std::f64::consts::PI),
                _ => {}
            }
            if !FUNCTIONS.contains(&name.as_str()) {
                return Err(Problem::Syntax);
            }
            let v = self.deeper(|p| p.atom())?;
            return self.call(&name, v);
        }
        Err(Problem::Syntax)
    }

    fn call(&self, name: &str, v: f64) -> R {
        let into = |v: f64| if self.degrees { v.to_radians() } else { v };
        let out = |v: f64| if self.degrees { v.to_degrees() } else { v };
        // sin(180°) is nothing, not 1.2e-16.
        let clean = |v: f64| if v.abs() < 1e-15 { 0.0 } else { v };
        Ok(match name {
            "sin" => clean(into(v).sin()),
            "cos" => clean(into(v).cos()),
            "tan" => {
                let c = into(v).cos();
                if c.abs() < 1e-15 {
                    return Err(Problem::NoNumber);
                }
                clean(into(v).tan())
            }
            "asin" => out(v.asin()),
            "acos" => out(v.acos()),
            "atan" => out(v.atan()),
            "ln" => v.ln(),
            "log" => v.log10(),
            "sqrt" => v.sqrt(),
            "abs" => v.abs(),
            _ => v.exp(),
        })
    }

    /// `1 234,5`, `0.5`, `2e10`. Spaces between digits group thousands.
    fn number(&mut self) -> R {
        let mut t = String::new();
        let mut point = false;
        loop {
            let Some(&c) = self.s.peek() else { break };
            match c {
                '0'..='9' => t.push(c),
                '.' | ',' if !point => {
                    point = true;
                    t.push('.');
                }
                ' ' | '\u{a0}' | '\u{202f}' => {
                    let mut ahead = self.s.clone();
                    ahead.next();
                    if !ahead.peek().is_some_and(char::is_ascii_digit) {
                        break;
                    }
                }
                'e' | 'E' => {
                    // 2e10, but not 2e (two times e) or 2exp(1).
                    let mut ahead = self.s.clone();
                    ahead.next();
                    let sign = ahead.next_if(|c| *c == '-' || *c == '+');
                    if !ahead.peek().is_some_and(char::is_ascii_digit) {
                        break;
                    }
                    t.push('e');
                    if let Some(s) = sign {
                        t.push(s);
                    }
                    self.s = ahead;
                    while let Some(d) = self.s.next_if(char::is_ascii_digit) {
                        t.push(d);
                    }
                    break;
                }
                _ => break,
            }
            self.s.next();
        }
        t.parse().map_err(|_| Problem::Syntax)
    }
}

fn factorial(v: f64) -> R {
    if v < 0.0 || v.fract() != 0.0 || v > 170.0 {
        return Err(Problem::NoNumber);
    }
    Ok((1..=v as u32).map(f64::from).product())
}

pub fn work_out(s: &str, degrees: bool) -> R {
    let mut p = Parser { s: s.chars().peekable(), degrees, depth: 0 };
    let v = p.sum()?;
    if p.peek().is_some() {
        return Err(Problem::Syntax);
    }
    if v.is_finite() { Ok(v) } else { Err(Problem::NoNumber) }
}

/// For people: 12 digits that count, thousands apart, the language's decimal sign.
pub fn show(v: f64, comma: bool) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let size = v.abs().log10().floor() as i32;
    let s = if !(-9..15).contains(&size) {
        // 1.5e20
        let t = format!("{v:.11e}");
        let (m, e) = t.split_once('e').unwrap_or((&t, "0"));
        format!("{}e{e}", trim(m))
    } else {
        let t = format!("{:.*}", (11 - size).clamp(0, 20) as usize, v);
        let t = if t.contains('.') { trim(&t).to_string() } else { t };
        let (sign, t) = t.strip_prefix('-').map_or(("", t.as_str()), |r| ("−", r));
        let (whole, part) = t.split_once('.').map_or((t, ""), |(a, b)| (a, b));
        let mut g = String::new();
        for (i, c) in whole.chars().enumerate() {
            if i > 0 && (whole.len() - i) % 3 == 0 {
                g.push('\u{a0}');
            }
            g.push(c);
        }
        if part.is_empty() { format!("{sign}{g}") } else { format!("{sign}{g}.{part}") }
    };
    if comma { s.replace('.', ",") } else { s }
}

fn trim(s: &str) -> &str {
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { s }
}

// ---------------------------------------------------------------- the window

/// What a key shows, what it types ("" = something of its own), its kind.
const KEYS: &[(&str, &str, i32)] = &[
    ("°", "", 2), ("(", "(", 2), (")", ")", 2), ("π", "π", 2), ("e", "e", 2),
    ("sin", "sin(", 2), ("cos", "cos(", 2), ("tan", "tan(", 2), ("ln", "ln(", 2), ("log", "log(", 2),
    ("√", "√", 2), ("x²", "²", 2), ("xʸ", "^", 2), ("n!", "!", 2), ("%", "%", 2),
    ("7", "7", 0), ("8", "8", 0), ("9", "9", 0), ("←", "", 1), ("C", "", 1),
    ("4", "4", 0), ("5", "5", 0), ("6", "6", 0), ("×", "×", 1), ("÷", "÷", 1),
    ("1", "1", 0), ("2", "2", 0), ("3", "3", 0), ("+", "+", 1), ("−", "−", 1),
    ("0", "0", 0), ("00", "00", 0), (",", ",", 0), ("Ans", "", 2), ("=", "", 3),
];

struct Calc {
    ui: Calculator,
    lines: Rc<VecModel<CalcLine>>,
    degrees: bool,
    comma: bool,
    /// The last result, as it is (the strip shows it rounded).
    last: f64,
    /// The window shows a result: a digit starts anew, a sign goes on with it.
    fresh: bool,
}

impl Calc {
    fn edited(&mut self) {
        let mut s = self.ui.get_sum().to_string();
        // Typed behind a result: a digit starts anew, a sign goes on with it.
        if std::mem::take(&mut self.fresh) {
            let r = show(self.last, self.comma);
            if let Some(t) = s.strip_prefix(&r).filter(|t| t.starts_with(|c: char| c.is_alphanumeric() || "(√π".contains(c))) {
                s = t.to_string();
                self.set(&s.clone(), s.len());
            }
        }
        self.show(&s);
    }

    fn show(&mut self, s: &str) {
        self.ui.set_is_error(false);
        // Half typed is no mistake: nothing is shown then.
        let r = work_out(s, self.degrees).map(|v| show(v, self.comma)).unwrap_or_default();
        let plain = s.trim().chars().all(|c| c.is_ascii_digit());
        self.ui.set_result(if plain { String::new() } else { r }.into());
    }

    fn set(&mut self, s: &str, at: usize) {
        self.ui.set_sum(s.into());
        self.ui.invoke_caret(at as i32);
    }

    fn insert(&mut self, t: &str, a: usize, b: usize) {
        let s = self.ui.get_sum().to_string();
        let (mut from, mut to) = (a.min(b).min(s.len()), a.max(b).min(s.len()));
        if self.fresh && !t.starts_with(['+', '−', '×', '÷', '^', '²', '!', '%']) {
            (from, to) = (0, s.len());
        }
        let (Some(before), Some(after)) = (s.get(..from), s.get(to..)) else { return };
        let new = format!("{before}{t}{after}");
        self.set(&new, from + t.len());
        self.edited();
    }

    fn done(&mut self) {
        let s = self.ui.get_sum().trim().to_string();
        if s.is_empty() || self.fresh {
            return;
        }
        match work_out(&s, self.degrees) {
            Ok(v) => {
                let r = show(v, self.comma);
                self.lines.push(CalcLine { sum: format!("{s} =").into(), result: r.as_str().into() });
                if slint::Model::row_count(&*self.lines) > 200 {
                    self.lines.remove(0);
                }
                self.last = v;
                self.set(&r, r.len());
                self.ui.set_result("".into());
                self.fresh = true;
                let weak = self.ui.as_weak();
                Timer::single_shot(Duration::from_millis(20), move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.invoke_to_bottom();
                    }
                });
            }
            Err(e) => {
                self.ui.set_is_error(true);
                self.ui.set_result(
                    match e {
                        Problem::Syntax => tr("Something is missing or not understood"),
                        Problem::DivisionByZero => tr("Can't divide by zero"),
                        Problem::NoNumber => tr("This has no result"),
                    }
                    .into(),
                );
            }
        }
    }

    fn key(&mut self, i: usize) {
        let Some(&(name, types, _)) = KEYS.get(i) else { return };
        match name {
            "°" => {
                self.degrees = !self.degrees;
                self.show_keys();
                let s = self.ui.get_sum().to_string();
                self.show(&s);
            }
            "C" => self.clear(),
            "=" => self.done(),
            "←" => {
                let s = self.ui.get_sum().to_string();
                let cut = s.char_indices().next_back().map_or(0, |(i, _)| i);
                self.set(&s[..cut], cut);
                self.edited();
            }
            "Ans" => {
                let r = show(self.last, self.comma);
                self.ui.invoke_type(r.into());
            }
            "," => self.ui.invoke_type(if self.comma { "," } else { "." }.into()),
            _ => self.ui.invoke_type(types.into()),
        }
    }

    fn clear(&mut self) {
        self.set("", 0);
        self.fresh = false;
        self.ui.set_result("".into());
        self.ui.set_is_error(false);
    }

    fn show_keys(&self) {
        let keys: Vec<CalcKey> = KEYS
            .iter()
            .map(|&(t, _, kind)| CalcKey {
                text: match t {
                    "°" => if self.degrees { "deg" } else { "rad" },
                    "," => if self.comma { "," } else { "." },
                    t => t,
                }
                .into(),
                kind,
            })
            .collect();
        self.ui.set_keys(ModelRc::new(VecModel::from(keys)));
    }
}

pub fn run() -> Result<(), slint::PlatformError> {
    let title = tr("Calculator");
    crate::laps::since_start("main");
    let ui = Calculator::new()?;
    crate::laps::since_start("made");
    ui.set_window_title(title.into());
    ui.set_nothing(tr("Type a sum, such as 200+10%").into());
    let lines = Rc::new(VecModel::<CalcLine>::default());
    ui.set_lines(ModelRc::from(lines.clone()));
    let calc = Rc::new(RefCell::new(Calc { ui: ui.clone_strong(), lines, degrees: true, comma: lang() == Lang::Pl, last: 0.0, fresh: false }));
    calc.borrow().show_keys();

    macro_rules! on {
        ($name:ident, |$c:ident $(, $arg:ident)*| $body:expr) => {{
            let calc = calc.clone();
            ui.$name(move |$($arg),*| {
                #[allow(unused_mut)]
                let Ok(mut $c) = calc.try_borrow_mut() else { return };
                $body;
            });
        }};
    }
    on!(on_edited, |c| c.edited());
    on!(on_done, |c| c.done());
    on!(on_clear, |c| c.clear());
    on!(on_copy, |c, i| if let Some(l) = slint::Model::row_data(&*c.lines, i.max(0) as usize) {
        crate::shellops::set_text(&l.result.replace('\u{a0}', ""));
        c.ui.set_is_error(false);
        c.ui.set_result(tr("Copied").into())
    });
    {
        // The keys type through the window's field, which calls back: no borrow across that.
        let calc2 = calc.clone();
        ui.on_insert(move |t: SharedString, a, b| {
            let calc = calc2.clone();
            Timer::single_shot(Duration::ZERO, move || calc.borrow_mut().insert(&t, a.max(0) as usize, b.max(0) as usize));
        });
        on!(on_pressed, |c, i| c.key(i.max(0) as usize));
        on!(on_take, |c, i| if let Some(l) = slint::Model::row_data(&*c.lines, i.max(0) as usize) {
            c.ui.invoke_type(l.result)
        });
    }

    ui.window().set_size(slint::LogicalSize::new(360.0, 600.0));
    crate::ui::centre(ui.window(), 360.0, 600.0);
    crate::glass::dress(&ui);
    crate::laps::since_start("dressed");
    ui.show()?;
    crate::laps::since_start("shown");
    slint::Timer::single_shot(std::time::Duration::ZERO, || crate::laps::since_start("running"));
    slint::Timer::single_shot(std::time::Duration::from_millis(1), || crate::laps::since_start("drawn"));
    crate::ui::own_title_bar(&ui, title);
    ui.invoke_focus_input();
    slint::run_event_loop()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> f64 {
        work_out(s, true).unwrap_or_else(|e| panic!("{s}: {e:?}"))
    }

    #[test]
    fn sums() {
        for (s, r) in [
            ("2+2*2", 6.0),
            ("(2+2)×2", 8.0),
            ("-2^2", -4.0),
            ("2^3^2", 512.0),
            ("2^-1", 0.5),
            ("10/4", 2.5),
            ("7 − 10", -3.0),
            ("1 234,5+0.5", 1235.0),
            ("2(3+4)", 14.0),
            ("5!", 120.0),
            ("3²+1", 10.0),
            ("√16+√(9)", 7.0),
            ("2√9", 6.0),
            ("2e3", 2000.0),
            ("(1+2", 3.0),
            ("log100", 2.0),
            ("--3", 3.0),
        ] {
            assert!((v(s) - r).abs() < 1e-9, "{s} = {}", v(s));
        }
        assert!((v("2π") - std::f64::consts::TAU).abs() < 1e-12);
        assert!((v("2e") - 2.0 * std::f64::consts::E).abs() < 1e-12);
    }

    #[test]
    fn percents() {
        assert_eq!(v("200+10%"), 220.0);
        assert_eq!(v("200−10%"), 180.0);
        assert_eq!(v("200*10%"), 20.0);
        assert_eq!(v("50%"), 0.5);
        assert!((v("100+10%+10%") - 121.0).abs() < 1e-9);
    }

    #[test]
    fn angles() {
        assert!((v("sin(30)") - 0.5).abs() < 1e-12);
        assert_eq!(v("sin(180)"), 0.0);
        assert_eq!(work_out("tan(90)", true), Err(Problem::NoNumber));
        assert!((work_out("cos(π)", false).unwrap() + 1.0).abs() < 1e-12);
    }

    #[test]
    fn mistakes() {
        for s in ["", "2+", "2++", "abc", "2)", "1,2,3", "5 5 +", "()"] {
            assert!(work_out(s, true).is_err(), "{s}");
        }
        assert_eq!(work_out("1/0", true), Err(Problem::DivisionByZero));
        assert_eq!(work_out("√(-1)", true), Err(Problem::NoNumber));
        assert_eq!(work_out("200!", true), Err(Problem::NoNumber));
        assert!(work_out(&"(".repeat(5000), true).is_err());
    }

    #[test]
    fn shown() {
        assert_eq!(show(0.1 + 0.2, false), "0.3");
        assert_eq!(show(1234567.5, true), "1\u{a0}234\u{a0}567,5");
        assert_eq!(show(-1000.0, false), "−1\u{a0}000");
        assert_eq!(show(1.0 / 3.0, false), "0.333333333333");
        assert_eq!(show(1.5e20, false), "1.5e20");
        assert_eq!(show(999999999999.0, false), "999\u{a0}999\u{a0}999\u{a0}999");
        // What is shown can be worked with again.
        assert_eq!(v(&show(-1234.5, true)), -1234.5);
        assert_eq!(v(&show(1.5e20, true)), 1.5e20);
    }
}

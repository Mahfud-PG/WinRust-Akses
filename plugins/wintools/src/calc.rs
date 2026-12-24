//! Standard, scientific, programmer and unit converter modes, with history and memory.
use crate::gui::*;
use std::cell::{Cell, RefCell};
use winrust_common::t;

const FUNCS: [&str; 10] = ["sqrt", "asin", "acos", "atan", "sin", "cos", "tan", "abs", "log", "ln"];
const WORDS: [&str; 6] = ["exp", "pi", "xor", "and", "or", "e"];

/// Operators by rising precedence: or, xor, and, shifts, then + -, * /, ^, functions. Trigonometry is in degrees.
/// None = bad expression or no finite result.
pub fn eval(s: &str) -> Option<f64> {
    let s = s.replace(',', ".").replace('×', "*").replace('÷', "/").replace('−', "-");
    let s: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
    if s.len() > 1000 {
        return None; // also bounds the recursion below
    }
    let mut p = Parser { s, i: 0, depth: 0 };
    let v = p.or()?;
    (p.i == p.s.len() && v.is_finite()).then_some(v)
}

fn int(v: f64) -> Option<i64> {
    (v.fract() == 0.0 && v.abs() < 9e15).then_some(v as i64)
}

struct Parser {
    s: Vec<char>,
    i: usize,
    depth: u32,
}

impl Parser {
    fn eat(&mut self, word: &str) -> bool {
        let n = word.chars().count();
        let hit = self.s.len() >= self.i + n && self.s[self.i..self.i + n].iter().copied().eq(word.chars());
        if hit {
            self.i += n;
        }
        hit
    }
    fn or(&mut self) -> Option<f64> {
        let mut v = self.xor()?;
        while self.eat("or") || self.eat("|") {
            v = (int(v)? | int(self.xor()?)?) as f64;
        }
        Some(v)
    }
    fn xor(&mut self) -> Option<f64> {
        let mut v = self.and()?;
        while self.eat("xor") {
            v = (int(v)? ^ int(self.and()?)?) as f64;
        }
        Some(v)
    }
    fn and(&mut self) -> Option<f64> {
        let mut v = self.shift()?;
        while self.eat("and") || self.eat("&") {
            v = (int(v)? & int(self.shift()?)?) as f64;
        }
        Some(v)
    }
    fn shift(&mut self) -> Option<f64> {
        let mut v = self.sum()?;
        loop {
            let left = self.eat("<<");
            if !left && !self.eat(">>") {
                return Some(v);
            }
            let (a, n) = (int(v)?, int(self.sum()?).filter(|n| (0..63).contains(n))?);
            v = if left { a.checked_mul(1i64 << n)? } else { a >> n } as f64;
        }
    }
    fn sum(&mut self) -> Option<f64> {
        let mut v = self.product()?;
        loop {
            if self.eat("+") {
                v += self.product()?;
            } else if self.eat("-") {
                v -= self.product()?;
            } else {
                return Some(v);
            }
        }
    }
    fn product(&mut self) -> Option<f64> {
        let mut v = self.unary()?;
        loop {
            if self.eat("*") {
                v *= self.unary()?;
            } else if self.eat("/") {
                v /= self.unary()?;
            } else if self.eat("mod") {
                v %= self.unary()?;
            } else {
                return Some(v);
            }
        }
    }
    fn unary(&mut self) -> Option<f64> {
        self.depth += 1;
        if self.depth > 100 {
            return None; // a pasted wall of brackets must not overflow the stack
        }
        let v = if self.eat("-") {
            -self.unary()?
        } else if self.eat("+") {
            self.unary()?
        } else if self.eat("~") {
            !int(self.unary()?)? as f64
        } else {
            self.power()?
        };
        self.depth -= 1;
        Some(v)
    }
    fn power(&mut self) -> Option<f64> {
        let mut v = self.atom()?;
        loop {
            if self.eat("%") {
                v /= 100.0;
            } else if self.eat("!") {
                let n = int(v).filter(|n| (0..=170).contains(n))?;
                v = (1..=n).map(|i| i as f64).product();
            } else {
                break;
            }
        }
        if self.eat("^") {
            v = v.powf(self.unary()?);
        }
        Some(v)
    }
    fn atom(&mut self) -> Option<f64> {
        for f in FUNCS {
            if self.eat(f) {
                let x = self.unary()?;
                return Some(match f {
                    "sqrt" => x.sqrt(),
                    // whole multiples of 180 come out as exactly zero
                    "sin" => round(x.to_radians().sin()),
                    "cos" => round(x.to_radians().cos()),
                    "tan" if round(x.to_radians().cos()) == 0.0 => return None,
                    "tan" => round(x.to_radians().tan()),
                    "asin" => x.asin().to_degrees(),
                    "acos" => x.acos().to_degrees(),
                    "atan" => x.atan().to_degrees(),
                    "abs" => x.abs(),
                    "log" => x.log10(),
                    _ => x.ln(),
                });
            }
        }
        if self.eat("√") {
            return Some(self.unary()?.sqrt());
        }
        if self.eat("exp") {
            return Some(self.unary()?.exp());
        }
        if self.eat("pi") || self.eat("π") {
            return Some(std::f64::consts::PI);
        }
        if self.eat("e") {
            return Some(std::f64::consts::E);
        }
        if self.eat("(") {
            let v = self.or()?;
            return self.eat(")").then_some(v);
        }
        for (prefix, radix) in [("0x", 16), ("0b", 2), ("0o", 8)] {
            if self.eat(prefix) {
                let start = self.i;
                // "0xffand1": the a of "and" is not a hex digit
                while self.s.get(self.i).is_some_and(|c| c.is_digit(radix)) && !self.s[self.i..].starts_with(&['a', 'n', 'd']) {
                    self.i += 1;
                }
                return i64::from_str_radix(&self.s[start..self.i].iter().collect::<String>(), radix).ok().map(|v| v as f64);
            }
        }
        let start = self.i;
        while self.s.get(self.i).is_some_and(|c| c.is_ascii_digit() || *c == '.') {
            self.i += 1;
        }
        self.s[start..self.i].iter().collect::<String>().parse().ok()
    }
}

fn round(v: f64) -> f64 {
    (v * 1e14).round() / 1e14
}

/// What may stand in the field: digits, operators, the words the buttons write and, for programmers, hex literals.
pub fn clean(s: &str, programmer: bool) -> String {
    let mut out = String::new();
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        let mut rest = run.as_str();
        while !rest.is_empty() {
            let word = FUNCS.iter().chain(&WORDS).chain(&["mod"]).find(|w| rest.starts_with(**w));
            let first = rest.chars().next().unwrap();
            if let Some(w) = word {
                out.push_str(w);
                rest = &rest[w.len()..];
                continue;
            }
            if programmer && "abcdefxoABCDEF".contains(first) {
                out.push(first.to_ascii_lowercase());
            }
            rest = &rest[first.len_utf8()..];
        }
        run.clear();
    };
    for c in s.chars() {
        if c.is_ascii_alphabetic() {
            run.push(c);
            continue;
        }
        flush(&mut run, &mut out);
        if c.is_ascii_digit() || " .,+-*/^%()!&|~<>√×÷−π".contains(c) {
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// 15 significant digits, so 0.1+0.2 reads as 0.3. The output parses back with `eval`.
pub fn show(v: f64) -> String {
    let r: f64 = format!("{v:.14e}").parse().unwrap_or(v);
    if r != 0.0 && !(1e-9..1e15).contains(&r.abs()) {
        let s = format!("{r:e}");
        let (m, e) = s.split_once('e').unwrap();
        format!("({m}*10^{e})")
    } else {
        format!("{}", r + 0.0)
    }
}

/// The result in the four bases; empty for fractions.
fn bases(v: f64) -> String {
    int(v).map_or(String::new(), |i| format!("HEX  {i:X}\r\nDEC  {i}\r\nOCT  {i:o}\r\nBIN  {i:b}"))
}

/// (category, units as (name, size in the base unit)). Temperature is handled apart.
type Units = &'static [(&'static str, f64)];
fn categories() -> [(&'static str, Units); 6] {
    [
        (t!("Длина", "Length", tw: "長度"), &[("mm", 0.001), ("cm", 0.01), ("m", 1.0), ("km", 1000.0), ("in", 0.0254), ("ft", 0.3048), ("yd", 0.9144), ("mi", 1609.344)]),
        (t!("Масса", "Mass", tw: "質量"), &[("g", 0.001), ("kg", 1.0), ("t", 1000.0), ("oz", 0.028349523125), ("lb", 0.45359237)]),
        (t!("Данные", "Data", tw: "資料"), &[("bit", 0.125), ("B", 1.0), ("KB", 1024.0), ("MB", 1048576.0), ("GB", 1073741824.0), ("TB", 1099511627776.0)]),
        (t!("Скорость", "Speed", tw: "速度"), &[("m/s", 1.0), ("km/h", 1.0 / 3.6), ("mph", 0.44704), ("knot", 0.514444)]),
        (t!("Площадь", "Area", tw: "面積"), &[("cm²", 0.0001), ("m²", 1.0), ("ha", 10000.0), ("km²", 1e6), ("ft²", 0.09290304), ("acre", 4046.8564224)]),
        (t!("Температура", "Temperature", tw: "溫度"), &[("°C", 0.0), ("°F", 1.0), ("K", 2.0)]),
    ]
}

pub fn convert(category: usize, v: f64, from: usize, to: usize) -> f64 {
    let units = categories()[category].1;
    if category == 5 {
        let c = match from {
            0 => v,
            1 => (v - 32.0) / 1.8,
            _ => v - 273.15,
        };
        return match to {
            0 => c,
            1 => c * 1.8 + 32.0,
            _ => c + 273.15,
        };
    }
    v * units[from].1 / units[to].1
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Standard,
    Scientific,
    Programmer,
    Converter,
}

const BASE: [&str; 24] = ["(", ")", "%", "C", "sqrt", "^", "⌫", "/", "7", "8", "9", "*", "4", "5", "6", "-", "1", "2", "3", "+", "±", "0", ".", "="];
const SCI: [&str; 12] = ["sin", "cos", "tan", "asin", "acos", "atan", "ln", "log", "exp", "π", "e", "!"];
const PROG: [&str; 12] = ["A", "B", "C ", "D", "E", "F", "and", "or", "xor", "~", "<<", ">>"];
const MEMORY: [&str; 4] = ["MC", "MR", "M+", "M−"];
// control ids
const FIELD: usize = 1;
const HISTORY: usize = 2;
const BASES: usize = 3;
const CAT: usize = 4;
const FROM: usize = 5;
const TO: usize = 6;
const RESULT: usize = 7;
const KEY0: usize = 100; // BASE, then MEMORY
const EXTRA0: usize = 200; // SCI or PROG

thread_local! {
    static MODE: Cell<Mode> = const { Cell::new(Mode::Standard) };
    static STORED: Cell<f64> = const { Cell::new(0.0) };
    static MAIN_H: Cell<isize> = const { Cell::new(0) };
    static LINES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) }; // results, as the history list shows them
}

fn item(id: usize) -> HWND {
    unsafe { GetDlgItem(MAIN_H.get() as HWND, id as i32) }
}

fn put(s: &str) {
    let f = item(FIELD);
    set_text(f, s);
    let n = s.encode_utf16().count();
    send(f, EM_SETSEL, n, n as isize);
}

fn equals(h: HWND) {
    let s = text(item(FIELD));
    if s.is_empty() {
        return;
    }
    match eval(&s) {
        Some(v) => {
            let r = show(v);
            if r != s {
                let line = format!("{s} = {r}");
                send(item(HISTORY), LB_INSERTSTRING, 0, w(&line).as_ptr() as isize);
                LINES.with_borrow_mut(|l| l.insert(0, r.clone()));
            }
            put(&r);
        }
        None => info(h, t!("Не получается посчитать", "Cannot calculate that", tw: "無法計算此算式")),
    }
}

fn update() {
    let v = eval(&text(item(FIELD)));
    if MODE.get() == Mode::Programmer {
        set_text(item(BASES), &v.map_or(String::new(), bases));
    }
    if MODE.get() == Mode::Converter {
        let sel = |id| send(item(id), CB_GETCURSEL, 0, 0).max(0) as usize;
        let out = v.map_or(String::new(), |v| show(convert(sel(CAT), v, sel(FROM), sel(TO))));
        set_text(item(RESULT), &out);
    }
}

fn fill_units() {
    let c = send(item(CAT), CB_GETCURSEL, 0, 0).max(0) as usize;
    for (id, first) in [(FROM, 0), (TO, 1)] {
        send(item(id), CB_RESETCONTENT, 0, 0);
        for (name, _) in categories()[c].1 {
            send(item(id), CB_ADDSTRING, 0, w(name).as_ptr() as isize);
        }
        send(item(id), CB_SETCURSEL, first, 0);
    }
}

fn set_mode(h: HWND, mode: Mode) {
    MODE.set(mode);
    let visible = |id: usize, on: bool| unsafe { ShowWindow(item(id), if on { SW_SHOW } else { SW_HIDE }) };
    let keys = mode != Mode::Converter;
    for i in 0..BASE.len() + MEMORY.len() {
        visible(KEY0 + i, keys);
    }
    let labels: &[&str] = if mode == Mode::Programmer { &PROG } else { &SCI };
    for (i, label) in labels.iter().enumerate() {
        set_text(item(EXTRA0 + i), label.trim());
        visible(EXTRA0 + i, mode == Mode::Scientific || mode == Mode::Programmer);
    }
    visible(HISTORY, keys);
    visible(BASES, mode == Mode::Programmer);
    for id in [CAT, FROM, TO, RESULT] {
        visible(id, !keys);
    }
    let (width, height) = match mode {
        Mode::Standard => (560, 500),
        Mode::Scientific => (760, 500),
        Mode::Programmer => (760, 580),
        Mode::Converter => (440, 260),
    };
    unsafe {
        SetWindowPos(h, std::ptr::null_mut(), 0, 0, px(width), px(height), SWP_NOMOVE | SWP_NOZORDER);
        send(h, WM_SIZE, 0, 0);
        windows_sys::Win32::Graphics::Gdi::InvalidateRect(h, std::ptr::null(), 1);
    }
    update();
}

fn layout(h: HWND) {
    let (cx, cy) = client(h);
    let gap = px(4);
    let mode = MODE.get();
    place(item(FIELD), gap, gap, cx - 2 * gap, px(52));
    let mut top = px(60);
    if mode == Mode::Converter {
        place(item(CAT), gap, top, cx - 2 * gap, px(200));
        place(item(FROM), gap, top + px(34), cx / 2 - 2 * gap, px(240));
        place(item(TO), cx / 2 + gap, top + px(34), cx / 2 - 2 * gap, px(240));
        place(item(RESULT), gap, top + px(72), cx - 2 * gap, px(52));
        return;
    }
    if mode == Mode::Programmer {
        place(item(BASES), gap, top, cx - 2 * gap, px(76));
        top += px(80);
    }
    let history = px(170);
    let columns = if mode == Mode::Standard { 4 } else { 7 };
    let area = cx - history - 2 * gap;
    let (kw, kh) = (area / columns, (cy - top - gap) / 7);
    for i in 0..4 {
        place(item(KEY0 + BASE.len() + i as usize), gap + i * (area / 4), top, area / 4 - gap, kh - gap);
    }
    let left = if columns == 4 { 0 } else { 3 };
    for i in 0..24 {
        place(item(KEY0 + i as usize), gap + (left + i % 4) * kw, top + (i / 4 + 1) * kh, kw - gap, kh - gap);
    }
    for i in 0..12 {
        place(item(EXTRA0 + i as usize), gap + (i % 3) * kw, top + (i / 3 + 1) * kh, kw - gap, kh - gap);
    }
    place(item(HISTORY), cx - history, top, history - gap, cy - top - gap);
}

fn press(h: HWND, key: &str) {
    let s = text(item(FIELD));
    match key {
        "C" => put(""),
        "=" => equals(h),
        "⌫" => put(&s.chars().take(s.chars().count().saturating_sub(1)).collect::<String>()),
        "±" => put(&s.strip_prefix("-(").and_then(|r| r.strip_suffix(')')).map_or_else(|| format!("-({s})"), str::to_string)),
        "MC" => STORED.set(0.0),
        "MR" => put(&format!("{s}{}", show(STORED.get()))),
        "M+" | "M−" => {
            if let Some(v) = eval(&s) {
                STORED.set(STORED.get() + if key == "M+" { v } else { -v });
            }
        }
        k if FUNCS.contains(&k) || k == "exp" => put(&format!("{s}{k}(")),
        "A" | "B" | "C " | "D" | "E" | "F" => {
            // a hex digit starts a 0x literal when none is open
            let open = s.rfind("0x").is_some_and(|i| s[i + 2..].chars().all(|c| c.is_ascii_hexdigit()));
            put(&format!("{s}{}{}", if open { "" } else { "0x" }, key.trim().to_lowercase()));
        }
        k => put(&format!("{s}{k}")),
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            MAIN_H.set(h as isize);
            let e = ctl(h, "EDIT", "", WS_TABSTOP | (ES_RIGHT | ES_AUTOHSCROLL) as u32, WS_EX_CLIENTEDGE, FIELD);
            send(e, WM_SETFONT, font("Segoe UI", 20) as usize, 1);
            ctl(h, "LISTBOX", "", WS_VSCROLL | (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32 | WS_HSCROLL, WS_EX_CLIENTEDGE, HISTORY);
            send(item(HISTORY), LB_SETHORIZONTALEXTENT, px(600) as usize, 0);
            let b = ctl(h, "EDIT", "", (ES_MULTILINE | ES_READONLY) as u32, 0, BASES);
            send(b, WM_SETFONT, font("Consolas", 11) as usize, 1);
            for (i, k) in BASE.iter().chain(&MEMORY).enumerate() {
                let b = ctl(h, "BUTTON", k, WS_TABSTOP, 0, KEY0 + i);
                set_kind(b, if *k == "=" { KIND_ACCENT } else if i >= BASE.len() { KIND_FLAT } else { 0 });
            }
            for i in 0..12 {
                ctl(h, "BUTTON", "", WS_TABSTOP, 0, EXTRA0 + i);
            }
            let cat = ctl(h, "COMBOBOX", "", WS_TABSTOP | CBS_DROPDOWNLIST as u32, 0, CAT);
            for (name, _) in categories() {
                send(cat, CB_ADDSTRING, 0, w(name).as_ptr() as isize);
            }
            send(cat, CB_SETCURSEL, 0, 0);
            for id in [FROM, TO] {
                ctl(h, "COMBOBOX", "", WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32, 0, id);
            }
            let r = ctl(h, "EDIT", "", (ES_RIGHT | ES_READONLY) as u32, WS_EX_CLIENTEDGE, RESULT);
            send(r, WM_SETFONT, font("Segoe UI", 20) as usize, 1);
            fill_units();
            menu(h, &[(t!("Режим", "Mode", tw: "模式"), &[(10, t!("Обычный\tCtrl+1", "Standard\tCtrl+1", tw: "標準\tCtrl+1")), (11, t!("Инженерный\tCtrl+2", "Scientific\tCtrl+2", tw: "工程\tCtrl+2")), (12, t!("Программист\tCtrl+3", "Programmer\tCtrl+3", tw: "程式設計師\tCtrl+3")), (13, t!("Конвертер\tCtrl+4", "Converter\tCtrl+4", tw: "單位轉換器\tCtrl+4"))])]);
        }
        WM_SIZE => layout(h),
        WM_SETFOCUS => {
            unsafe { SetFocus(item(FIELD)) };
        }
        WM_COMMAND => {
            let (id, code) = (wp & 0xffff, (wp >> 16) as u32);
            match id {
                FIELD if code == EN_CHANGE => {
                    // typed or pasted letters vanish, the caret stays where it was
                    let s = text(item(FIELD));
                    let good = clean(&s, MODE.get() == Mode::Programmer);
                    if good != s {
                        let mut end = 0u32;
                        send(item(FIELD), EM_GETSEL, 0, &mut end as *mut u32 as isize);
                        let at = (end as usize).saturating_sub(s.encode_utf16().count().saturating_sub(good.encode_utf16().count()));
                        set_text(item(FIELD), &good);
                        send(item(FIELD), EM_SETSEL, at, at as isize);
                    }
                    update();
                }
                CAT if code == CBN_SELCHANGE => {
                    fill_units();
                    update();
                }
                FROM | TO if code == CBN_SELCHANGE => update(),
                HISTORY if code == LBN_DBLCLK => {
                    let i = send(item(HISTORY), LB_GETCURSEL, 0, 0);
                    if let Some(r) = LINES.with_borrow(|l| l.get(i.max(0) as usize).cloned()) {
                        put(&r);
                    }
                }
                8 => equals(h),
                9 => put(""),
                10 => set_mode(h, Mode::Standard),
                11 => set_mode(h, Mode::Scientific),
                12 => set_mode(h, Mode::Programmer),
                13 => set_mode(h, Mode::Converter),
                i if i >= KEY0 && code == BN_CLICKED => {
                    let key = if i >= EXTRA0 {
                        if MODE.get() == Mode::Programmer { PROG[i - EXTRA0] } else { SCI[i - EXTRA0] }
                    } else {
                        BASE.iter().chain(&MEMORY).nth(i - KEY0).copied().unwrap_or("")
                    };
                    press(h, key);
                    unsafe { SetFocus(item(FIELD)) };
                    let n = text(item(FIELD)).encode_utf16().count();
                    send(item(FIELD), EM_SETSEL, n, n as isize);
                }
                _ => {}
            }
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
    0
}

pub fn run() {
    let h = window("wintools-calc", t!("Калькулятор", "Calculator", tw: "小算盤"), 560, 500, proc, MAIN, 0);
    set_mode(h, Mode::Standard);
    let ctrl = |k: u8, id| (true, k as u16, id);
    crate::gui::run(h, &[(false, VK_RETURN, 8), (false, VK_ESCAPE, 9), ctrl(b'1', 10), ctrl(b'2', 11), ctrl(b'3', 12), ctrl(b'4', 13)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_are_dropped() {
        assert_eq!(clean("2+аб3qz*(4,5)", false), "2+3*(4,5)");
        assert_eq!(clean("sqrt(9)z", false), "sqrt(9)");
        assert_eq!(clean("sin(90)+0xFF", true), "sin(90)+0xff");
        assert_eq!(clean("0xff", false), "0");
    }

    #[test]
    fn evaluates_with_precedence() {
        for (s, v) in [("1+2*3", "7"), ("0,1+0,2", "0.3"), ("-2^2", "-4"), ("2^3^2", "512"), ("sqrt(16)/2", "2"), ("50%*200", "100"), ("(1+2)×3", "9"),
            ("sin(180)", "0"), ("cos(60)", "0.5"), ("log(1000)", "3"), ("5!", "120"), ("0xff and 0x0f", "15"), ("1<<4|1", "17"), ("6 xor 3", "5"), ("7 mod 4", "3"), ("~0", "-1")] {
            assert_eq!(eval(s).map(show).as_deref(), Some(v), "{s}");
        }
        for s in ["", "1/0", "1+", "(1", "abc", "tan(90)", "1.5 and 1", "1<<99", "200!", &"(".repeat(10_000), &"√".repeat(999)] {
            assert_eq!(eval(s), None, "{s}");
        }
        let big = eval("2^70").unwrap();
        assert!((eval(&show(big)).unwrap() / big - 1.0).abs() < 1e-9);
        assert_eq!(show(convert(5, 100.0, 0, 1)), "212");
        assert_eq!(show(convert(0, 1.0, 3, 2)), "1000");
    }
}

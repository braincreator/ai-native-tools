//! SVG: данные пути `d` — структурный токенайзер и операции над
//! геометрией пути. Токенайзер и весь разбор — по грамматике, без regex.
//!
//! Синтаксис `d` — по спецификации (SVG 1.1 §8.3.1, SVG 2 «The grammar for
//! path data»):
//!   - путь начинается с `M`/`m` (иначе Err в позиции 0);
//!   - число: `знак? (цифры ("." цифры*)? | "." цифры+) показатель?`, показатель
//!     `e|E знак? цифры+`; `1e999` (бесконечность) — Err;
//!   - разделители — пробел/таб/CR/LF и не более одна запятая (`comma-wsp`);
//!     слитные формы `1.5.5`, `-1-2` — прямое следствие грамматики чисел;
//!   - флаги дуги — ровно один знак `0`/`1`, поэтому `a1 1 0 011 1` читается
//!     как `a 1 1 0 0 1 1 1` (компактные флаги);
//!   - после `Z` текущая точка — старт замкнутого подпути, следующий подпуть
//!     начинается там же (SVG 1.1 §8.3.3); первая контрольная точка `S`/`T`
//!     после `Z` — в текущей точке.
//!
//! Битый `d` — Err с позицией (байт от начала значения атрибута), файл не тронут.
//!
//! Операции (адрес — селектор, по умолчанию первый матч, хвостовой аргумент
//! `true` — все матчи):
//!   path_stats(sel[, all])                    сухой разбор: подпути, команды, габарит
//!   path_abs(sel[, all])                      относительные команды → абсолютные
//!   path_translate(sel, dx, dy[, all])
//!   path_scale(sel, sx, sy[, cx, cy][, all])
//!   path_rotate(sel, deg, cx, cy[, all])      градусы, по часовой (ось y вниз)
//!   path_fit(sel, x, y, w, h[, mode][, all])  mode: fill (по умолчанию) | contain | cover
//!   path_round(sel, n[, all])                 числа к n знакам (0..=8)
//!   viewbox_fit(sel, x, y, w, h[, all])       новый viewBox + геометрия содержимого
//!
//! Изменённый `d` печатается канонически (команда, числа через пробел), всё
//! остальное в файле — байт-в-бит. Относительные команды при преобразованиях
//! остаются относительными (линейная часть матрицы действует на приращения);
//! `H`/`V` становятся `L`, только если матрица не осевая (поворот).

use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::fmt;

use serde_json::{Value, json};

use super::html::{self, Attr, Mode, NK, Tree};
use super::{Splice, StepOut, arg_i, arg_s, arity_range, normalize};
use crate::error::{Error, Result};

// ── Модель ──────────────────────────────────────────────────────────────────

/// Команда пути.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    M,
    L,
    H,
    V,
    C,
    S,
    Q,
    T,
    A,
    Z,
}

impl Kind {
    fn of(letter: u8) -> Option<Kind> {
        Some(match letter {
            b'M' | b'm' => Kind::M,
            b'L' | b'l' => Kind::L,
            b'H' | b'h' => Kind::H,
            b'V' | b'v' => Kind::V,
            b'C' | b'c' => Kind::C,
            b'S' | b's' => Kind::S,
            b'Q' | b'q' => Kind::Q,
            b'T' | b't' => Kind::T,
            b'A' | b'a' => Kind::A,
            b'Z' | b'z' => Kind::Z,
            _ => return None,
        })
    }

    /// Чисел на один набор координат.
    pub fn arity(self) -> usize {
        match self {
            Kind::M | Kind::L | Kind::T => 2,
            Kind::H | Kind::V => 1,
            Kind::C => 6,
            Kind::S | Kind::Q => 4,
            Kind::A => 7,
            Kind::Z => 0,
        }
    }

    fn letter(self, rel: bool) -> char {
        let up = match self {
            Kind::M => 'M',
            Kind::L => 'L',
            Kind::H => 'H',
            Kind::V => 'V',
            Kind::C => 'C',
            Kind::S => 'S',
            Kind::Q => 'Q',
            Kind::T => 'T',
            Kind::A => 'A',
            Kind::Z => 'Z',
        };
        if rel { up.to_ascii_lowercase() } else { up }
    }
}

/// Одна буква команды + все её наборы чисел (неявные повторы остаются внутри
/// команды: `L 1 2 3 4` — одна команда с двумя наборами).
#[derive(Clone, Debug, PartialEq)]
pub struct Cmd {
    pub kind: Kind,
    /// Строчная (относительная) буква.
    pub rel: bool,
    pub nums: Vec<f64>,
}

impl fmt::Display for Cmd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.kind.letter(self.rel))?;
        for v in &self.nums {
            write!(f, " {}", fmt_num(*v))?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PathData {
    pub cmds: Vec<Cmd>,
}

/// Каноническая печать: команда, числа через пробел; команды через пробел.
impl fmt::Display for PathData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, c) in self.cmds.iter().enumerate() {
            if i > 0 {
                write!(f, " ")?;
            }
            write!(f, "{c}")?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathError {
    /// Байт от начала значения `d`.
    pub pos: usize,
    pub msg: String,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "position {}, {}", self.pos, self.msg)
    }
}

/// Печать числа: кратчайшая запись, круглый обратно в f64 (без показателя);
/// `-0` — как `0`.
pub fn fmt_num(v: f64) -> String {
    if v == 0.0 {
        return "0".to_string();
    }
    if v.abs() < 1e15 && v.fract() == 0.0 {
        return format!("{}", v as i64);
    }
    format!("{v}")
}

// ── Токенайзер `d` ──────────────────────────────────────────────────────────

fn is_wsp(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

fn starts_number(b: u8) -> bool {
    b.is_ascii_digit() || b == b'+' || b == b'-' || b == b'.'
}

/// Число по грамматике SVG. `None` — число не начинается или вне диапазона.
fn number(b: &[u8], i: &mut usize) -> Option<f64> {
    let s = *i;
    let mut j = s;
    if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
        j += 1;
    }
    let mut digits = 0usize;
    while j < b.len() && b[j].is_ascii_digit() {
        j += 1;
        digits += 1;
    }
    if j < b.len() && b[j] == b'.' {
        j += 1;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return None;
    }
    if j < b.len() && (b[j] == b'e' || b[j] == b'E') {
        // показатель потребляется только с цифрами
        let mut k = j + 1;
        if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
            k += 1;
        }
        let d0 = k;
        while k < b.len() && b[k].is_ascii_digit() {
            k += 1;
        }
        if k > d0 {
            j = k;
        }
    }
    let v: f64 = std::str::from_utf8(&b[s..j])
        .ok()
        .and_then(|t| t.parse().ok())?;
    if !v.is_finite() {
        return None;
    }
    *i = j;
    Some(v)
}

/// Разделитель между числами: wsp* [,] wsp*. Возвращает позицию запятой.
fn sep(b: &[u8], i: &mut usize) -> Option<usize> {
    let mut comma = None;
    while *i < b.len() && is_wsp(b[*i]) {
        *i += 1;
    }
    if *i < b.len() && b[*i] == b',' {
        comma = Some(*i);
        *i += 1;
        while *i < b.len() && is_wsp(b[*i]) {
            *i += 1;
        }
    }
    comma
}

fn shown(b: &[u8], i: usize) -> String {
    match b.get(i) {
        None => "the end of the value".to_string(),
        Some(&c) if c.is_ascii_graphic() => format!("'{}'", c as char),
        Some(_) => "a whitespace character".to_string(),
    }
}

/// Структурный токенайзер и разбор значения `d`.
///
/// Единственное исключение из правила «падающая публичная функция возвращает
/// [`crate::error::Error`]»: ошибка разбора здесь — СТРУКТУРИРОВАННАЯ часть
/// результата ([`PathError`] с байтовым смещением сбоя внутри значения `d`).
/// Вызывающий сопоставляется с ней сам — позиция сбоя нужна ему как данные
/// для сообщения об ошибке разметки, а не как сбой крейта; кода класса для
/// «вход разметки не разобрался» в [`crate::error::Error`] нет (шаг разметки
/// целиком возвращает `INPUT_APPLY` выше по стеку).
pub fn parse_d(d: &str) -> std::result::Result<PathData, PathError> {
    let b = d.as_bytes();
    let mut i = 0usize;
    let mut cmds: Vec<Cmd> = Vec::new();
    let fail = |i: usize, msg: String| PathError { pos: i, msg };
    let want_number = |b: &[u8], i: usize| format!("a number is expected, got {}", shown(b, i));
    loop {
        while i < b.len() && is_wsp(b[i]) {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let Some(kind) = Kind::of(b[i]) else {
            return Err(fail(
                i,
                format!(
                    "a path command is expected (M m L l H h V v C c S s Q q T t A a Z z), got {}",
                    shown(b, i)
                ),
            ));
        };
        if cmds.is_empty() && kind != Kind::M {
            return Err(fail(i, "the path must start with M or m".to_string()));
        }
        let rel = b[i].is_ascii_lowercase();
        i += 1;
        while i < b.len() && is_wsp(b[i]) {
            i += 1;
        }
        let ar = kind.arity();
        let mut nums: Vec<f64> = Vec::new();
        if ar > 0 {
            loop {
                if kind == Kind::A {
                    // rx ry rot флаг флаг x y: флаг — ровно один знак
                    for k in 0..7 {
                        if k == 3 || k == 4 {
                            let flag = match b.get(i) {
                                Some(b'0') => 0.0,
                                Some(b'1') => 1.0,
                                _ => {
                                    return Err(fail(
                                        i,
                                        format!("an arc flag is 0 or 1, got {}", shown(b, i)),
                                    ));
                                }
                            };
                            i += 1;
                            nums.push(flag);
                        } else {
                            nums.push(number(b, &mut i).ok_or_else(|| fail(i, want_number(b, i)))?);
                        }
                        if k < 6 {
                            sep(b, &mut i);
                        }
                    }
                } else {
                    for k in 0..ar {
                        nums.push(number(b, &mut i).ok_or_else(|| fail(i, want_number(b, i)))?);
                        if k + 1 < ar {
                            sep(b, &mut i);
                        }
                    }
                }
                let comma = sep(b, &mut i);
                if i < b.len() && starts_number(b[i]) {
                    continue; // неявный повтор набора
                }
                if let Some(p) = comma {
                    return Err(fail(p, "a comma is not between numbers".to_string()));
                }
                break;
            }
        }
        cmds.push(Cmd { kind, rel, nums });
    }
    Ok(PathData { cmds })
}

/// Числа атрибута-списка (viewBox, points): разделители wsp/запятая.
pub fn parse_numbers(s: &str) -> Result<Vec<f64>> {
    let b = s.as_bytes();
    let mut i = 0usize;
    let mut out = Vec::new();
    loop {
        sep(b, &mut i);
        if i >= b.len() {
            break;
        }
        let v = number(b, &mut i).ok_or_else(|| {
            Error::apply(format!(
                "position {i}: a number is expected, got {}",
                shown(b, i)
            ))
        })?;
        out.push(v);
    }
    Ok(out)
}

// ── Атрибут transform: структурный разбор (не regex) ────────────────────────

/// Разобрать значение `transform` в матрицу. Поддерживаются translate,
/// scale, rotate (с центром и без), matrix, skewX, skewY; функцииApply
/// применяются слева направо (каждая — поверх предыдущих).
fn parse_transform(s: &str, at: &str) -> Result<Mat> {
    let bad = |msg: &str| Error::apply(format!("{at}: the transform {msg:?} does not parse"));
    let b = s.as_bytes();
    let mut i = 0usize;
    let mut m = Mat::I;
    loop {
        sep(b, &mut i);
        if i >= b.len() {
            break;
        }
        // имя функции: буквы ASCII
        let name_s = i;
        while i < b.len() && b[i].is_ascii_alphabetic() {
            i += 1;
        }
        let name = &s[name_s..i];
        if name.is_empty() {
            return Err(bad(&s[i..s.len().min(i + 12)]));
        }
        sep(b, &mut i);
        if i >= b.len() || b[i] != b'(' {
            return Err(bad(name));
        }
        i += 1;
        let mut nums = Vec::new();
        loop {
            sep(b, &mut i);
            if i < b.len() && b[i] == b')' {
                i += 1;
                break;
            }
            if i >= b.len() {
                return Err(bad(name));
            }
            let v = number(b, &mut i).ok_or_else(|| bad(name))?;
            nums.push(v);
        }
        m = m.then(match name {
            "translate" => match nums.len() {
                1 => Mat::translation(nums[0], 0.0),
                2 => Mat::translation(nums[0], nums[1]),
                n => {
                    return Err(Error::apply(format!(
                        "{at}: transform translate takes 1 or 2 numbers, got {n}"
                    )));
                }
            },
            "scale" => match nums.len() {
                1 => Mat::scaling(nums[0], nums[0], 0.0, 0.0),
                2 => Mat::scaling(nums[0], nums[1], 0.0, 0.0),
                n => {
                    return Err(Error::apply(format!(
                        "{at}: transform scale takes 1 or 2 numbers, got {n}"
                    )));
                }
            },
            "rotate" => match nums.len() {
                1 => Mat::rotation(nums[0], 0.0, 0.0),
                3 => Mat::rotation(nums[0], nums[1], nums[2]),
                n => {
                    return Err(Error::apply(format!(
                        "{at}: transform rotate takes 1 or 3 numbers, got {n}"
                    )));
                }
            },
            "matrix" => match nums.len() {
                6 => Mat {
                    a: nums[0],
                    b: nums[1],
                    c: nums[2],
                    d: nums[3],
                    e: nums[4],
                    f: nums[5],
                },
                n => {
                    return Err(Error::apply(format!(
                        "{at}: transform matrix takes 6 numbers, got {n}"
                    )));
                }
            },
            "skewX" => match nums.len() {
                1 => {
                    let t = nums[0].to_radians().tan();
                    Mat {
                        a: 1.0,
                        b: 0.0,
                        c: t,
                        d: 1.0,
                        e: 0.0,
                        f: 0.0,
                    }
                }
                n => {
                    return Err(Error::apply(format!(
                        "{at}: transform skewX takes 1 number, got {n}"
                    )));
                }
            },
            "skewY" => match nums.len() {
                1 => {
                    let t = nums[0].to_radians().tan();
                    Mat {
                        a: 1.0,
                        b: t,
                        c: 0.0,
                        d: 1.0,
                        e: 0.0,
                        f: 0.0,
                    }
                }
                n => {
                    return Err(Error::apply(format!(
                        "{at}: transform skewY takes 1 number, got {n}"
                    )));
                }
            },
            other => return Err(bad(other)),
        });
    }
    Ok(m)
}

// ── Обход пути: текущая точка ───────────────────────────────────────────────

/// Текущая точка обхода (абсолютные координаты).
#[derive(Clone, Copy)]
struct Cur {
    x: f64,
    y: f64,
    /// старт текущего подпути (куда замыкает `Z`).
    sx: f64,
    sy: f64,
    /// команда `m` первая в пути читается как абсолютная.
    first: bool,
    /// номер набора внутри команды.
    k: usize,
}

impl Cur {
    fn new() -> Self {
        Cur {
            x: 0.0,
            y: 0.0,
            sx: 0.0,
            sy: 0.0,
            first: true,
            k: 0,
        }
    }

    /// Абсолютная цель набора `s` (относительные — от текущей точки); сдвигает
    /// текущую точку. Для `Z` возвращает старт подпути.
    fn target(&mut self, kind: Kind, rel: bool, s: &[f64]) -> (f64, f64) {
        let add = |dx: f64, dy: f64| {
            if rel {
                (self.x + dx, self.y + dy)
            } else {
                (dx, dy)
            }
        };
        let t = match kind {
            Kind::Z => (self.sx, self.sy),
            Kind::H => (if rel { self.x + s[0] } else { s[0] }, self.y),
            Kind::V => (self.x, if rel { self.y + s[0] } else { s[0] }),
            // `M` — абсолютная пара; первый в пути `m` — тоже; остальные наборы `M` — lineto
            Kind::M if self.k == 0 && (!rel || self.first) => (s[0], s[1]),
            _ => {
                let n = s.len();
                add(s[n - 2], s[n - 1])
            }
        };
        (self.x, self.y) = t;
        if kind == Kind::Z || (kind == Kind::M && self.k == 0) {
            (self.sx, self.sy) = t;
        }
        self.k += 1;
        self.first = false;
        t
    }
}

/// Наборы координат команды (`Z` — один пустой).
fn sets(cmd: &Cmd) -> Vec<&[f64]> {
    let ar = cmd.kind.arity();
    if ar == 0 {
        vec![&[]]
    } else {
        cmd.nums.chunks(ar).collect()
    }
}

/// Дописать набор к последней команде, если она из той же исходной команды
/// (`group` — индекс, с которого началась текущая исходная команда).
fn push(out: &mut Vec<Cmd>, group: usize, kind: Kind, rel: bool, nums: Vec<f64>) {
    if out.len() > group
        && let Some(last) = out.last_mut()
        && last.kind == kind
        && last.rel == rel
    {
        last.nums.extend_from_slice(&nums);
        return;
    }
    out.push(Cmd { kind, rel, nums });
}

// ── Аффинная матрица (порядок SVG: x' = a·x + c·y + e, y' = b·x + d·y + f) ──

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Mat {
    pub const I: Mat = Mat {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    pub fn translation(e: f64, f: f64) -> Mat {
        Mat { e, f, ..Mat::I }
    }

    pub fn scaling(a: f64, d: f64, e: f64, f: f64) -> Mat {
        Mat {
            a,
            d,
            e,
            f,
            ..Mat::I
        }
    }

    /// Поворот на `deg` градусов вокруг (cx, cy), по часовой (ось y вниз).
    pub fn rotation(deg: f64, cx: f64, cy: f64) -> Mat {
        let (cs, sn) = if deg.rem_euclid(90.0) == 0.0 {
            match (deg.rem_euclid(360.0) / 90.0) as i64 {
                0 => (1.0, 0.0),
                1 => (0.0, 1.0),
                2 => (-1.0, 0.0),
                _ => (0.0, -1.0),
            }
        } else {
            let (s, c) = deg.to_radians().sin_cos();
            (c, s)
        };
        Mat {
            a: cs,
            b: sn,
            c: -sn,
            d: cs,
            e: cx - cs * cx + sn * cy,
            f: cy - sn * cx - cs * cy,
        }
    }

    #[inline]
    pub fn pt(self, x: f64, y: f64) -> (f64, f64) {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }

    #[inline]
    fn vec(self, x: f64, y: f64) -> (f64, f64) {
        (self.a * x + self.c * y, self.b * x + self.d * y)
    }

    /// Композиция: применяется `self`, затем `o` (`o ∘ self`).
    fn then(self, o: Mat) -> Mat {
        Mat {
            a: o.a * self.a + o.c * self.b,
            b: o.b * self.a + o.d * self.b,
            c: o.a * self.c + o.c * self.d,
            d: o.b * self.c + o.d * self.d,
            e: o.a * self.e + o.c * self.f + o.e,
            f: o.b * self.e + o.d * self.f + o.f,
        }
    }

    /// Осевая матрица (нет поворота/скоса): b и c равны нулю.
    fn axial(self) -> bool {
        self.b == 0.0 && self.c == 0.0
    }

    /// Подобие (равномерный масштаб + поворот + сдвиг): столбцы ортогональны
    /// и равны по длине.
    fn similarity_scale(self) -> Option<f64> {
        let (n1, n2) = (
            (self.a * self.a + self.b * self.b),
            (self.c * self.c + self.d * self.d),
        );
        let dot = self.a * self.c + self.b * self.d;
        let eps = 1e-9 * n1.max(1.0);
        if n1 > eps && (n1 - n2).abs() <= eps && dot.abs() <= eps {
            Some(n1.sqrt())
        } else {
            None
        }
    }
}

// ── Дуга: центровая параметризация (SVG 1.1, F.6.5, F.6.6) ──────────────────

struct ArcCenter {
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    phi: f64,
    th1: f64,
    dth: f64,
}

impl ArcCenter {
    fn point(&self, th: f64) -> (f64, f64) {
        let (sn, cs) = self.phi.sin_cos();
        (
            self.cx + cs * self.rx * th.cos() - sn * self.ry * th.sin(),
            self.cy + sn * self.rx * th.cos() + cs * self.ry * th.sin(),
        )
    }
}

/// Дуга (абсолютные координаты: rx ry rot флаг флаг x y) → центр, углы.
/// `None` — дуга вырождена (совпадают концы или радиус 0: прямая / ничего).
fn arc_center(x1: f64, y1: f64, s: &[f64]) -> Option<ArcCenter> {
    let (x2, y2) = (s[5], s[6]);
    if x1 == x2 && y1 == y2 {
        return None;
    }
    let mut rx = s[0].abs();
    let mut ry = s[1].abs();
    if rx == 0.0 || ry == 0.0 {
        return None;
    }
    let phi = s[2].to_radians();
    let (sn, cs) = phi.sin_cos();
    let (hx, hy) = ((x1 - x2) / 2.0, (y1 - y2) / 2.0);
    let (x1p, y1p) = (cs * hx + sn * hy, -sn * hx + cs * hy);
    let lambda = x1p * x1p / (rx * rx) + y1p * y1p / (ry * ry);
    if lambda > 1.0 {
        let k = lambda.sqrt();
        rx *= k;
        ry *= k;
    }
    // co = ±√(num/den), num = rx²·ry²·(1 − Λ): считаем через 1 − Λ — без
    // сокращения больших произведений (у почти диаметральной хорды центр
    // чувствителен как √(1 − Λ), ошибка остаётся ~1e-10 вместо ~1e-8)
    let lam = x1p * x1p / (rx * rx) + y1p * y1p / (ry * ry);
    let den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    let mut co = rx * ry * ((1.0 - lam).max(0.0) / den).sqrt();
    if s[3] == s[4] {
        co = -co;
    }
    let (cxp, cyp) = (co * rx * y1p / ry, -co * ry * x1p / rx);
    let (cx, cy) = (
        cs * cxp - sn * cyp + (x1 + x2) / 2.0,
        sn * cxp + cs * cyp + (y1 + y2) / 2.0,
    );
    let th1 = ((y1p - cyp) / ry).atan2((x1p - cxp) / rx);
    let mut dth = ((-y1p - cyp) / ry).atan2((-x1p - cxp) / rx) - th1;
    if s[4] == 0.0 && dth > 0.0 {
        dth -= TAU;
    } else if s[4] == 1.0 && dth < 0.0 {
        dth += TAU;
    }
    Some(ArcCenter {
        cx,
        cy,
        rx,
        ry,
        phi,
        th1,
        dth,
    })
}

/// Лежит ли экстремум с параметром `th` на дуге.
fn in_sweep(th: f64, c: &ArcCenter) -> bool {
    let diff = (th - c.th1).rem_euclid(TAU);
    let eps = 1e-9;
    if c.dth >= 0.0 {
        diff <= c.dth + eps
    } else {
        diff - TAU >= c.dth - eps
    }
}

/// Дуга под аффинной матрицей: (rx, ry, rot°, флаг, флаг) эллипса-образа.
/// `None` — дуга вырождается в отрезок.
fn arc_affine(m: Mat, x1: f64, y1: f64, s: &[f64]) -> Option<(f64, f64, f64, f64, f64)> {
    let c = arc_center(x1, y1, s)?;
    // Образ единичной окружности: M2 = A · R(φ) · diag(rx, ry)
    let (sn, cs) = c.phi.sin_cos();
    let (p, q, r, u) = (cs * c.rx, -sn * c.ry, sn * c.rx, cs * c.ry);
    let (m11, m12) = (m.a * p + m.c * r, m.a * q + m.c * u);
    let (m21, m22) = (m.b * p + m.d * r, m.b * q + m.d * u);
    // Оси эллипса-образа — собственные векторы M2·M2ᵀ
    let (n11, n12, n22) = (
        m11 * m11 + m12 * m12,
        m11 * m21 + m12 * m22,
        m21 * m21 + m22 * m22,
    );
    let half = (n11 - n22) / 2.0;
    let root = (half * half + n12 * n12).sqrt();
    let (rx, ry) = (
        ((n11 + n22) / 2.0 + root).max(0.0).sqrt(),
        ((n11 + n22) / 2.0 - root).max(0.0).sqrt(),
    );
    let scale =
        m.a.abs()
            .max(m.b.abs())
            .max(m.c.abs())
            .max(m.d.abs())
            .max(1.0);
    if ry <= 1e-9 * scale {
        return None;
    }
    let psi = 0.5 * (2.0 * n12).atan2(n11 - n22);
    let center = m.pt(c.cx, c.cy);
    let (sp, cp) = psi.sin_cos();
    let theta = |p: (f64, f64)| -> f64 {
        let (dx, dy) = (p.0 - center.0, p.1 - center.1);
        ((-sp * dx + cp * dy) / ry).atan2((cp * dx + sp * dy) / rx)
    };
    let th1 = theta(m.pt(x1, y1));
    let fwd = (theta(m.pt(s[5], s[6])) - th1).rem_euclid(TAU);
    // середина дуги решает, которую из двух дуг между новыми концами брать
    let (mx, my) = c.point(c.th1 + c.dth / 2.0);
    let mid = (theta(m.pt(mx, my)) - th1).rem_euclid(TAU);
    let sweep = if mid <= fwd { 1.0 } else { 0.0 };
    let dth = if sweep == 1.0 { fwd } else { TAU - fwd };
    let laf = if dth > PI { 1.0 } else { 0.0 };
    Some((rx, ry, psi.to_degrees(), laf, sweep))
}

/// Дуга → кубические Безье (не более 90° на сегмент, k = 4/3·tan(α/4)).
/// Каждый кубик — `[p0, c1, c2, p3]` (8 чисел).
pub fn arc_to_cubics(p0: (f64, f64), s: &[f64]) -> Vec<[f64; 8]> {
    let Some(c) = arc_center(p0.0, p0.1, s) else {
        return Vec::new();
    };
    let n = (c.dth.abs() / FRAC_PI_2).ceil().max(1.0) as usize;
    let step = c.dth / n as f64;
    let k = 4.0 / 3.0 * (step.abs() / 4.0).tan();
    let (sn, cs) = c.phi.sin_cos();
    let deriv = |th: f64| {
        (
            cs * (-c.rx * th.sin()) - sn * (c.ry * th.cos()),
            sn * (-c.rx * th.sin()) + cs * (c.ry * th.cos()),
        )
    };
    let sgn = if step < 0.0 { -1.0 } else { 1.0 };
    let mut out = Vec::with_capacity(n);
    let mut a = c.th1;
    let mut p = c.point(a);
    for _ in 0..n {
        let b = a + step;
        let q = c.point(b);
        let (d1x, d1y) = deriv(a);
        let (d2x, d2y) = deriv(b);
        out.push([
            p.0,
            p.1,
            p.0 + sgn * k * d1x,
            p.1 + sgn * k * d1y,
            q.0 - sgn * k * d2x,
            q.1 - sgn * k * d2y,
            q.0,
            q.1,
        ]);
        a = b;
        p = q;
    }
    out
}

// ── Преобразования пути ─────────────────────────────────────────────────────

fn map_arc(m: Mat, x1: f64, y1: f64, t: (f64, f64), s: &[f64], rel: bool) -> (Kind, Vec<f64>) {
    let line = || {
        let (x, y) = if rel {
            m.vec(t.0 - x1, t.1 - y1)
        } else {
            m.pt(t.0, t.1)
        };
        (Kind::L, vec![x, y])
    };
    if m.b == 0.0 && m.c == 0.0 && m.a == m.d {
        // осевой равномерный масштаб: дуга остаётся дугой
        let (rx, ry) = ((m.a * s[0]).abs(), (m.a * s[1]).abs());
        if rx == 0.0 || ry == 0.0 {
            return line();
        }
        let (x, y) = if rel {
            m.vec(s[5], s[6])
        } else {
            m.pt(s[5], s[6])
        };
        return (Kind::A, vec![rx, ry, s[2], s[3], s[4], x, y]);
    }
    let abs = [s[0], s[1], s[2], s[3], s[4], t.0, t.1];
    match arc_affine(m, x1, y1, &abs) {
        None => line(),
        Some((rx, ry, rot, laf, sf)) => {
            let (x, y) = if rel {
                m.vec(s[5], s[6])
            } else {
                m.pt(s[5], s[6])
            };
            (Kind::A, vec![rx, ry, rot, laf, sf, x, y])
        }
    }
}

/// Аффинное преобразование с сохранением букв (относительное остаётся
/// относительным). `H`/`V` → `L` только при неосевой матрице; вырожденная дуга
/// → `L`.
fn map_path(pd: &PathData, m: Mat) -> PathData {
    let mut out: Vec<Cmd> = Vec::with_capacity(pd.cmds.len());
    let mut cur = Cur::new();
    let axis = m.b == 0.0 && m.c == 0.0;
    for cmd in &pd.cmds {
        cur.k = 0;
        let group = out.len();
        for s in sets(cmd) {
            let (x1, y1) = (cur.x, cur.y);
            let first = cur.first;
            let t = cur.target(cmd.kind, cmd.rel, s);
            let (kind, nums): (Kind, Vec<f64>) = match cmd.kind {
                Kind::Z => (Kind::Z, Vec::new()),
                Kind::H if axis => (
                    Kind::H,
                    vec![if cmd.rel {
                        m.a * s[0]
                    } else {
                        m.a * s[0] + m.e
                    }],
                ),
                Kind::V if axis => (
                    Kind::V,
                    vec![if cmd.rel {
                        m.d * s[0]
                    } else {
                        m.d * s[0] + m.f
                    }],
                ),
                Kind::A => map_arc(m, x1, y1, t, s, cmd.rel),
                Kind::H | Kind::V => {
                    // неосевая матрица: горизонтальный/вертикальный ход — прямая
                    let (x, y) = if cmd.rel {
                        m.vec(t.0 - x1, t.1 - y1)
                    } else {
                        m.pt(t.0, t.1)
                    };
                    (Kind::L, vec![x, y])
                }
                _ => {
                    // первый `m` пути — абсолютная пара
                    let start_abs = cmd.kind == Kind::M && cur.k == 1 && cmd.rel && first;
                    let mut v = Vec::with_capacity(s.len());
                    for p in s.chunks(2) {
                        let (x, y) = if cmd.rel && !start_abs {
                            m.vec(p[0], p[1])
                        } else {
                            m.pt(p[0], p[1])
                        };
                        v.push(x);
                        v.push(y);
                    }
                    (cmd.kind, v)
                }
            };
            push(&mut out, group, kind, cmd.rel, nums);
        }
    }
    PathData { cmds: out }
}

/// Относительные команды → абсолютные (`M` с несколькими парами → `M` + явные `L`).
fn to_abs(pd: &PathData) -> PathData {
    let mut out: Vec<Cmd> = Vec::with_capacity(pd.cmds.len());
    let mut c = Cur::new();
    for cmd in &pd.cmds {
        c.k = 0;
        let group = out.len();
        for (k, s) in sets(cmd).into_iter().enumerate() {
            let (px, py) = (c.x, c.y);
            let t = c.target(cmd.kind, cmd.rel, s);
            let (kind, nums): (Kind, Vec<f64>) = match cmd.kind {
                Kind::Z => (Kind::Z, Vec::new()),
                Kind::H => (Kind::H, vec![t.0]),
                Kind::V => (Kind::V, vec![t.1]),
                Kind::A => (Kind::A, vec![s[0], s[1], s[2], s[3], s[4], t.0, t.1]),
                Kind::M if k == 0 => (Kind::M, vec![t.0, t.1]),
                _ => {
                    let mut v = Vec::with_capacity(s.len());
                    for p in s.chunks(2) {
                        v.push(if cmd.rel { px + p[0] } else { p[0] });
                        v.push(if cmd.rel { py + p[1] } else { p[1] });
                    }
                    (
                        if cmd.kind == Kind::M {
                            Kind::L
                        } else {
                            cmd.kind
                        },
                        v,
                    )
                }
            };
            push(&mut out, group, kind, false, nums);
        }
    }
    PathData { cmds: out }
}

fn round_path(pd: &PathData, n: u32) -> PathData {
    let f = 10f64.powi(n as i32);
    PathData {
        cmds: pd
            .cmds
            .iter()
            .map(|c| Cmd {
                kind: c.kind,
                rel: c.rel,
                nums: c
                    .nums
                    .iter()
                    .map(|&v| {
                        let r = (v * f).round() / f;
                        if r.is_finite() { r } else { v }
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// Матрица вписывания габарита в рамку.
fn fit_matrix(bb: (f64, f64, f64, f64), f: [f64; 4], mode: &str) -> Mat {
    let (bw, bh) = (bb.2 - bb.0, bb.3 - bb.1);
    let (sx, sy) = (
        if bw > 0.0 { f[2] / bw } else { f64::INFINITY },
        if bh > 0.0 { f[3] / bh } else { f64::INFINITY },
    );
    let (a, d, e, g) = match mode {
        "contain" | "cover" => {
            // вырожденный габарит (нулевая ширина/высота) — масштаб по другой оси
            let s0 = if mode == "contain" {
                sx.min(sy)
            } else {
                sx.max(sy)
            };
            let s = if s0.is_finite() { s0 } else { sx.min(sy) };
            (
                s,
                s,
                f[0] + (f[2] - s * bw) / 2.0,
                f[1] + (f[3] - s * bh) / 2.0,
            )
        }
        _ => (
            if bw > 0.0 { sx } else { 1.0 },
            if bh > 0.0 { sy } else { 1.0 },
            f[0],
            f[1],
        ),
    };
    Mat::scaling(a, d, e - a * bb.0, g - d * bb.1)
}

// ── Абсолютный обход: спрямление и габарит ──────────────────────────────────

enum Seg {
    Move(f64, f64),
    Line(f64, f64),
    /// p1 p2 p3 (`S` — с вычисленной первой контрольной точкой).
    Cubic([f64; 6]),
    /// p1 p2 (`T` — с вычисленной контрольной точкой).
    Quad([f64; 4]),
    /// rx ry rot флаг флаг x y (абсолютные концы).
    Arc([f64; 7]),
    /// Замыкание: старт подпути.
    Close(f64, f64),
}

fn reflect(last_ctrl: Option<(f64, f64)>, px: f64, py: f64) -> (f64, f64) {
    match last_ctrl {
        Some((lx, ly)) => (2.0 * px - lx, 2.0 * py - ly),
        None => (px, py),
    }
}

fn walk(pd: &PathData) -> Vec<Seg> {
    let mut out = Vec::new();
    let mut c = Cur::new();
    let mut last_ctrl: Option<(f64, f64)> = None;
    for cmd in &pd.cmds {
        c.k = 0;
        for s in sets(cmd) {
            let (px, py) = (c.x, c.y);
            let first_set = c.k == 0;
            let t = c.target(cmd.kind, cmd.rel, s);
            let ctrl = match cmd.kind {
                Kind::M if first_set => {
                    out.push(Seg::Move(t.0, t.1));
                    None
                }
                Kind::M | Kind::L | Kind::H | Kind::V => {
                    out.push(Seg::Line(t.0, t.1));
                    None
                }
                Kind::Z => {
                    out.push(Seg::Close(t.0, t.1));
                    None
                }
                Kind::A => {
                    out.push(Seg::Arc([s[0], s[1], s[2], s[3], s[4], t.0, t.1]));
                    None
                }
                Kind::C | Kind::S | Kind::Q | Kind::T => {
                    let abs = |j: usize| {
                        if cmd.rel {
                            (px + s[j], py + s[j + 1])
                        } else {
                            (s[j], s[j + 1])
                        }
                    };
                    match cmd.kind {
                        Kind::C => {
                            let (p1, p2) = (abs(0), abs(2));
                            out.push(Seg::Cubic([p1.0, p1.1, p2.0, p2.1, t.0, t.1]));
                            Some(p2)
                        }
                        Kind::S => {
                            let p2 = abs(2);
                            let r = reflect(last_ctrl, px, py);
                            out.push(Seg::Cubic([r.0, r.1, p2.0, p2.1, t.0, t.1]));
                            Some(p2)
                        }
                        Kind::Q => {
                            let p1 = abs(0);
                            out.push(Seg::Quad([p1.0, p1.1, t.0, t.1]));
                            Some(p1)
                        }
                        _ => {
                            let r = reflect(last_ctrl, px, py);
                            out.push(Seg::Quad([r.0, r.1, t.0, t.1]));
                            Some(r)
                        }
                    }
                }
            };
            last_ctrl = ctrl;
        }
    }
    out
}

fn bez3(c: [f64; 4], t: f64) -> f64 {
    let u = 1.0 - t;
    u * u * u * c[0] + 3.0 * u * u * t * c[1] + 3.0 * u * t * t * c[2] + t * t * t * c[3]
}

/// Корни производной кубика (по одной координате) на (0, 1).
fn cubic_roots(c: [f64; 4]) -> Vec<f64> {
    let (a, b, c0) = (
        -c[0] + 3.0 * c[1] - 3.0 * c[2] + c[3],
        2.0 * (c[0] - 2.0 * c[1] + c[2]),
        c[1] - c[0],
    );
    let mut ts = Vec::new();
    if a == 0.0 {
        if b != 0.0 {
            ts.push(-c0 / b);
        }
    } else {
        let disc = b * b - 4.0 * a * c0;
        if disc >= 0.0 {
            // численно устойчивая форма
            let q = -0.5
                * if b >= 0.0 {
                    b + disc.sqrt()
                } else {
                    b - disc.sqrt()
                };
            if q == 0.0 {
                ts.push(0.0);
            } else {
                ts.push(q / a);
                ts.push(c0 / q);
            }
        }
    }
    ts.into_iter().filter(|&t| t > 0.0 && t < 1.0).collect()
}

fn quad_root(c: [f64; 3]) -> Vec<f64> {
    let den = c[0] - 2.0 * c[1] + c[2];
    if den == 0.0 {
        return Vec::new();
    }
    let t = (c[0] - c[1]) / den;
    if t > 0.0 && t < 1.0 {
        vec![t]
    } else {
        Vec::new()
    }
}

/// Габарит геометрии пути (заливка, без обводки): `(x0, y0, x1, y1)`;
/// `None` — путь пустой. Экстремумы кривых и дуг — аналитически.
pub fn bbox(pd: &PathData) -> Option<(f64, f64, f64, f64)> {
    let mut pts: Vec<(f64, f64)> = Vec::new();
    let mut p0 = (0.0, 0.0);
    for seg in walk(pd) {
        match seg {
            Seg::Move(x, y) | Seg::Line(x, y) | Seg::Close(x, y) => pts.push((x, y)),
            Seg::Cubic(p) => {
                // экстремумы по обеим координатам
                let (xs, ys) = ([p0.0, p[0], p[2], p[4]], [p0.1, p[1], p[3], p[5]]);
                for t in cubic_roots(xs).into_iter().chain(cubic_roots(ys)) {
                    pts.push((bez3(xs, t), bez3(ys, t)));
                }
                pts.push((p[4], p[5]));
            }
            Seg::Quad(p) => {
                for t in quad_root([p0.0, p[0], p[2]])
                    .into_iter()
                    .chain(quad_root([p0.1, p[1], p[3]]))
                {
                    pts.push((bez2([p0.0, p[0], p[2]], t), bez2([p0.1, p[1], p[3]], t)));
                }
                pts.push((p[2], p[3]));
            }
            Seg::Arc(s) => {
                if let Some(c) = arc_center(p0.0, p0.1, &s) {
                    let (sn, cs) = c.phi.sin_cos();
                    let (tx, ty) = ((-sn * c.ry).atan2(cs * c.rx), (cs * c.ry).atan2(sn * c.rx));
                    for th in [tx, tx + PI, ty, ty + PI] {
                        if in_sweep(th, &c) {
                            pts.push(c.point(th));
                        }
                    }
                }
                pts.push((s[5], s[6]));
            }
        }
        p0 = match seg {
            Seg::Move(x, y) | Seg::Line(x, y) | Seg::Close(x, y) => (x, y),
            Seg::Cubic(p) => (p[4], p[5]),
            Seg::Quad(p) => (p[2], p[3]),
            Seg::Arc(s) => (s[5], s[6]),
        };
    }
    let mut it = pts.into_iter();
    let (x, y) = it.next()?;
    let bb = it.fold((x, y, x, y), |b, (x, y)| {
        (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y))
    });
    Some(bb)
}

fn bez2(c: [f64; 3], t: f64) -> f64 {
    let u = 1.0 - t;
    u * u * c[0] + 2.0 * u * t * c[1] + t * t * c[2]
}

/// Спрямление: подпути → полилинии, `steps` точек на кривую/дугу.
pub fn flatten(pd: &PathData, steps: usize) -> Vec<Vec<(f64, f64)>> {
    let steps = steps.max(1);
    let mut polys: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut cur: Vec<(f64, f64)> = Vec::new();
    for seg in walk(pd) {
        match seg {
            Seg::Move(x, y) => {
                if !cur.is_empty() {
                    polys.push(std::mem::take(&mut cur));
                }
                cur.push((x, y));
            }
            Seg::Line(x, y) => cur.push((x, y)),
            Seg::Close(x, y) => {
                if let Some(&(sx, sy)) = cur.first()
                    && (x != sx || y != sy)
                {
                    cur.push((x, y));
                }
                if !cur.is_empty() {
                    polys.push(std::mem::take(&mut cur));
                }
            }
            Seg::Cubic(p) => {
                let (p0x, p0y) = cur.last().copied().unwrap_or((p[0], p[1]));
                for i in 1..=steps {
                    let t = i as f64 / steps as f64;
                    cur.push((
                        bez3([p0x, p[0], p[2], p[4]], t),
                        bez3([p0y, p[1], p[3], p[5]], t),
                    ));
                }
            }
            Seg::Quad(p) => {
                let (p0x, p0y) = cur.last().copied().unwrap_or((p[0], p[1]));
                for i in 1..=steps {
                    let t = i as f64 / steps as f64;
                    cur.push((bez2([p0x, p[0], p[2]], t), bez2([p0y, p[1], p[3]], t)));
                }
            }
            Seg::Arc(s) => {
                let start = cur.last().copied().unwrap_or((s[5], s[6]));
                match arc_center(start.0, start.1, &s) {
                    Some(c) => {
                        for i in 1..=steps {
                            let th = c.th1 + c.dth * i as f64 / steps as f64;
                            cur.push(c.point(th));
                        }
                    }
                    None => cur.push((s[5], s[6])),
                }
            }
        }
    }
    if !cur.is_empty() {
        polys.push(cur);
    }
    polys
}

// ── Операции ────────────────────────────────────────────────────────────────

pub const OPS: &[&str] = &[
    "path_stats",
    "path_abs",
    "path_translate",
    "path_scale",
    "path_rotate",
    "path_fit",
    "path_round",
    "viewbox_fit",
];

pub fn is_op(op: &str) -> bool {
    OPS.contains(&op)
}

/// Отделить хвостовой флаг `all` (последний аргумент `true` — все матчи).
fn split_all<'a>(args: &'a [Value], op: &str) -> Result<(&'a [Value], bool)> {
    match args.last() {
        Some(Value::Bool(b)) => Ok((&args[..args.len() - 1], *b)),
        Some(_) => Ok((args, false)),
        None => Err(Error::program(format!(
            "{op}: the first argument is a selector"
        ))),
    }
}

fn arg_f(args: &[Value], op: &str, k: usize) -> Result<f64> {
    args.get(k)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .ok_or_else(|| Error::program(format!("{op}: argument {k} is not a number")))
}

fn line_of(text: &str, pos: usize) -> usize {
    text[..pos].matches('\n').count() + 1
}

enum Plan {
    Abs,
    Map(Mat),
    Fit([f64; 4], &'static str),
    Round(u32),
}

/// Разобранный `d` элемента; `None` — атрибута `d` со значением нет.
fn path_of(
    tr: &Tree,
    el: u32,
    text: &str,
    op: &str,
    sel: &str,
    n: usize,
) -> Result<Option<(Attr, PathData)>> {
    let Some(k) = tr.find_attr(el, "d") else {
        return Ok(None);
    };
    let a = tr.attrs[k as usize];
    if a.val_s == html::NOVAL {
        return Ok(None);
    }
    let at = format!(
        "{op}: selector {sel:?}, match #{n}: <{}> at line {}",
        tr.name(el),
        line_of(text, tr.nodes[el as usize].s as usize)
    );
    match parse_d(&tr.attr_text(&a)) {
        Ok(pd) => Ok(Some((a, pd))),
        Err(e) => Err(Error::apply(format!("{at}: broken d data — {e}"))),
    }
}

/// Замена значения `d` канонической печатью (с самопроверкой перепечатки).
fn d_splice(a: Attr, new: &PathData, at: &str) -> Result<Splice> {
    let printed = new.to_string();
    match parse_d(&printed) {
        Ok(back) if &back == new => {}
        Ok(_) => {
            return Err(Error::apply(format!(
                "{at}: an internal error — the printed d parses differently"
            )));
        }
        Err(e) => {
            return Err(Error::apply(format!(
                "{at}: an internal error — the printed d does not parse: {e}"
            )));
        }
    }
    Ok(Splice {
        start: a.val_s as usize,
        end: a.val_e as usize,
        text: printed,
    })
}

fn stats(n: usize, el: u32, tr: &Tree, text: &str, pd: &PathData) -> Value {
    let mut subpaths = 0usize;
    let mut segments = 0usize;
    let mut prev_z = false;
    let mut by = serde_json::Map::new();
    for c in &pd.cmds {
        let slot = by
            .entry(c.kind.letter(false).to_string())
            .or_insert_with(|| json!(0));
        if let Some(count) = slot.as_u64() {
            *slot = json!(count + 1);
        }
        if c.kind == Kind::M || (prev_z && c.kind != Kind::Z) {
            subpaths += 1;
        }
        segments += if c.kind == Kind::Z {
            1
        } else {
            c.nums.len() / c.kind.arity()
        };
        prev_z = c.kind == Kind::Z;
    }
    let mut item = serde_json::Map::new();
    item.insert("n".into(), json!(n));
    item.insert(
        "line".into(),
        json!(line_of(text, tr.nodes[el as usize].s as usize)),
    );
    if let Some(k) = tr.find_attr(el, "id") {
        let a = tr.attrs[k as usize];
        if a.val_s != html::NOVAL {
            item.insert("id".into(), json!(tr.attr_text(&a)));
        }
    }
    item.insert("subpaths".into(), json!(subpaths));
    item.insert("commands".into(), json!(pd.cmds.len()));
    item.insert("segments".into(), json!(segments));
    item.insert("by_command".into(), Value::Object(by));
    item.insert(
        "bbox".into(),
        match bbox(pd) {
            Some((x0, y0, x1, y1)) => json!([x0, y0, x1 - x0, y1 - y0]),
            None => Value::Null,
        },
    );
    Value::Object(item)
}

/// Элементы, геометрия которых задана не `d`/атрибутами фигур — `viewbox_fit`
/// даёт честный отказ, пока не умеет их приводить.
const FIT_BLOCKED: &[&str] = &[
    "use",
    "image",
    "text",
    "foreignObject",
    "svg",
    "symbol",
    "pattern",
    "marker",
    "mask",
    "clipPath",
    "filter",
    "view",
];

fn check_fit_tree(
    tr: &Tree,
    el: u32,
    is_root: bool,
    op: &str,
    sel: &str,
    text: &str,
) -> Result<()> {
    let root = tr.nodes[el as usize];
    let at = format!("{op}: selector {sel:?}");
    for (id, n) in tr.nodes.iter().enumerate() {
        if n.kind != NK::Element || id == el as usize || n.s <= root.s || n.e > root.e {
            continue;
        }
        let e = id as u32;
        let name = tr.name(e);
        let line = line_of(text, n.s as usize);
        let has = |attr: &str| tr.find_attr(e, attr).is_some();
        if FIT_BLOCKED.contains(&name) {
            return Err(Error::apply(format!(
                "{at}: <{name}> at line {line} sits inside <svg> and its geometry is not set by `d`/shape attributes — refusing instead of guessing"
            )));
        }
        // transform теперь запекается в геометрию; здесь только проверяем,
        // что значение разбирается структурно (иначе — честный отказ).
        if let Some(k) = tr.find_attr(e, "transform") {
            let a = tr.attrs[k as usize];
            if a.val_s != html::NOVAL {
                let at2 = format!("{op}: selector {sel:?}, <{name}> (line {line})");
                parse_transform(&tr.attr_text(&a), &at2)?;
            }
        }
        if (name == "linearGradient" || name == "radialGradient")
            && tr
                .find_attr(e, "gradientUnits")
                .is_some_and(|k| tr.attr_text(&tr.attrs[k as usize]) == "userSpaceOnUse")
        {
            return Err(Error::apply(format!(
                "{at}: the gradient <{name}> (line {line}) is in userSpaceOnUse — refusing instead of guessing"
            )));
        }
        if !is_root && (has("clip-path") || has("mask")) {
            return Err(Error::apply(format!(
                "{at}: <{name}> (line {line}) carries a clip-path/mask outside the root — refusing instead of guessing"
            )));
        }
    }
    Ok(())
}

/// Геометрический атрибут: число или `None` (атрибута нет).
fn geo_num(tr: &Tree, el: u32, name: &str, at: &str) -> Result<Option<f64>> {
    match tr.find_attr(el, name) {
        None => Ok(None),
        Some(k) => {
            let a = tr.attrs[k as usize];
            let raw = tr.attr_text(&a);
            raw.trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .map(Some)
                .ok_or_else(|| {
                    Error::apply(format!(
                        "{at}: the attribute {name:?} is not a number: {raw:?}"
                    ))
                })
        }
    }
}

fn add_attrs(text: &str, tr: &Tree, el: u32, items: &[(String, String)]) -> Splice {
    let (ins, pad) = html::attr_insert_pos(text, &tr.nodes[el as usize]);
    let joined = items
        .iter()
        .map(|(k, v)| format!("{k}=\"{v}\""))
        .collect::<Vec<_>>()
        .join(" ");
    Splice {
        start: ins,
        end: ins,
        text: if pad { format!(" {joined}") } else { joined },
    }
}

/// Записать значение геометрического атрибута: атрибут есть — заменить число;
/// нет — добавить, если значение отличается от принятого по умолчанию (0).
fn put_geo(
    v: &mut Vec<Splice>,
    tr: &Tree,
    el: u32,
    add: &mut Vec<(String, String)>,
    name: &str,
    x: f64,
) {
    if let Some(k) = tr.find_attr(el, name) {
        let a = tr.attrs[k as usize];
        v.push(Splice {
            start: a.val_s as usize,
            end: a.val_e as usize,
            text: fmt_num(x),
        });
    } else if x != 0.0 {
        add.push((name.to_string(), fmt_num(x)));
    }
}

/// Собственный `transform` элемента (нет атрибута или пустой — тождественная).
fn own_transform(tr: &Tree, el: u32, at: &str) -> Result<Mat> {
    match tr.find_attr(el, "transform") {
        None => Ok(Mat::I),
        Some(k) => {
            let a = tr.attrs[k as usize];
            if a.val_s == html::NOVAL {
                Ok(Mat::I)
            } else {
                parse_transform(&tr.attr_text(&a), at)
            }
        }
    }
}

/// Матрица ветки `<g>`/фигуры от корня `root` (исключительно) до `el`
/// включительно: собственные и унаследованные `transform`, применённые к
/// точкам элемента.
fn chain_transform(tr: &Tree, el: u32, root: u32, at: &str) -> Result<Mat> {
    let mut m = own_transform(tr, el, at)?;
    let mut cur = tr.nodes[el as usize].parent;
    while cur != root && cur != 0 {
        m = m.then(own_transform(tr, cur, at)?);
        cur = tr.nodes[cur as usize].parent;
    }
    Ok(m)
}

/// Убрать атрибут (вместе с ведущими пробелами) — transform после запекания.
fn drop_attr(v: &mut Vec<Splice>, tr: &Tree, el: u32, name: &str) {
    if let Some(k) = tr.find_attr(el, name) {
        let a = tr.attrs[k as usize];
        v.push(Splice {
            start: a.lead as usize,
            end: html::attr_end(&a) as usize,
            text: String::new(),
        });
    }
}

/// Прямоугольник как путь. Со скруглением (rx/ry > 0) — дуги по углам
/// (по часовой, ось y вниз); радиусы зажимаются в половину стороны.
fn rect_path(x: f64, y: f64, w: f64, h: f64, rx: f64, ry: f64) -> PathData {
    let mut c: Vec<Cmd> = Vec::new();
    if rx <= 0.0 || ry <= 0.0 {
        c.extend([
            Cmd {
                kind: Kind::M,
                rel: false,
                nums: vec![x, y],
            },
            Cmd {
                kind: Kind::L,
                rel: false,
                nums: vec![x + w, y],
            },
            Cmd {
                kind: Kind::L,
                rel: false,
                nums: vec![x + w, y + h],
            },
            Cmd {
                kind: Kind::L,
                rel: false,
                nums: vec![x, y + h],
            },
            Cmd {
                kind: Kind::Z,
                rel: false,
                nums: vec![],
            },
        ]);
    } else {
        let rx = rx.min(w / 2.0);
        let ry = ry.min(h / 2.0);
        c.extend([
            Cmd {
                kind: Kind::M,
                rel: false,
                nums: vec![x + rx, y],
            },
            Cmd {
                kind: Kind::L,
                rel: false,
                nums: vec![x + w - rx, y],
            },
            Cmd {
                kind: Kind::A,
                rel: false,
                nums: vec![rx, ry, 0.0, 0.0, 1.0, x + w, y + ry],
            },
            Cmd {
                kind: Kind::L,
                rel: false,
                nums: vec![x + w, y + h - ry],
            },
            Cmd {
                kind: Kind::A,
                rel: false,
                nums: vec![rx, ry, 0.0, 0.0, 1.0, x + w - rx, y + h],
            },
            Cmd {
                kind: Kind::L,
                rel: false,
                nums: vec![x + rx, y + h],
            },
            Cmd {
                kind: Kind::A,
                rel: false,
                nums: vec![rx, ry, 0.0, 0.0, 1.0, x, y + h - ry],
            },
            Cmd {
                kind: Kind::L,
                rel: false,
                nums: vec![x, y + ry],
            },
            Cmd {
                kind: Kind::A,
                rel: false,
                nums: vec![rx, ry, 0.0, 0.0, 1.0, x + rx, y],
            },
            Cmd {
                kind: Kind::Z,
                rel: false,
                nums: vec![],
            },
        ]);
    }
    PathData { cmds: c }
}

/// Содержимое `<svg>` под матрицей нового viewBox: пути и фигуры.
/// `transform` на фигурах и вложенных `g` запекается в геометрию до
/// применения матрицы viewBox; атрибут снимается.
fn fit_contents(
    text: &str,
    tr: &Tree,
    el: u32,
    m: Mat,
    op: &str,
    sel: &str,
    v: &mut Vec<Splice>,
) -> Result<()> {
    let root = tr.nodes[el as usize];
    for (id, n) in tr.nodes.iter().enumerate() {
        if n.kind != NK::Element || id == el as usize || n.s <= root.s || n.e > root.e {
            continue;
        }
        let e = id as u32;
        let name = tr.name(e);
        let at = format!(
            "{op}: selector {sel:?}, <{name}> at line {}",
            line_of(text, n.s as usize)
        );
        // ветка transform до элемента, затем матрица нового viewBox
        let em = chain_transform(tr, e, el, &at)?;
        let t = em.then(m);
        let uniform = (t.a - t.d).abs() <= 1e-9 * t.a.abs().max(t.d.abs()).max(1.0);
        let mut add: Vec<(String, String)> = Vec::new();
        match name {
            "path" => {
                if let Some(k) = tr.find_attr(e, "d") {
                    let a = tr.attrs[k as usize];
                    if a.val_s != html::NOVAL {
                        let pd = parse_d(&tr.attr_text(&a))
                            .map_err(|er| Error::apply(format!("{at}: broken d data — {er}")))?;
                        v.push(d_splice(a, &map_path(&pd, t), &at)?);
                    }
                }
            }
            "rect" if t.axial() => {
                if tr.find_attr(e, "width").is_some() && tr.find_attr(e, "height").is_some() {
                    let (x, y) = (
                        geo_num(tr, e, "x", &at)?.unwrap_or(0.0),
                        geo_num(tr, e, "y", &at)?.unwrap_or(0.0),
                    );
                    let (w0, h0) = (
                        geo_num(tr, e, "width", &at)?.unwrap_or(0.0),
                        geo_num(tr, e, "height", &at)?.unwrap_or(0.0),
                    );
                    put_geo(v, tr, e, &mut add, "x", t.e + t.a * x);
                    put_geo(v, tr, e, &mut add, "y", t.f + t.d * y);
                    put_geo(v, tr, e, &mut add, "width", t.a * w0);
                    put_geo(v, tr, e, &mut add, "height", t.d * h0);
                }
            }
            "rect" => {
                // поворот/скос: прямоугольник → path (скругления — дугами)
                let (Some(w0), Some(h0)) = (
                    geo_num(tr, e, "width", &at)?,
                    geo_num(tr, e, "height", &at)?,
                ) else {
                    return Err(Error::apply(format!(
                        "{at}: a rect without width/height under rotation — refusing instead of guessing"
                    )));
                };
                let (x, y) = (
                    geo_num(tr, e, "x", &at)?.unwrap_or(0.0),
                    geo_num(tr, e, "y", &at)?.unwrap_or(0.0),
                );
                // rx/ry: отсутствующий равен другому (auto)
                let (rx, ry) = match (geo_num(tr, e, "rx", &at)?, geo_num(tr, e, "ry", &at)?) {
                    (None, None) => (0.0, 0.0),
                    (Some(a), None) => (a, a),
                    (None, Some(b)) => (b, b),
                    (Some(a), Some(b)) => (a, b),
                };
                let pd = map_path(&rect_path(x, y, w0, h0, rx, ry), t);
                v.push(Splice {
                    start: n.name_s as usize,
                    end: n.name_e as usize,
                    text: "path".to_string(),
                });
                if n.close_s != 0 {
                    v.push(Splice {
                        start: n.close_s as usize + 2,
                        end: n.close_e as usize - 1,
                        text: "path".to_string(),
                    });
                }
                for a in ["x", "y", "width", "height", "rx", "ry"] {
                    drop_attr(v, tr, e, a);
                }
                add.push(("d".to_string(), pd.to_string()));
            }
            "circle" => {
                if let Some(r0) = geo_num(tr, e, "r", &at)? {
                    let (cx, cy) = (
                        geo_num(tr, e, "cx", &at)?.unwrap_or(0.0),
                        geo_num(tr, e, "cy", &at)?.unwrap_or(0.0),
                    );
                    let (ncx, ncy) = t.pt(cx, cy);
                    put_geo(v, tr, e, &mut add, "cx", ncx);
                    put_geo(v, tr, e, &mut add, "cy", ncy);
                    if t.axial() && uniform {
                        put_geo(v, tr, e, &mut add, "r", t.a * r0);
                    } else if t.axial() {
                        // неоднородный масштаб: окружность → эллипс
                        v.push(Splice {
                            start: n.name_s as usize,
                            end: n.name_e as usize,
                            text: "ellipse".to_string(),
                        });
                        if n.close_s != 0 {
                            v.push(Splice {
                                start: n.close_s as usize + 2,
                                end: n.close_e as usize - 1,
                                text: "ellipse".to_string(),
                            });
                        }
                        // unwrap: ветка разбирает <ellipse r="…"> — атрибут r
                        // найден условием захода; find_attr не None
                        let a = tr.attrs[tr.find_attr(e, "r").unwrap() as usize];
                        v.push(Splice {
                            start: a.name_s as usize,
                            end: html::attr_end(&a) as usize,
                            text: format!(
                                "rx=\"{}\" ry=\"{}\"",
                                fmt_num(t.a * r0),
                                fmt_num(t.d * r0)
                            ),
                        });
                    } else if let Some(s) = t.similarity_scale() {
                        // поворот + равномерный масштаб: окружность остаётся окружностью
                        put_geo(v, tr, e, &mut add, "r", s * r0);
                    } else {
                        return Err(Error::apply(format!(
                            "{at}: a circle under a non-uniform rotation or skew — refusing instead of guessing"
                        )));
                    }
                }
            }
            "ellipse" => {
                // rx/ry: отсутствующий равен другому (auto)
                let radii = match (geo_num(tr, e, "rx", &at)?, geo_num(tr, e, "ry", &at)?) {
                    (None, None) => None,
                    (Some(a), None) => Some((a, a)),
                    (None, Some(b)) => Some((b, b)),
                    (Some(a), Some(b)) => Some((a, b)),
                };
                if let Some((rx0, ry0)) = radii {
                    let (cx, cy) = (
                        geo_num(tr, e, "cx", &at)?.unwrap_or(0.0),
                        geo_num(tr, e, "cy", &at)?.unwrap_or(0.0),
                    );
                    let (ncx, ncy) = t.pt(cx, cy);
                    put_geo(v, tr, e, &mut add, "cx", ncx);
                    put_geo(v, tr, e, &mut add, "cy", ncy);
                    if t.axial() {
                        put_geo(v, tr, e, &mut add, "rx", t.a * rx0);
                        put_geo(v, tr, e, &mut add, "ry", t.d * ry0);
                    } else if let Some(s) = t
                        .similarity_scale()
                        .filter(|s| t.b.abs() <= 1e-12 * (*s).max(t.a.abs()).max(1.0))
                    {
                        // поворот, кратный 90° (в оси y вниз): оси эллипса меняются местами
                        put_geo(v, tr, e, &mut add, "rx", s * ry0);
                        put_geo(v, tr, e, &mut add, "ry", s * rx0);
                    } else {
                        return Err(Error::apply(format!(
                            "{at}: an ellipse under an arbitrary-angle rotation or a skew — refusing instead of guessing"
                        )));
                    }
                }
            }
            "line" => {
                let get = |name: &str| geo_num(tr, e, name, &at).map(|x| x.unwrap_or(0.0));
                for name in ["x1", "y1", "x2", "y2"] {
                    let val = get(name)?;
                    let is_x = name.starts_with('x');
                    let (x, y) = if is_x { (val, 0.0) } else { (0.0, val) };
                    let (nx, ny) = t.pt(x, y);
                    put_geo(v, tr, e, &mut add, name, if is_x { nx } else { ny });
                }
            }
            "polyline" | "polygon" => {
                if let Some(k) = tr.find_attr(e, "points") {
                    let a = tr.attrs[k as usize];
                    let nums = parse_numbers(&tr.attr_text(&a))
                        .map_err(|er| Error::apply(format!("{at}: points — {er}")))?;
                    if nums.len() % 2 != 0 {
                        return Err(Error::apply(format!(
                            "{at}: points has an odd number of coordinates"
                        )));
                    }
                    let printed = nums
                        .chunks(2)
                        .map(|p| {
                            let (x, y) = t.pt(p[0], p[1]);
                            format!("{},{}", fmt_num(x), fmt_num(y))
                        })
                        .collect::<Vec<_>>()
                        .join(" ");
                    v.push(Splice {
                        start: a.val_s as usize,
                        end: a.val_e as usize,
                        text: printed,
                    });
                }
            }
            _ => {}
        }
        if !add.is_empty() {
            v.push(add_attrs(text, tr, e, &add));
        }
        // transform запечён — снять атрибут (только у геометрии и групп;
        // у прочих элементов геометрия не трогалась — атрибут остаётся)
        if matches!(
            name,
            "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "g"
        ) {
            drop_attr(v, tr, e, "transform");
        }
    }
    Ok(())
}

fn check_scale(op: &str, sx: f64, sy: f64) -> Result<()> {
    if sx == 0.0 || sy == 0.0 {
        return Err(Error::apply(format!(
            "{op}: a scale factor of 0 degenerates the geometry"
        )));
    }
    Ok(())
}

pub fn step(text: &str, op: &str, args: &[Value]) -> Result<StepOut> {
    let tr = html::parse(text, Mode::Xml)?;
    let mut v: Vec<Splice> = Vec::new();
    let mut info = None;
    match op {
        "path_stats" => {
            let (rest, all) = split_all(args, op)?;
            arity_range(rest, op, 1, 1)?;
            let sel = arg_s(rest, op, 0)?;
            let mut items = Vec::new();
            for (n, &el) in tr.find(sel, all)?.iter().enumerate() {
                if let Some((_, pd)) = path_of(&tr, el, text, op, sel, n)? {
                    items.push(stats(n, el, &tr, text, &pd));
                }
            }
            info = Some(Value::Array(items));
        }
        "path_abs" | "path_translate" | "path_scale" | "path_rotate" | "path_fit"
        | "path_round" => {
            let (rest, all) = split_all(args, op)?;
            // L0: аргументы проверяются до поиска адресов
            let sel = arg_s(rest, op, 0)?;
            let f = |k: usize| arg_f(rest, op, k);
            let plan = match op {
                "path_abs" => {
                    arity_range(rest, op, 1, 1)?;
                    Plan::Abs
                }
                "path_translate" => {
                    arity_range(rest, op, 3, 3)?;
                    Plan::Map(Mat::translation(f(1)?, f(2)?))
                }
                "path_scale" => match rest.len() {
                    3 => {
                        let (sx, sy) = (f(1)?, f(2)?);
                        check_scale(op, sx, sy)?;
                        Plan::Map(Mat::scaling(sx, sy, 0.0, 0.0))
                    }
                    5 => {
                        let (sx, sy, cx, cy) = (f(1)?, f(2)?, f(3)?, f(4)?);
                        check_scale(op, sx, sy)?;
                        Plan::Map(Mat::scaling(sx, sy, cx - sx * cx, cy - sy * cy))
                    }
                    n => {
                        return Err(Error::program(format!("{op}: arity 3 or 5, got {n}")));
                    }
                },
                "path_rotate" => {
                    arity_range(rest, op, 4, 4)?;
                    Plan::Map(Mat::rotation(f(1)?, f(2)?, f(3)?))
                }
                "path_fit" => {
                    arity_range(rest, op, 5, 6)?;
                    let frame = [f(1)?, f(2)?, f(3)?, f(4)?];
                    if frame[2] <= 0.0 || frame[3] <= 0.0 {
                        return Err(Error::apply(format!(
                            "{op}: the frame width and height must be > 0"
                        )));
                    }
                    let mode = match rest.get(5) {
                        None => "fill",
                        Some(Value::String(s)) => match s.as_str() {
                            "fill" => "fill",
                            "contain" => "contain",
                            "cover" => "cover",
                            other => {
                                return Err(Error::apply(format!(
                                    "{op}: the mode {other:?} is unknown (fill, contain, cover)"
                                )));
                            }
                        },
                        Some(_) => {
                            return Err(Error::program(format!(
                                "{op}: argument 5 is the mode as a string (fill, contain, cover)"
                            )));
                        }
                    };
                    Plan::Fit(frame, mode)
                }
                _ => {
                    arity_range(rest, op, 2, 2)?;
                    let n = arg_i(rest, op, 1)?;
                    if !(0..=8).contains(&n) {
                        return Err(Error::apply(format!(
                            "{op}: the digits after the point are 0..=8, got {n}"
                        )));
                    }
                    Plan::Round(n as u32)
                }
            };
            for (n, &el) in tr.find(sel, all)?.iter().enumerate() {
                let Some((a, pd)) = path_of(&tr, el, text, op, sel, n)? else {
                    continue;
                };
                let at = format!(
                    "{op}: selector {sel:?}, match #{n} (<{}>, line {})",
                    tr.name(el),
                    line_of(text, tr.nodes[el as usize].s as usize)
                );
                let new = match &plan {
                    Plan::Abs => to_abs(&pd),
                    Plan::Map(m) => map_path(&pd, *m),
                    Plan::Round(k) => round_path(&pd, *k),
                    // пустой путь — нечего вписывать
                    Plan::Fit(frame, mode) => match bbox(&pd) {
                        None => continue,
                        Some(bb) => map_path(&pd, fit_matrix(bb, *frame, mode)),
                    },
                };
                v.push(d_splice(a, &new, &at)?);
            }
        }
        "viewbox_fit" => {
            let (rest, all) = split_all(args, op)?;
            arity_range(rest, op, 5, 5)?;
            let sel = arg_s(rest, op, 0)?;
            let frame = [
                arg_f(rest, op, 1)?,
                arg_f(rest, op, 2)?,
                arg_f(rest, op, 3)?,
                arg_f(rest, op, 4)?,
            ];
            if frame[2] <= 0.0 || frame[3] <= 0.0 {
                return Err(Error::apply(format!(
                    "{op}: the new viewBox width and height must be > 0"
                )));
            }
            let root_el = tr
                .nodes
                .iter()
                .position(|n| n.kind == NK::Element)
                .map(|i| i as u32);
            for el in tr.find(sel, all)? {
                if tr.name(el) != "svg" {
                    return Err(Error::apply(format!(
                        "{op}: the selector {sel:?} picked <{}>, not <svg>",
                        tr.name(el)
                    )));
                }
                let node = tr.nodes[el as usize];
                let at = format!(
                    "{op}: selector {sel:?}, <svg> at line {}",
                    line_of(text, node.s as usize)
                );
                let Some(k) = tr.find_attr(el, "viewBox") else {
                    return Err(Error::apply(format!(
                        "{at}: no viewBox attribute — the area to fit is unknown"
                    )));
                };
                let va = tr.attrs[k as usize];
                let nums = parse_numbers(&tr.attr_text(&va))
                    .map_err(|er| Error::apply(format!("{at}: viewBox — {er}")))?;
                if nums.len() != 4 {
                    return Err(Error::apply(format!(
                        "{at}: viewBox expects 4 numbers, got {}",
                        nums.len()
                    )));
                }
                let (ox, oy, ow, oh) = (nums[0], nums[1], nums[2], nums[3]);
                if ow <= 0.0 || oh <= 0.0 {
                    return Err(Error::apply(format!(
                        "{at}: a viewBox with non-positive dimensions"
                    )));
                }
                check_fit_tree(&tr, el, root_el == Some(el), op, sel, text)?;
                let (a, d) = (frame[2] / ow, frame[3] / oh);
                v.push(Splice {
                    start: va.val_s as usize,
                    end: va.val_e as usize,
                    text: format!(
                        "{} {} {} {}",
                        fmt_num(frame[0]),
                        fmt_num(frame[1]),
                        fmt_num(frame[2]),
                        fmt_num(frame[3])
                    ),
                });
                let m = Mat::scaling(a, d, frame[0] - ox * a, frame[1] - oy * d);
                fit_contents(text, &tr, el, m, op, sel, &mut v)?;
            }
        }
        _ => return Err(Error::program(format!("svg: unknown operation {op:?}"))),
    }
    Ok(StepOut {
        splices: normalize(v)?,
        window: None,
        info,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply::apply_markup;
    use serde_json::json;

    const NS: &str = "http://www.w3.org/2000/svg";

    fn svg(d: &str) -> String {
        format!("<svg xmlns=\"{NS}\" viewBox=\"0 0 24 24\"><path d=\"{d}\"/></svg>")
    }

    fn run(text: &str, program: Value) -> crate::apply::ApplyOut {
        apply_markup(text, "icon.svg", program.as_array().unwrap())
            .unwrap_or_else(|e| panic!("an Ok was expected, got Err: {e}"))
    }

    fn err(text: &str, program: Value) -> String {
        apply_markup(text, "icon.svg", program.as_array().unwrap())
            .err()
            .unwrap_or_else(|| panic!("an Err was expected, got Ok"))
            .message
    }

    fn op(name: &str, args: Value) -> Value {
        json!([{ "op": name, "args": args }])
    }

    /// Значение `d` после правки файла с одним path.
    fn d_after(d: &str, program: Value) -> String {
        let out = run(&svg(d), program).new_text;
        let a = out.find("d=\"").unwrap() + 3;
        let b = out[a..].find('"').unwrap() + a;
        out[a..b].to_string()
    }

    /// Всё вне изменённых диапазонов совпадает байт-в-бит: новый текст с
    /// старыми кусками в диапазонах обязан быть равен старому.
    fn outside_equal(old: &str, new: &str, changed: &[[usize; 4]]) -> bool {
        let mut rebuilt = String::new();
        let mut np = 0usize;
        for &[os, oe, ns, ne] in changed {
            rebuilt.push_str(&new[np..ns]);
            rebuilt.push_str(&old[os..oe]);
            np = ne;
        }
        rebuilt.push_str(&new[np..]);
        rebuilt == old
    }

    // ── DG1: токенайзер ──────────────────────────────────────────────────────

    #[test]
    fn dg1_tokenizer_manual() {
        let cases: &[(&str, &str)] = &[
            // все команды, абсолютные и относительные
            (
                "M 10 10 L 20 20 H 30 V 40 C 1 2 3 4 5 6 S 7 8 9 10 Q 1 2 3 4 T 5 6 A 7 8 9 0 1 10 11 Z",
                "M 10 10 L 20 20 H 30 V 40 C 1 2 3 4 5 6 S 7 8 9 10 Q 1 2 3 4 T 5 6 A 7 8 9 0 1 10 11 Z",
            ),
            (
                "m 10 10 l 20 20 h 30 v 40 c 1 2 3 4 5 6 s 7 8 9 10 q 1 2 3 4 t 5 6 a 7 8 9 0 1 10 11 z",
                "m 10 10 l 20 20 h 30 v 40 c 1 2 3 4 5 6 s 7 8 9 10 q 1 2 3 4 t 5 6 a 7 8 9 0 1 10 11 z",
            ),
            // слитные формы
            ("M1.5.5-1-2", "M 1.5 0.5 -1 -2"),
            ("M-1-2", "M -1 -2"),
            ("M.5.5", "M 0.5 0.5"),
            ("M1.5.5L-1-2", "M 1.5 0.5 L -1 -2"),
            ("M0 0L1-2-3 4", "M 0 0 L 1 -2 -3 4"),
            ("M0,0 1,1,2,2", "M 0 0 1 1 2 2"),
            ("M 0\t0\nL\t1,\r2", "M 0 0 L 1 2"),
            // показатели
            (
                "M1e2 1E2 1e-2 +1.5e+3 -2.5E-1 5e0",
                "M 100 100 0.01 1500 -0.25 5",
            ),
            ("M5e-1.5e1", "M 0.5 5"),
            ("M1.e2 .5", "M 100 0.5"),
            ("M1E+0002 1", "M 100 1"),
            // компактные флаги дуги
            ("M0 0a1 1 0 011 1", "M 0 0 a 1 1 0 0 1 1 1"),
            (
                "M 0 0 A 25,25 -30 0,1 50,-25",
                "M 0 0 A 25 25 -30 0 1 50 -25",
            ),
            ("M 0 0 a 2 2 0 101 2", "M 0 0 a 2 2 0 1 0 1 2"),
            (
                "M 0 0 a 2 2 0 1 1 2 2 2 2 0 0 0 4 4",
                "M 0 0 a 2 2 0 1 1 2 2 2 2 0 0 0 4 4",
            ),
            (
                "M0 0a28.2 28.2 0 0 0-31.61-31.61",
                "M 0 0 a 28.2 28.2 0 0 0 -31.61 -31.61",
            ),
            // кривая после Z
            ("M0 0L10 0Z C1 1 2 2 3 3", "M 0 0 L 10 0 Z C 1 1 2 2 3 3"),
            (
                "m 0,0 c 1 1 2 2 3 3 0 0 -1 -1 -2 -2 z m 2 2 v 0 h 3 z",
                "m 0 0 c 1 1 2 2 3 3 0 0 -1 -1 -2 -2 z m 2 2 v 0 h 3 z",
            ),
            // пустые
            ("", ""),
            ("   ", ""),
            ("\n\t ", ""),
        ];
        for (d, want) in cases {
            let pd = parse_d(d).unwrap_or_else(|e| panic!("{d:?}: {e}"));
            assert_eq!(pd.to_string(), *want, "d={d:?}");
            // каноническая печать разбирается в ту же структуру
            assert_eq!(parse_d(&pd.to_string()).unwrap(), pd, "roundtrip {d:?}");
        }
    }

    #[test]
    fn dg1_structure_implicit_sets() {
        let pd = parse_d("M 1 2 3 4 l 5 6 7 8 Z").unwrap();
        assert_eq!(pd.cmds.len(), 3);
        assert_eq!(
            pd.cmds[0],
            Cmd {
                kind: Kind::M,
                rel: false,
                nums: vec![1.0, 2.0, 3.0, 4.0]
            }
        );
        assert_eq!(
            pd.cmds[1],
            Cmd {
                kind: Kind::L,
                rel: true,
                nums: vec![5.0, 6.0, 7.0, 8.0]
            }
        );
        assert_eq!(
            pd.cmds[2],
            Cmd {
                kind: Kind::Z,
                rel: false,
                nums: vec![]
            }
        );
        // z — строчная
        assert!(parse_d("M 0 0 z").unwrap().cmds[1].rel);
        // несколько путей-строк в одном значении
        assert_eq!(parse_d("M 0 0\n  L 1 1\n  Z").unwrap().cmds.len(), 3);
    }

    #[test]
    fn dg1_broken_d_position() {
        let cases: &[(&str, usize, &str)] = &[
            ("M 1", 3, "a number is expected"),
            ("M 1 2 X 3 4", 6, "a path command is expected"),
            ("M,1 2", 1, "a number is expected"),
            ("L 1 2", 0, "must start with M"),
            ("M 1 2,", 5, "comma"),
            ("M 1 2 1e", 7, "a number is expected"),
            ("M 1,,2", 4, "a number is expected"),
            ("M 0 0 A 1 1 0 2 0 5 5", 14, "flag"),
            ("M 1e999 2", 2, "a number is expected"),
            ("M 0 0 Z 5", 8, "a path command is expected"),
            ("M 0 0 A 1 1 0 0 5 5", 16, "flag"),
            ("M 0 0\u{a0}", 5, "a path command is expected"),
        ];
        for (d, pos, needle) in cases {
            match parse_d(d) {
                Err(e) => {
                    assert_eq!(e.pos, *pos, "d={d:?}: {e}");
                    assert!(e.msg.contains(needle), "d={d:?}: {}", e.msg);
                }
                Ok(_) => panic!("{d:?}: an Err was expected"),
            }
        }
    }

    // ── DG2: операции ────────────────────────────────────────────────────────

    #[test]
    fn dg2_path_abs_literal() {
        // всё вне d — байт-в-бит: ожидаемый файл выписан целиком
        let src = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox='0 0 24 24' ><path\n   d=\"m 5 5 l 5 0 h 5 v 5 c 1 1 2 2 3 3 s 1 1 2 2 q 1 1 2 2 t 2 2 a 2 2 0 0 1 2 2 z\"/></svg>";
        assert_eq!(
            run(src, op("path_abs", json!(["path"]))).new_text,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox='0 0 24 24' ><path\n   d=\"M 5 5 L 10 5 H 15 V 10 C 16 11 17 12 18 13 S 19 14 20 15 Q 21 16 22 17 T 24 19 A 2 2 0 0 1 26 21 Z\"/></svg>"
        );
        // `m` с несколькими парами: первая — M, остальные — L; `M` остаётся как было
        assert_eq!(
            d_after("m 1 2 3 4 5 6", op("path_abs", json!(["path"]))),
            "M 1 2 L 4 6 9 12"
        );
        assert_eq!(
            d_after("M 1 2 3 4", op("path_abs", json!(["path"]))),
            "M 1 2 L 3 4"
        );
        // кривая после Z: S/T после Z — контрольная точка в текущей точке
        assert_eq!(
            d_after(
                "M 0 0 L 4 0 Z s 1 1 2 2 t 2 0",
                op("path_abs", json!(["path"]))
            ),
            "M 0 0 L 4 0 Z S 1 1 2 2 T 4 2"
        );
        // регрессия (найдена независимым оракулом DG4): относительный `m` после Z — не первый в пути,
        // читается относительно старта замкнутого подпути; габарит второго подпути на своём месте
        assert_eq!(
            d_after(
                "M12 22 L 12 2 Z m 0 5 L 5 5",
                op("path_abs", json!(["path"]))
            ),
            "M 12 22 L 12 2 Z M 12 27 L 5 5"
        );
        let ring = "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20Zm0 5a5 5 0 1 1 0 10 5 5 0 0 1 0-10Z";
        assert_eq!(bbox(&parse_d(ring).unwrap()), Some((2.0, 2.0, 22.0, 22.0)));
    }

    #[test]
    fn dg2_translate_literal() {
        // относительные остаются относительными; первый `m` — абсолютная пара
        assert_eq!(
            d_after(
                "m 5 5 l 5 0 M 1 2 h 5",
                op("path_translate", json!(["path", 2, -3]))
            ),
            "m 7 2 l 5 0 M 3 -1 h 5"
        );
        assert_eq!(
            d_after("M 1 2 m 3 4", op("path_translate", json!(["path", 2, -3]))),
            "M 3 -1 m 3 4"
        );
        assert_eq!(
            d_after(
                "M 1 2 H 5 V 9",
                op("path_translate", json!(["path", 2, -3]))
            ),
            "M 3 -1 H 7 V 6"
        );
        assert_eq!(
            d_after(
                "M 1 2 A 2 2 30 1 0 5 6",
                op("path_translate", json!(["path", 1, 1]))
            ),
            "M 2 3 A 2 2 30 1 0 6 7"
        );
    }

    #[test]
    fn dg2_scale_literal() {
        assert_eq!(
            d_after(
                "M 1 2 L 3 4 l 1 1 h 1 v 1",
                op("path_scale", json!(["path", 2, 3]))
            ),
            "M 2 6 L 6 12 l 2 3 h 2 v 3"
        );
        assert_eq!(
            d_after("M 1 1 L 3 3", op("path_scale", json!(["path", 2, 2, 1, 1]))),
            "M 1 1 L 5 5"
        );
        assert_eq!(
            d_after("M 1 1 H 5", op("path_scale", json!(["path", 2, 2, 1, 1]))),
            "M 1 1 H 9"
        );
        // равномерный масштаб: дуга остаётся дугой
        assert_eq!(
            d_after(
                "M 0 0 A 1 1 0 0 1 2 2",
                op("path_scale", json!(["path", 2, 2]))
            ),
            "M 0 0 A 2 2 0 0 1 4 4"
        );
    }

    #[test]
    fn dg2_rotate_literal() {
        // h/v под поворотом — прямые
        assert_eq!(
            d_after(
                "M 1 0 L 2 0 h -1 v 1",
                op("path_rotate", json!(["path", 90, 0, 0]))
            ),
            "M 0 1 L 0 2 l 0 -1 l -1 0"
        );
        assert_eq!(
            d_after("M 1 2 L 5 2", op("path_rotate", json!(["path", 90, 2, 2]))),
            "M 2 1 L 2 5"
        );
        assert_eq!(
            d_after("M 1 2 L 5 2", op("path_rotate", json!(["path", 180, 0, 0]))),
            "M -1 -2 L -5 -2"
        );
        assert_eq!(
            d_after("M 1 0 L 2 0", op("path_rotate", json!(["path", -90, 0, 0]))),
            "M 0 -1 L 0 -2"
        );
        // кратно 360 — тождество
        assert_eq!(
            d_after(
                "M 1.5 -2.25 C 0 0 1 1 2 2",
                op("path_rotate", json!(["path", 720, 3, 4]))
            ),
            "M 1.5 -2.25 C 0 0 1 1 2 2"
        );
    }

    #[test]
    fn dg2_fit_literal() {
        assert_eq!(
            d_after(
                "M 2 4 L 6 8 L 2 8 Z",
                op("path_fit", json!(["path", 0, 0, 24, 24]))
            ),
            "M 0 0 L 24 24 L 0 24 Z"
        );
        assert_eq!(
            d_after("M 0 0 L 4 2", op("path_fit", json!(["path", 10, 20, 8, 4]))),
            "M 10 20 L 18 24"
        );
        assert_eq!(
            d_after(
                "M 0 0 L 12 6 Z",
                op("path_fit", json!(["path", 0, 0, 24, 24]))
            ),
            "M 0 0 L 24 24 Z"
        );
        assert_eq!(
            d_after(
                "M 0 0 L 12 6 Z",
                op("path_fit", json!(["path", 0, 0, 24, 24, "contain"]))
            ),
            "M 0 6 L 24 18 Z"
        );
        assert_eq!(
            d_after(
                "M 0 0 L 12 6 Z",
                op("path_fit", json!(["path", 0, 0, 24, 24, "cover"]))
            ),
            "M -12 0 L 36 24 Z"
        );
        // контрольная точка вне габарита: вписывается габарит кривой, а не контрольных точек
        assert_eq!(
            d_after(
                "M 0 0 Q 5 -5 10 0",
                op("path_fit", json!(["path", 0, 0, 20, 20]))
            ),
            "M 0 20 Q 10 -20 20 20"
        );
        assert_eq!(
            bbox(&parse_d("M 0 20 Q 10 -20 20 20").unwrap()),
            Some((0.0, 0.0, 20.0, 20.0))
        );
        // относительные команды остаются относительными
        assert_eq!(
            d_after(
                "m 2 2 l 2 1 z",
                op("path_fit", json!(["path", 0, 0, 24, 24]))
            ),
            "m 0 0 l 24 24 z"
        );
    }

    #[test]
    fn dg2_round_literal() {
        assert_eq!(
            d_after(
                "M 0.30000000000000004 1.005 L -0.0001 2.5 A 1.0049 1.0051 30.0049 0 1 2.004 3.006",
                op("path_round", json!(["path", 2]))
            ),
            "M 0.3 1 L 0 2.5 A 1 1.01 30 0 1 2 3.01"
        );
        assert_eq!(
            d_after(
                "M 1.23456789 -9.87654321",
                op("path_round", json!(["path", 0]))
            ),
            "M 1 -10"
        );
        assert_eq!(
            d_after(
                "M 1.23456789 -9.87654321",
                op("path_round", json!(["path", 4]))
            ),
            "M 1.2346 -9.8765"
        );
    }

    const MULTI: &str = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 10'>\n  <path id='a'   d='M1,1L3,1'/>\n  <g>\n    <path class='ic' d=\"m 0 0 l 2 2 z\" fill='none'/>\n  </g>\n  <path d=\"M 0 0 L 1 0\" id='c'/>\n</svg>\n";

    #[test]
    fn dg2_selectors_and_bytes_outside_d() {
        // по умолчанию — первый матч; всё вне d байт-в-бит
        let out = run(MULTI, op("path_translate", json!(["path", 1, 0])));
        assert_eq!(
            out.new_text,
            "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 10'>\n  <path id='a'   d='M 2 1 L 4 1'/>\n  <g>\n    <path class='ic' d=\"m 0 0 l 2 2 z\" fill='none'/>\n  </g>\n  <path d=\"M 0 0 L 1 0\" id='c'/>\n</svg>\n"
        );
        assert_eq!(out.changed.len(), 1);
        assert!(outside_equal(MULTI, &out.new_text, &out.changed));
        // хвостовой true — все матчи
        let out = run(MULTI, op("path_abs", json!(["path", true])));
        assert_eq!(
            out.new_text,
            "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 10'>\n  <path id='a'   d='M 1 1 L 3 1'/>\n  <g>\n    <path class='ic' d=\"M 0 0 L 2 2 Z\" fill='none'/>\n  </g>\n  <path d=\"M 0 0 L 1 0\" id='c'/>\n</svg>\n"
        );
        assert_eq!(out.changed.len(), 3);
        assert!(outside_equal(MULTI, &out.new_text, &out.changed));
        // селекторы: класс, потомок, индекс
        let only = |sel: &str, needle: &str| {
            let out = run(MULTI, op("path_translate", json!([sel, 0, 5])));
            assert_eq!(out.changed.len(), 1, "{sel}");
            assert!(outside_equal(MULTI, &out.new_text, &out.changed), "{sel}");
            assert!(out.new_text.contains(needle), "{sel}: {}", out.new_text);
        };
        only("path.ic", "d=\"m 0 5 l 2 2 z\"");
        only("g path", "d=\"m 0 5 l 2 2 z\"");
        only("path[2]", "d=\"M 0 5 L 1 5\"");
        only("#a", "d='M 1 6 L 3 6'");
    }

    #[test]
    fn path_stats_is_dry_and_reports() {
        let out = run(MULTI, op("path_stats", json!(["path", true])));
        assert_eq!(out.new_text, MULTI);
        let items = out.info.unwrap().as_array().unwrap().clone();
        assert_eq!(items.len(), 3);
        assert_eq!(
            items[0],
            json!({"n": 0, "line": 2, "id": "a", "subpaths": 1, "commands": 2, "segments": 2, "by_command": {"L": 1, "M": 1}, "bbox": [1.0, 1.0, 2.0, 0.0]})
        );
        assert_eq!(items[1]["line"], json!(4));
        assert_eq!(items[1]["bbox"], json!([0.0, 0.0, 2.0, 2.0]));
        assert_eq!(items[1]["by_command"], json!({"M": 1, "L": 1, "Z": 1}));
        assert_eq!(items[2]["id"], json!("c"));
        assert!(out.changed.is_empty());
        // без флага — только первый
        assert_eq!(
            run(MULTI, op("path_stats", json!(["path"])))
                .info
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        // подпути: M и команда сразу после Z
        let one = run(
            &svg("M 0 0 L 1 0 Z L 0 1 Z M 2 2 h 1"),
            op("path_stats", json!(["path"])),
        );
        let info = one.info.unwrap();
        let it = &info.as_array().unwrap()[0];
        assert_eq!(
            (
                it["subpaths"].clone(),
                it["commands"].clone(),
                it["segments"].clone()
            ),
            (json!(3), json!(7), json!(7))
        );
        // пустой d — нули и габарит null
        let empty = run(&svg(""), op("path_stats", json!(["path"])));
        let info = empty.info.unwrap();
        let it = &info.as_array().unwrap()[0];
        assert_eq!(
            (
                it["subpaths"].clone(),
                it["commands"].clone(),
                it["bbox"].clone()
            ),
            (json!(0), json!(0), Value::Null)
        );
    }

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() <= 1e-6 && (a.1 - b.1).abs() <= 1e-6
    }

    fn same_polylines(a: &[Vec<(f64, f64)>], b: &[Vec<(f64, f64)>]) -> bool {
        a.len() == b.len()
            && a.iter().zip(b).all(|(pa, pb)| {
                pa.len() == pb.len() && pa.iter().zip(pb).all(|(&p, &q)| close(p, q))
            })
    }

    #[test]
    fn dg2_identity_preserves_geometry() {
        let d = "m 2 3 l 5 0 h 5 v -2 c 1 1 2 2 3 3 s 1 1 2 2 q 1 1 2 2 t 2 2 a 3 2 30 0 1 4 3 z M 1 1 C 0 0 5 9 4 1 A 2 3 -20 1 0 6 6";
        let before = flatten(&parse_d(d).unwrap(), 50);
        for prog in [
            op("path_scale", json!(["path", 1, 1])),
            op("path_translate", json!(["path", 0, 0])),
        ] {
            let after = flatten(&parse_d(&d_after(d, prog)).unwrap(), 50);
            assert!(same_polylines(&before, &after), "геометрия изменилась");
        }
    }

    /// Дуги пути: (старт, абсолютные параметры).
    fn arc_pairs(pd: &PathData) -> Vec<((f64, f64), [f64; 7])> {
        let mut out = Vec::new();
        let mut at = (0.0, 0.0);
        for seg in walk(pd) {
            match seg {
                Seg::Arc(s) => {
                    out.push((at, s));
                    at = (s[5], s[6]);
                }
                Seg::Cubic(p) => at = (p[4], p[5]),
                Seg::Quad(p) => at = (p[2], p[3]),
                Seg::Move(x, y) | Seg::Line(x, y) | Seg::Close(x, y) => at = (x, y),
            }
        }
        out
    }

    #[test]
    fn dg2_arc_affine_image_is_exact() {
        let d = "M 1 1 A 3 2 30 0 1 7 5 A 3 2 30 1 0 1 1 M 2 2 a 4 1 -20 1 1 5 0 A 1 1 0 0 1 2 4";
        let pd = parse_d(d).unwrap();
        for m in [
            Mat::rotation(37.0, 3.0, 2.0),
            Mat::scaling(2.0, 0.5, 1.0, -3.0),
            Mat::scaling(-1.0, 2.0, 0.0, 0.0),
            Mat::rotation(90.0, 0.0, 0.0),
        ] {
            let a = arc_pairs(&pd);
            let b = arc_pairs(&map_path(&pd, m));
            assert_eq!(a.len(), b.len());
            for ((p0a, sa), (p0b, sb)) in a.into_iter().zip(b) {
                let ca = arc_center(p0a.0, p0a.1, &sa).unwrap();
                let mut cb = arc_center(p0b.0, p0b.1, &sb).unwrap();
                // центр эллипса-образа — образ центра (центр по F.6.5 при почти
                // диаметральных концах тонкого эллипса теряет ~1e-9 — свойство алгоритма)
                (cb.cx, cb.cy) = m.pt(ca.cx, ca.cy);
                let (sp, cp) = cb.phi.sin_cos();
                for i in 0..=64 {
                    let (x, y) = ca.point(ca.th1 + ca.dth * i as f64 / 64.0);
                    let (mx, my) = m.pt(x, y);
                    let (dx, dy) = (mx - cb.cx, my - cb.cy);
                    let (u, v) = ((cp * dx + sp * dy) / cb.rx, (-sp * dx + cp * dy) / cb.ry);
                    // образ точки дуги лежит на эллипсе-образе
                    assert!(
                        (u * u + v * v - 1.0).abs() <= 1e-9,
                        "образ не на эллипсе: {} (m={:?}, s={:?})",
                        u * u + v * v,
                        m,
                        sb
                    );
                    // и на самой дуге (флаги верны)
                    if (1..64).contains(&i) {
                        assert!(in_sweep(v.atan2(u), &cb), "образ вне дуги");
                    }
                }
            }
        }
    }

    #[test]
    fn errors_are_atomic() {
        let src = svg("M 0 0 L 1 1");
        // битый d — Err с позицией
        let e = err(
            &svg("M 0 0 L 1 X 2"),
            op("path_fit", json!(["path", 0, 0, 24, 24])),
        );
        assert!(e.contains("broken d") && e.contains("position 10"), "{e}");
        // многошаговая программа с ошибкой в середине — Err целиком
        let prog = json!([
            {"op": "path_translate", "args": ["path", 1, 1]},
            {"op": "path_abs", "args": ["path[7]"]},
            {"op": "path_translate", "args": ["path", 1, 1]}
        ]);
        assert!(err(&src, prog).contains("match #7"));
        // L0: арность, типы, диапазоны — до правки
        assert!(err(&src, op("path_translate", json!(["path", 1]))).contains("arity"));
        assert!(
            err(&src, op("path_translate", json!(["path", 1, "2"])))
                .contains("argument 2 is not a number")
        );
        assert!(err(&src, op("path_round", json!(["path", 9]))).contains("0..=8"));
        assert!(err(&src, op("path_scale", json!(["path", 0, 1]))).contains("scale factor of 0"));
        assert!(err(&src, op("path_fit", json!(["path", 0, 0, 0, 24]))).contains("> 0"));
        assert!(
            err(
                &src,
                op("path_fit", json!(["path", 0, 0, 24, 24, "stretch"]))
            )
            .contains("mode")
        );
        assert!(err(&src, op("path_fit", json!(["path", 0, 0, 24, 24, 5]))).contains("argument 5"));
        // не SVG-файл: неизвестное расширение / html
        assert!(
            apply_markup(
                &src,
                "icon.txt",
                op("path_abs", json!(["path"])).as_array().unwrap()
            )
            .unwrap_err()
            .message
            .contains("unknown extension")
        );
        assert!(
            apply_markup(
                &src,
                "icon.html",
                op("path_abs", json!(["path"])).as_array().unwrap()
            )
            .is_err()
        );
        // path без d — пропускается; пустой d — нечего вписывать
        let nod = format!("<svg xmlns=\"{NS}\"><path fill='none'/><path d/></svg>");
        assert_eq!(
            run(&nod, op("path_abs", json!(["path", true]))).new_text,
            nod
        );
        assert_eq!(
            run(&svg(""), op("path_fit", json!(["path", 0, 0, 24, 24]))).new_text,
            svg("")
        );
    }

    // ── viewbox_fit ──────────────────────────────────────────────────────────

    const VB: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 10 10\"><path d=\"M 1 1 L 9 9\"/><rect x=\"1\" y=\"2\" width=\"3\" height=\"4\"/><circle cx=\"5\" cy=\"5\" r=\"1\"/></svg>";

    #[test]
    fn viewbox_fit_literal() {
        assert_eq!(
            run(VB, op("viewbox_fit", json!(["svg", 0, 0, 20, 20]))).new_text,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 20 20\"><path d=\"M 2 2 L 18 18\"/><rect x=\"2\" y=\"4\" width=\"6\" height=\"8\"/><circle cx=\"10\" cy=\"10\" r=\"2\"/></svg>"
        );
        // неоднородный масштаб: окружность → эллипс
        assert_eq!(
            run(VB, op("viewbox_fit", json!(["svg", 0, 0, 20, 10]))).new_text,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 20 10\"><path d=\"M 2 1 L 18 9\"/><rect x=\"2\" y=\"2\" width=\"6\" height=\"4\"/><ellipse cx=\"10\" cy=\"5\" rx=\"2\" ry=\"1\"/></svg>"
        );
        // атрибуты по умолчанию (0) при сдвиге добавляются; фигуры приводятся
        assert_eq!(
            run(
                &format!("<svg xmlns=\"{NS}\" viewBox=\"0 0 10 10\"><rect width=\"3\" height=\"4\"/><line y1=\"2\" x2=\"3\"/><ellipse ry=\"1\"/><polygon points=\"1,1 3,1 2 3\"/><circle r=\"2\"/><polyline points=\"0,0 2,0\"/></svg>"),
                op("viewbox_fit", json!(["svg", 5, 5, 10, 10]))
            )
            .new_text,
            format!("<svg xmlns=\"{NS}\" viewBox=\"5 5 10 10\"><rect width=\"3\" height=\"4\" x=\"5\" y=\"5\"/><line y1=\"7\" x2=\"8\" x1=\"5\" y2=\"5\"/><ellipse ry=\"1\" cx=\"5\" cy=\"5\" rx=\"1\"/><polygon points=\"6,6 8,6 7,8\"/><circle r=\"2\" cx=\"5\" cy=\"5\"/><polyline points=\"5,5 7,5\"/></svg>")
        );
    }

    #[test]
    fn viewbox_fit_refuses_honestly() {
        let no_vb = err(
            &format!("<svg xmlns=\"{NS}\"><path d=\"M 0 0\"/></svg>"),
            op("viewbox_fit", json!(["svg", 0, 0, 2, 2])),
        );
        assert!(no_vb.contains("no viewBox attribute"), "{no_vb}");
        // transform больше не отказ (запекается), но битый transform — честный отказ
        let e = err(
            &format!(
                "<svg xmlns=\"{NS}\" viewBox=\"0 0 2 2\"><g transform=\"foo(1)\"><path d=\"M 0 0 L 1 1\"/></g></svg>"
            ),
            op("viewbox_fit", json!(["svg", 0, 0, 4, 4])),
        );
        assert!(e.contains("transform"), "{e}");
        let e = err(
            &format!("<svg xmlns=\"{NS}\" viewBox=\"0 0 2 2\"><use href=\"#a\"/></svg>"),
            op("viewbox_fit", json!(["svg", 0, 0, 4, 4])),
        );
        assert!(e.contains("<use>"), "{e}");
        let e = err(
            &format!(
                "<svg xmlns=\"{NS}\" viewBox=\"0 0 2 2\"><rect width=\"50%\" height=\"2\"/></svg>"
            ),
            op("viewbox_fit", json!(["svg", 0, 0, 4, 4])),
        );
        assert!(e.contains("is not a number"), "{e}");
        let e = err(VB, op("viewbox_fit", json!(["path", 0, 0, 2, 2])));
        assert!(e.contains("not <svg>"), "{e}");
    }

    // ── F5-SVGD: transform запекается в геометрию ────────────────────────────

    /// d после viewbox_fit в тождественную рамку (матрица viewBox = I, работает
    /// только запекание transform).
    fn d_fit(markup: &str) -> String {
        let out = run(markup, op("viewbox_fit", json!(["svg", 0, 0, 24, 24]))).new_text;
        let a = out.find("d=\"").unwrap() + 3;
        let b = out[a..].find('"').unwrap() + a;
        out[a..b].to_string()
    }

    #[test]
    fn f5_transform_translate_on_path() {
        let t = format!(
            "<svg xmlns=\"{NS}\" viewBox=\"0 0 24 24\"><path d=\"M 0 0 L 1 1\" transform=\"translate(2 3)\"/></svg>"
        );
        assert_eq!(d_fit(&t), "M 2 3 L 3 4");
        let out = run(&t, op("viewbox_fit", json!(["svg", 0, 0, 24, 24]))).new_text;
        assert!(!out.contains("transform"), "transform снят: {out}");
    }

    #[test]
    fn f5_transform_scale_on_rect() {
        let t = format!(
            "<svg xmlns=\"{NS}\" viewBox=\"0 0 24 24\"><rect x=\"1\" y=\"2\" width=\"3\" height=\"4\" transform=\"scale(2 3)\"/></svg>"
        );
        let out = run(&t, op("viewbox_fit", json!(["svg", 0, 0, 24, 24]))).new_text;
        assert!(out.contains("x=\"2\""), "{out}");
        assert!(out.contains("y=\"6\""), "{out}");
        assert!(out.contains("width=\"6\""), "{out}");
        assert!(out.contains("height=\"12\""), "{out}");
        assert!(!out.contains("transform"), "{out}");
    }

    #[test]
    fn f5_transform_nested_g_g_path() {
        let t = format!(
            "<svg xmlns=\"{NS}\" viewBox=\"0 0 24 24\"><g transform=\"translate(10 0)\"><g transform=\"translate(0 5)\"><path d=\"M 0 0 L 1 1\"/></g></g></svg>"
        );
        assert_eq!(d_fit(&t), "M 10 5 L 11 6");
        let out = run(&t, op("viewbox_fit", json!(["svg", 0, 0, 24, 24]))).new_text;
        assert!(!out.contains("transform"), "transform снят и с g: {out}");
    }

    #[test]
    fn f5_transform_matrix_on_path() {
        let t = format!(
            "<svg xmlns=\"{NS}\" viewBox=\"0 0 24 24\"><path d=\"M 1 1 L 2 1\" transform=\"matrix(2 0 0 2 5 5)\"/></svg>"
        );
        assert_eq!(d_fit(&t), "M 7 7 L 9 7");
    }

    #[test]
    fn f5_transform_rotate90_clockwise() {
        // ось y вниз, поворот по часовой: (x, y) → (−y, x)
        let t = format!(
            "<svg xmlns=\"{NS}\" viewBox=\"0 0 24 24\"><path d=\"M 1 0 L 2 0\" transform=\"rotate(90)\"/></svg>"
        );
        assert_eq!(d_fit(&t), "M 0 1 L 0 2");
        // с центром: rotate(90 12 12), точка (14, 12) → (12, 14)
        let t = format!(
            "<svg xmlns=\"{NS}\" viewBox=\"0 0 24 24\"><path d=\"M 14 12\" transform=\"rotate(90 12 12)\"/></svg>"
        );
        assert_eq!(d_fit(&t), "M 12 14");
    }

    #[test]
    fn f5_transform_rotate_on_rect_becomes_path() {
        let t = format!(
            "<svg xmlns=\"{NS}\" viewBox=\"0 0 24 24\"><rect x=\"0\" y=\"0\" width=\"2\" height=\"1\" transform=\"rotate(90 0 0)\"/></svg>"
        );
        let out = run(&t, op("viewbox_fit", json!(["svg", 0, 0, 24, 24]))).new_text;
        // (x,y)→(−y,x): (2,0)→(0,2); (2,1)→(−1,2); (0,1)→(−1,0)
        assert!(
            out.contains("<path d=\"M 0 0 L 0 2 L -1 2 L -1 0 Z\""),
            "{out}"
        );
        assert!(!out.contains("<rect"), "{out}");
        assert!(!out.contains("transform"), "{out}");
    }

    #[test]
    fn f5_transform_rotate_on_rounded_rect_becomes_path() {
        // rx=1: скругления уходят в дуги; rotate(90) (ось y вниз, по часовой):
        // (x,y)→(−y,x); точки углов дуг — образы точек сопряжения.
        // rx=ry (дуга — дуга окружности): x-axis-rotation не влияет на геометрию,
        // каноническая печать оставляет 0; sweep сохраняется.
        let t = format!(
            "<svg xmlns=\"{NS}\" viewBox=\"0 0 24 24\"><rect x=\"0\" y=\"0\" width=\"6\" height=\"4\" rx=\"1\" transform=\"rotate(90)\"/></svg>"
        );
        let out = run(&t, op("viewbox_fit", json!(["svg", 0, 0, 24, 24]))).new_text;
        assert!(out.contains("<path d=\"M 0 1 L 0 5 A 1 1 0 0 1 -1 6 L -3 6 A 1 1 0 0 1 -4 5 L -4 1 A 1 1 0 0 1 -3 0 L -1 0 A 1 1 0 0 1 0 1 Z\""), "{out}");
    }

    #[test]
    fn f5_transform_translate_on_circle() {
        let t = format!(
            "<svg xmlns=\"{NS}\" viewBox=\"0 0 24 24\"><circle cx=\"12\" cy=\"12\" r=\"5\" transform=\"translate(2 3)\"/></svg>"
        );
        let out = run(&t, op("viewbox_fit", json!(["svg", 0, 0, 24, 24]))).new_text;
        assert!(out.contains("cx=\"14\""), "{out}");
        assert!(out.contains("cy=\"15\""), "{out}");
        assert!(out.contains("r=\"5\""), "{out}");
        assert!(!out.contains("transform"), "{out}");
    }

    // ── DG4: независимая геометрия ───────────────────────────────────────────

    #[test]
    fn dg4_arc_cubics_hand_formulas() {
        // k = 4/3·tan(90°/4) = 4(√2 − 1)/3 — выписано руками
        let k = 0.5522847498307936f64;
        // четверть окружности от (0,1) к (1,0), центр (0,0)
        let c = arc_to_cubics((0.0, 1.0), &[1.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        assert_eq!(c.len(), 1);
        for (got, want) in c[0].iter().zip([0.0, 1.0, k, 1.0, 1.0, k, 1.0, 0.0]) {
            assert!((got - want).abs() <= 1e-12, "{got} vs {want}");
        }
        // полукруг от (−1,0) к (1,0) по часовой (через верх, y = −1): два кубика
        let c = arc_to_cubics((-1.0, 0.0), &[1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0]);
        assert_eq!(c.len(), 2);
        for (got, want) in c[0].iter().zip([-1.0, 0.0, -1.0, -k, -k, -1.0, 0.0, -1.0]) {
            assert!((got - want).abs() <= 1e-12, "{got} vs {want}");
        }
        for (got, want) in c[1].iter().zip([0.0, -1.0, k, -1.0, 1.0, -k, 1.0, 0.0]) {
            assert!((got - want).abs() <= 1e-12, "{got} vs {want}");
        }
    }

    #[test]
    fn dg4_bbox_cubic_extrema_both_axes() {
        // регрессия (найдена независимым оракулом на apify.svg): внутренний максимум кубика по y.
        // Вручную: производная y — квадратное уравнение, корень t = 0.6227298550,
        // y(t) = 686.8534129527558 (число выписано буквально).
        let d = "M78.2217 672.834C78.2217 686.742 96.3094 692.134 103.924 680.496";
        let (x0, y0, x1, y1) = bbox(&parse_d(d).unwrap()).unwrap();
        for (got, want) in [
            (x0, 78.2217),
            (y0, 672.834),
            (x1, 103.924),
            (y1, 686.8534129527558),
        ] {
            assert!((got - want).abs() <= 1e-9, "{got} vs {want}");
        }
        // тот же угол, повёрнутый: внутренний экстремум по x
        let d = "M672.834 78.2217C686.742 78.2217 692.134 96.3094 680.496 103.924";
        let (x0, y0, x1, y1) = bbox(&parse_d(d).unwrap()).unwrap();
        for (got, want) in [
            (x0, 672.834),
            (y0, 78.2217),
            (x1, 686.8534129527558),
            (y1, 103.924),
        ] {
            assert!((got - want).abs() <= 1e-9, "{got} vs {want}");
        }
    }

    #[test]
    fn dg4_rotate_90_swaps_bbox() {
        for d in [
            "M 1 3 L 11 8",
            "M 1 3 L 11 3 L 11 8 L 1 8 Z",
            "M 1 3 Q 11 -7 11 8",
        ] {
            let (x0, y0, x1, y1) = bbox(&parse_d(d).unwrap()).unwrap();
            let r = d_after(
                d,
                op(
                    "path_rotate",
                    json!(["path", 90, (x0 + x1) / 2.0, (y0 + y1) / 2.0]),
                ),
            );
            let (rx0, ry0, rx1, ry1) = bbox(&parse_d(&r).unwrap()).unwrap();
            assert!(
                ((rx1 - rx0) - (y1 - y0)).abs() <= 1e-9,
                "{d}: ширина {}",
                rx1 - rx0
            );
            assert!(
                ((ry1 - ry0) - (x1 - x0)).abs() <= 1e-9,
                "{d}: высота {}",
                ry1 - ry0
            );
            // вокруг центра: центр габарита на месте
            assert!(((rx0 + rx1) / 2.0 - (x0 + x1) / 2.0).abs() <= 1e-9);
        }
    }

    #[test]
    fn dg4_200_points_survive_path_abs() {
        let d = "m 2 3 c 5 0 10 8 8 12 s -6 4 -9 1 q 2 -3 4 -1 t 3 2 a 3 2 30 0 1 4 3 l 2 -1 h 3 v -2 z m 1 1 C 0 0 9 2 8 7 T 2 9 A 2 2 0 1 0 6 2";
        let before = flatten(&parse_d(d).unwrap(), 200);
        let abs = d_after(d, op("path_abs", json!(["path"])));
        let after = flatten(&parse_d(&abs).unwrap(), 200);
        let n: usize = before.iter().map(Vec::len).sum();
        assert!(n >= 200, "точек {n}");
        assert!(
            same_polylines(&before, &after),
            "path_abs изменил геометрию"
        );
    }

    // ── DG5: скорость (запускается вручную: cargo test … dg5_speed -- --ignored --nocapture) ──

    /// Машина под нагрузкой (чужие сборки и тесты): замер скорости ничего не
    /// значит — ручной скоростной гейт пропускается. macOS: `sysctl
    /// vm.loadavg`; на других системах и при сбое команды замер идёт как есть.
    fn load_skip_reason() -> Option<String> {
        let cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        let out = std::process::Command::new("sysctl")
            .args(["-n", "vm.loadavg"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let one: f64 = text
            .trim()
            .trim_matches('{')
            .split_whitespace()
            .next()?
            .parse()
            .ok()?;
        (one > (cores * 2) as f64).then(|| {
            format!(
                "loadavg {:.0} при {cores} ядрах — замер скорости не показателен",
                one
            )
        })
    }

    #[test]
    #[ignore]
    fn dg5_speed_path_fit_400() {
        if let Some(reason) = load_skip_reason() {
            eprintln!("DG5 speed: пропуск — {reason}");
            return;
        }
        let mut d = String::from("M 1 1");
        for i in 0..400 {
            let (x, y) = (2 + i % 9, 2 + i % 7);
            match i % 5 {
                0 => d.push_str(&format!(" L {x} {y}")),
                1 => d.push_str(&format!(" C {} {} {} {} {x} {y}", x + 1, y, x, y + 1)),
                2 => d.push_str(&format!(" Q {} {} {x} {y}", x - 1, y)),
                3 => d.push_str(&format!(" A 2 2 {} 0 1 {x} {y}", i % 45)),
                _ => d.push_str(&format!(" h {}", i % 3 + 1)),
            }
        }
        let file = svg(&d);
        assert_eq!(parse_d(&d).unwrap().cmds.len(), 401);
        let prog = op("path_fit", json!(["path", 0, 0, 24, 24]));
        let d_of = |t: &str| {
            let a = t.find("d=\"").unwrap() + 3;
            let b = t[a..].find('"').unwrap() + a;
            t[a..b].to_string()
        };
        // вне замера: габарит результата — ровно рамка
        let fitted = bbox(&parse_d(&d_of(&run(&file, prog.clone()).new_text)).unwrap()).unwrap();
        assert!(
            [
                (fitted.0, 0.0),
                (fitted.1, 0.0),
                (fitted.2, 24.0),
                (fitted.3, 24.0)
            ]
            .iter()
            .all(|(v, w)| (v - w).abs() <= 1e-6),
            "{fitted:?}"
        );
        let mut ms = Vec::new();
        for _ in 0..20 {
            let t = std::time::Instant::now();
            let out = run(&file, prog.clone());
            ms.push(t.elapsed().as_secs_f64() * 1e3);
            assert!(out.new_text.len() > file.len() / 2);
        }
        ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
        eprintln!(
            "DG5 path_fit, 400 команд (401 с начальным M): медиана {:.3} мс; min {:.3}; max {:.3}",
            (ms[9] + ms[10]) / 2.0,
            ms[0],
            ms[19]
        );
        assert!(
            (ms[9] + ms[10]) / 2.0 <= 2.0,
            "медиана {:.3} мс > 2 мс",
            (ms[9] + ms[10]) / 2.0
        );
    }
}

//! JSON-слой структурных правок fastapply (этап 1): собственный парсер
//! RFC 8259 с байтовыми диапазонами узлов (токенайзером, без regex) и
//! правки «скальпелем» — байты вне отредактированного узла не печатаются
//! заново: отступы, порядок ключей, запись чисел (`1.0`, `1e5`) и
//! escape-последовательности сохраняются байт-в-бит.
//!
//! Адрес — указатель RFC 6901 (`/root/children/3/style/bg`, `~0` → `~`,
//! `~1` → `/`; индекс `-` в конце — конец массива). Расширение для массивов
//! объектов: шаг `поле=значение` выбирает первый элемент массива, у которого
//! строковое поле равно значению; у объекта такой шаг — буквальный ключ.
//!
//! Операции (аргументы позиционные):
//!   set(path, value)          — заменить существующий узел
//!   remove(path)              — удалить узел (с запятой / его строкой)
//!   insert(path, value)       — в объект новый ключ, в массив по индексу
//!   move(from, to)            — remove(from) + put(to, исходный текст)
//!   rename_key(path, new_key) — переименовать ключ члена объекта
//!   put(path, value)          — внутренняя: вставить или заменить (upsert)

use serde_json::Value;

use super::{Splice, arg_s, arity, line_indent};
use crate::error::{Error, Result};

const MAX_DEPTH: u32 = 400;
pub(crate) const ROOT: u32 = 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Object,
    Array,
    String,
    Number,
    Atom,
}

#[derive(Clone, Copy)]
pub struct Node {
    pub kind: Kind,
    /// Диапазон значения (без ключа).
    pub start: u32,
    pub end: u32,
    /// Размер поддерева в арене (включая себя): дети узла идут с начала его
    /// поддерева, следующий ребёнок = текущий + size.
    size: u32,
    /// Первый ребёнок (1-based id), 0 — детей нет.
    first: u32,
    /// Ключ с кавычками, если родитель — объект (иначе 0).
    pub key_s: u32,
    pub key_e: u32,
}

/// Стиль документа, определённый по самому документу.
pub struct Style {
    /// Единица отступа; пусто — документ минифицирован (без переносов).
    pub unit: String,
    pub pretty: bool,
    pub space_colon: bool,
    pub space_comma: bool,
}

pub struct Json<'a> {
    pub text: &'a str,
    pub nodes: Vec<Node>,
    pub nl_ws: bool,
    pub space_colon: bool,
    pub space_comma: bool,
    obj_seen: bool,
    comma_seen: bool,
}

impl<'a> Json<'a> {
    #[inline]
    pub fn n(&self, id: u32) -> &Node {
        &self.nodes[id as usize - 1]
    }

    /// Дети контейнера (1-based id) в порядке документа.
    pub fn kids(&self, id: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut c = self.n(id).first;
        let end = id + self.n(id).size; // конец поддерева контейнера
        while c != 0 && c < end {
            out.push(c);
            c += self.n(c).size;
        }
        out
    }

    /// Полный диапазон узла: член объекта — с ключом, иначе — значение.
    pub fn span(&self, id: u32) -> (usize, usize) {
        let n = self.n(id);
        let s = if n.key_s != 0 { n.key_s } else { n.start };
        (s as usize, n.end as usize)
    }

    fn key_eq(&self, id: u32, want: &str) -> bool {
        let n = self.n(id);
        if n.key_s == 0 {
            return false;
        }
        let raw = &self.text[n.key_s as usize + 1..n.key_e as usize - 1];
        if !raw.contains('\\') {
            return raw == want;
        }
        decode_string(raw).as_deref() == Some(want)
    }

    /// Член объекта с ключом `key` (первый при дублях).
    pub fn member(&self, obj: u32, key: &str) -> Option<u32> {
        let mut c = self.n(obj).first;
        let end = obj + self.n(obj).size;
        while c != 0 && c < end {
            if self.key_eq(c, key) {
                return Some(c);
            }
            c += self.n(c).size;
        }
        None
    }

    /// Строковое поле `field` узла-объекта (декодированное).
    pub(crate) fn str_field(&self, id: u32, field: &str) -> Option<String> {
        let m = self.n(self.member(id, field)?);
        if m.kind != Kind::String {
            return None;
        }
        let raw = &self.text[m.start as usize + 1..m.end as usize - 1];
        if raw.contains('\\') {
            decode_string(raw)
        } else {
            Some(raw.to_string())
        }
    }

    pub fn style(&self) -> Style {
        let pretty = self.nl_ws;
        Style {
            unit: if pretty {
                super::detect_unit(self.text)
            } else {
                String::new()
            },
            pretty,
            space_colon: if self.obj_seen {
                self.space_colon
            } else {
                pretty
            },
            // пробелов после запятых в файле не было: как после двоеточий
            space_comma: if self.comma_seen {
                self.space_comma
            } else {
                self.space_colon
            },
        }
    }
}

// ── Парсер ──────────────────────────────────────────────────────────────────

struct P<'a> {
    t: &'a [u8],
    i: usize,
    build: bool,
    nodes: Vec<Node>,
    nl_ws: bool,
    space_colon: bool,
    space_comma: bool,
    obj_seen: bool,
    comma_seen: bool,
}

const WS: &[u8] = b" \t\n\r";

/// SWAR: ненулевое, если в слове есть байт `c` (возможен ложный бит справа от
/// нулевого байта — для нас это лишь ранний выход к побайтовому проходу).
#[inline]
fn has_byte(x: u64, c: u8) -> u64 {
    let y = x ^ ((c as u64) * 0x0101_0101_0101_0101);
    (y.wrapping_sub(0x0101_0101_0101_0101) & !y) & 0x8080_8080_8080_8080
}

impl<'a> P<'a> {
    fn err_at(&self, pos: usize, msg: &str) -> Error {
        let head = &self.t[..pos.min(self.t.len())];
        let line = head.iter().filter(|&&b| b == b'\n').count() + 1;
        let col = head.len() - head.iter().rposition(|&b| b == b'\n').map_or(0, |k| k + 1) + 1;
        Error::apply(format!("JSON: {msg} (line {line}, column {col})"))
    }

    fn err(&self, msg: &str) -> Error {
        self.err_at(self.i, msg)
    }

    #[inline]
    fn ws(&mut self) {
        let t = self.t;
        let mut i = self.i;
        while i < t.len() {
            match t[i] {
                b' ' | b'\t' | b'\r' => {}
                b'\n' => self.nl_ws = true,
                _ => break,
            }
            i += 1;
        }
        self.i = i;
    }

    #[inline]
    fn cur(&self) -> u8 {
        self.t.get(self.i).copied().unwrap_or(0)
    }

    #[inline]
    fn eat(&mut self, b: u8) -> bool {
        if self.cur() == b {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn value(&mut self, depth: u32) -> Result<u32> {
        if depth > MAX_DEPTH {
            return Err(self.err("the nesting depth is exceeded"));
        }
        if self.i >= self.t.len() {
            return Err(self.err("a value is expected, the end of the input is reached"));
        }
        let s = self.i as u32;
        let kind = match self.t[self.i] {
            b'{' => return self.object(s, depth),
            b'[' => return self.array(s, depth),
            b'"' => {
                self.string()?;
                Kind::String
            }
            b't' => {
                self.lit(b"true")?;
                Kind::Atom
            }
            b'f' => {
                self.lit(b"false")?;
                Kind::Atom
            }
            b'n' => {
                self.lit(b"null")?;
                Kind::Atom
            }
            b'-' | b'0'..=b'9' => {
                self.number()?;
                Kind::Number
            }
            _ => return Err(self.err("an unknown character")),
        };
        if self.build {
            self.nodes.push(Node {
                kind,
                start: s,
                end: self.i as u32,
                size: 1,
                first: 0,
                key_s: 0,
                key_e: 0,
            });
            return Ok(self.nodes.len() as u32);
        }
        Ok(0)
    }

    fn object(&mut self, s: u32, depth: u32) -> Result<u32> {
        self.i += 1;
        let idx = self.nodes.len();
        if self.build {
            self.nodes.push(Node {
                kind: Kind::Object,
                start: s,
                end: 0,
                size: 1,
                first: 0,
                key_s: 0,
                key_e: 0,
            });
        }
        self.ws();
        if self.eat(b'}') {
            return Ok(self.close(idx));
        }
        loop {
            if self.cur() != b'"' {
                return Err(self
                    .err("a key is expected — a quoted string (a trailing comma is not allowed)"));
            }
            let ks = self.i as u32;
            self.string()?;
            let ke = self.i as u32;
            self.ws();
            if !self.eat(b':') {
                return Err(self.err("':' is expected after a key"));
            }
            if !self.obj_seen {
                self.space_colon = WS.contains(&self.cur());
                self.obj_seen = true;
            }
            self.ws();
            let cid = self.value(depth + 1)?;
            if self.build {
                let c = &mut self.nodes[cid as usize - 1];
                c.key_s = ks;
                c.key_e = ke;
            }
            self.ws();
            if self.eat(b',') {
                if !self.comma_seen {
                    self.space_comma = WS.contains(&self.cur());
                    self.comma_seen = true;
                }
                self.ws();
                continue;
            }
            if self.eat(b'}') {
                break;
            }
            return Err(self.err("',' or '}' is expected"));
        }
        Ok(self.close(idx))
    }

    fn array(&mut self, s: u32, depth: u32) -> Result<u32> {
        self.i += 1;
        let idx = self.nodes.len();
        if self.build {
            self.nodes.push(Node {
                kind: Kind::Array,
                start: s,
                end: 0,
                size: 1,
                first: 0,
                key_s: 0,
                key_e: 0,
            });
        }
        self.ws();
        if self.eat(b']') {
            return Ok(self.close(idx));
        }
        loop {
            self.value(depth + 1)?;
            self.ws();
            if self.eat(b',') {
                if !self.comma_seen {
                    self.space_comma = WS.contains(&self.cur());
                    self.comma_seen = true;
                }
                self.ws();
                continue;
            }
            if self.eat(b']') {
                break;
            }
            return Err(self.err("',' or ']' is expected"));
        }
        Ok(self.close(idx))
    }

    /// Закрыть контейнер `idx` (арена): конец, размер поддерева, первый ребёнок.
    #[inline]
    fn close(&mut self, idx: usize) -> u32 {
        if self.build {
            let len = self.nodes.len();
            let e = self.i as u32;
            let n = &mut self.nodes[idx];
            n.end = e;
            n.size = (len - idx) as u32;
            n.first = if n.size > 1 { idx as u32 + 2 } else { 0 };
        }
        idx as u32 + 1
    }

    fn lit(&mut self, w: &[u8]) -> Result<()> {
        if self.t.len() - self.i >= w.len() && &self.t[self.i..self.i + w.len()] == w {
            self.i += w.len();
            Ok(())
        } else {
            Err(self.err("true/false/null is expected"))
        }
    }

    fn hex4(&self, at: usize) -> Result<u32> {
        let mut v = 0u32;
        for k in 0..4 {
            let b = self.t.get(at + k).copied().unwrap_or(0);
            let d = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => return Err(self.err_at(at, "4 hex digits are expected after \\u")),
            };
            v = v * 16 + d as u32;
        }
        Ok(v)
    }

    fn string(&mut self) -> Result<()> {
        let t = self.t;
        let mut i = self.i + 1;
        loop {
            if i >= t.len() {
                self.i = i;
                return Err(self.err("an unterminated string"));
            }
            // быстрый пропуск по 8 байт: ищем '"', '\\' или байт < 0x20
            while i + 8 <= t.len() {
                let x = u64::from_le_bytes(t[i..i + 8].try_into().expect("exactly 8 bytes"));
                let hit = has_byte(x, b'"')
                    | has_byte(x, b'\\')
                    | (x.wrapping_sub(0x2020_2020_2020_2020) & !x & 0x8080_8080_8080_8080);
                if hit != 0 {
                    break;
                }
                i += 8;
            }
            // медленный проход: не более 8 байт до возвращения к быстрому
            let limit = (i + 8).min(t.len());
            while i < limit {
                match t[i] {
                    b'"' => {
                        self.i = i + 1;
                        return Ok(());
                    }
                    b'\\' => {
                        self.escape(&mut i)?;
                        break;
                    }
                    0..=0x1F => return Err(self.err_at(i, "a control character inside a string")),
                    _ => i += 1,
                }
            }
        }
    }

    /// Одна escape-последовательность с позиции `i` (обратный слэш).
    fn escape(&self, i: &mut usize) -> Result<()> {
        let t = self.t;
        let e = t.get(*i + 1).copied().unwrap_or(0);
        *i += 2;
        match e {
            b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => Ok(()),
            b'u' => {
                let cp = self.hex4(*i)?;
                *i += 4;
                if (0xD800..0xDC00).contains(&cp) {
                    // старший суррогат: обязан следовать младший
                    if t.get(*i) == Some(&b'\\') && t.get(*i + 1) == Some(&b'u') {
                        let lo = self.hex4(*i + 2)?;
                        if !(0xDC00..0xE000).contains(&lo) {
                            return Err(self.err_at(*i - 2, "an unpaired surrogate"));
                        }
                        *i += 6;
                    } else {
                        return Err(self.err_at(*i - 6, "an unpaired surrogate"));
                    }
                } else if (0xDC00..0xE000).contains(&cp) {
                    return Err(self.err_at(*i - 4, "an unpaired surrogate"));
                }
                Ok(())
            }
            _ => Err(self.err_at(*i - 2, "an unknown escape sequence")),
        }
    }

    fn number(&mut self) -> Result<()> {
        let t = self.t;
        let mut i = self.i;
        if t[i] == b'-' {
            i += 1;
        }
        match t.get(i).copied() {
            Some(b'0') => i += 1,
            Some(b'1'..=b'9') => i = skip_digits(t, i),
            _ => return Err(self.err_at(i, "not a number")),
        }
        if t.get(i) == Some(&b'.') {
            i += 1;
            let j = skip_digits(t, i);
            if j == i {
                return Err(self.err_at(i, "a digit is required after '.'"));
            }
            i = j;
        }
        if t.get(i).copied().is_some_and(|b| b | 0x20 == b'e') {
            i += 1;
            if t.get(i).copied().is_some_and(|b| b == b'+' || b == b'-') {
                i += 1;
            }
            let j = skip_digits(t, i);
            if j == i {
                return Err(self.err_at(i, "a digit is required after 'e'"));
            }
            i = j;
        }
        self.i = i;
        Ok(())
    }
}

/// Пропустить цифры с `i`: по 8 байт (все — 0x30..0x39), затем по байту.
#[inline]
fn skip_digits(t: &[u8], mut i: usize) -> usize {
    const LO: u64 = 0x0F0F_0F0F_0F0F_0F0F;
    const HI: u64 = 0xF0F0_F0F0_F0F0_F0F0;
    while i + 8 <= t.len() {
        let x = u64::from_le_bytes(t[i..i + 8].try_into().expect("exactly 8 bytes"));
        // младший полубайт ≤ 9 (нет переноса) и старший полубайт == 3
        if ((x & LO).wrapping_add(0x0606_0606_0606_0606) & HI) != 0
            || (x & HI) != 0x3030_3030_3030_3030
        {
            break;
        }
        i += 8;
    }
    while i < t.len() && t[i].is_ascii_digit() {
        i += 1;
    }
    i
}

fn run(text: &str, build: bool) -> Result<P<'_>> {
    let mut p = P {
        t: text.as_bytes(),
        i: 0,
        build,
        nodes: Vec::new(),
        nl_ws: false,
        space_colon: false,
        space_comma: false,
        obj_seen: false,
        comma_seen: false,
    };
    p.ws();
    p.value(0)?;
    p.ws();
    if p.i != p.t.len() {
        return Err(p.err("garbage after the value"));
    }
    Ok(p)
}

/// Разобрать JSON в дерево с диапазонами (L1 + адресация).
pub fn parse(text: &str) -> Result<Json<'_>> {
    let p = run(text, true)?;
    Ok(Json {
        text,
        nodes: p.nodes,
        nl_ws: p.nl_ws,
        space_colon: p.space_colon,
        space_comma: p.space_comma,
        obj_seen: p.obj_seen,
        comma_seen: p.comma_seen,
    })
}

/// Только L1: синтаксическая проверка без построения дерева.
pub fn scan(text: &str) -> Result<()> {
    run(text, false).map(|_| ())
}

/// Декодировать содержимое JSON-строки (без кавычек).
pub fn decode_string(raw: &str) -> Option<String> {
    if !raw.contains('\\') {
        return Some(raw.to_string());
    }
    let mut out = String::with_capacity(raw.len());
    let mut it = raw.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next()? {
            e @ ('"' | '\\' | '/') => out.push(e),
            'b' => out.push('\u{8}'),
            'f' => out.push('\u{c}'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'u' => {
                let h: String = it.by_ref().take(4).collect();
                let mut cp = u32::from_str_radix(&h, 16).ok()?;
                if (0xD800..0xDC00).contains(&cp) {
                    if it.next()? != '\\' || it.next()? != 'u' {
                        return None;
                    }
                    let h2: String = it.by_ref().take(4).collect();
                    let lo = u32::from_str_radix(&h2, 16).ok()?;
                    if !(0xDC00..0xE000).contains(&lo) {
                        return None;
                    }
                    cp = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                }
                out.push(char::from_u32(cp)?);
            }
            _ => return None,
        }
    }
    Some(out)
}

// ── Указатель RFC 6901 ──────────────────────────────────────────────────────

pub fn parse_pointer(p: &str) -> Result<Vec<String>> {
    if p.is_empty() {
        return Ok(Vec::new());
    }
    if !p.starts_with('/') {
        return Err(Error::apply(format!(
            "pointer {p:?}: must start with '/' (RFC 6901)"
        )));
    }
    let mut out = Vec::new();
    for raw in p[1..].split('/') {
        if !raw.contains('~') {
            out.push(raw.to_string());
            continue;
        }
        let mut k = String::with_capacity(raw.len());
        let mut it = raw.chars();
        while let Some(c) = it.next() {
            if c == '~' {
                match it.next() {
                    Some('0') => k.push('~'),
                    Some('1') => k.push('/'),
                    _ => {
                        return Err(Error::apply(format!(
                            "pointer {p:?}: only '0' and '1' may follow '~'"
                        )));
                    }
                }
            } else {
                k.push(c);
            }
        }
        out.push(k);
    }
    Ok(out)
}

/// Индекс массива RFC 6901: `0` или без ведущего нуля.
fn parse_index(k: &str) -> Option<usize> {
    if k.is_empty() || !k.bytes().all(|b| b.is_ascii_digit()) || k.len() > 1 && k.starts_with('0') {
        return None;
    }
    k.parse().ok()
}

fn ref_token(k: &str) -> String {
    k.replace('~', "~0").replace('/', "~1")
}

pub struct Loc {
    pub node: u32,
    pub parent: u32,
}

/// Пройти путь до существующего узла; любой промах — Err с путём.
pub fn resolve(doc: &Json, steps: &[String], op: &str) -> Result<Loc> {
    let (mut cur, mut parent) = (ROOT, 0u32);
    let mut prefix = String::new();
    for st in steps {
        let child = match doc.n(cur).kind {
            Kind::Object => {
                prefix.push('/');
                prefix.push_str(&ref_token(st));
                doc.member(cur, st).ok_or_else(|| {
                    Error::apply(format!(
                        "{op}: the path {prefix:?} does not exist: the object has no key {st:?}"
                    ))
                })?
            }
            Kind::Array => {
                prefix.push('/');
                prefix.push_str(&ref_token(st));
                let kids = doc.kids(cur);
                if st == "-" {
                    return Err(Error::apply(format!(
                        "{op}: path {prefix:?}: '-' is the insert-at-end slot, not an existing element"
                    )));
                }
                if let Some(k) = parse_index(st) {
                    *kids.get(k).ok_or_else(|| {
                        Error::apply(format!(
                            "{op}: the path {prefix:?} does not exist: the array has {} element(s)",
                            kids.len()
                        ))
                    })?
                } else if let Some((f, v)) = st.split_once('=') {
                    *kids.iter().find(|&&k| doc.str_field(k, f).as_deref() == Some(v)).ok_or_else(|| Error::apply(format!("{op}: the path {prefix:?} does not exist: no array element has the field {f}={v:?}")))?
                } else {
                    return Err(Error::apply(format!(
                        "{op}: step {st:?} (path {prefix:?}) is neither an array index nor a field=value filter"
                    )));
                }
            }
            _ => {
                return Err(Error::apply(format!(
                    "{op}: the path {prefix:?} goes through a scalar value"
                )));
            }
        };
        parent = cur;
        cur = child;
    }
    Ok(Loc { node: cur, parent })
}

// ── Печать значения в стиле документа ───────────────────────────────────────

pub fn print_value(v: &Value, li: &str, st: &Style, out: &mut String) {
    match v {
        Value::Array(a) if !a.is_empty() => {
            let child = format!("{li}{}", st.unit);
            out.push('[');
            for (k, x) in a.iter().enumerate() {
                if k > 0 {
                    out.push(',');
                    if !st.pretty && st.space_comma {
                        out.push(' ');
                    }
                }
                if st.pretty {
                    out.push('\n');
                    out.push_str(&child);
                }
                print_value(x, &child, st, out);
            }
            if st.pretty {
                out.push('\n');
                out.push_str(li);
            }
            out.push(']');
        }
        Value::Object(m) if !m.is_empty() => {
            let child = format!("{li}{}", st.unit);
            out.push('{');
            for (k, (key, x)) in m.iter().enumerate() {
                if k > 0 {
                    out.push(',');
                    if !st.pretty && st.space_comma {
                        out.push(' ');
                    }
                }
                if st.pretty {
                    out.push('\n');
                    out.push_str(&child);
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_default());
                out.push_str(if st.space_colon { ": " } else { ":" });
                print_value(x, &child, st, out);
            }
            if st.pretty {
                out.push('\n');
                out.push_str(li);
            }
            out.push('}');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// Переставить исходный текст узла на другую глубину отступа.
fn reindent(raw: &str, delta: isize, st: &Style) -> String {
    if delta == 0 || !raw.contains('\n') {
        return raw.to_string();
    }
    let unit_ch = st.unit.chars().next().unwrap_or(' ');
    let mut out = String::with_capacity(raw.len() + 16);
    for (k, line) in raw.split('\n').enumerate() {
        if k > 0 {
            out.push('\n');
            let rest = line.trim_start_matches([' ', '\t']);
            let n = line.len() - rest.len();
            for _ in 0..(n as isize + delta).max(0) {
                out.push(unit_ch);
            }
            out.push_str(rest);
        } else {
            out.push_str(line);
        }
    }
    out
}

enum ValueSrc<'a> {
    Val(&'a Value),
    Raw { text: String, indent: usize },
}

impl ValueSrc<'_> {
    fn print(&self, li: &str, st: &Style) -> String {
        match self {
            ValueSrc::Val(v) => {
                let mut out = String::new();
                print_value(v, li, st, &mut out);
                out
            }
            ValueSrc::Raw { text, indent } => {
                reindent(text, li.len() as isize - *indent as isize, st)
            }
        }
    }
}

/// Удалить узел: убрать его и запятую рядом (и строку, на которой он был).
fn remove_splice(doc: &Json, text: &str, loc: Loc) -> Splice {
    let p = doc.n(loc.parent);
    let (s, e) = doc.span(loc.node); // член объекта — вместе с ключом
    let kids = doc.kids(loc.parent);
    if kids.len() == 1 {
        // единственный ребёнок: контейнер пустеет целиком
        let (inner_s, inner_e) = (p.start as usize + 1, p.end as usize - 1);
        if text[inner_s..inner_e].contains('\n') {
            return Splice {
                start: inner_s,
                end: inner_e,
                text: String::new(),
            };
        }
        return Splice {
            start: s,
            end: e,
            text: String::new(),
        };
    }
    let pos = kids.iter().position(|&k| k == loc.node).unwrap_or(0);
    if pos > 0 {
        // запятая перед узлом + сам узел (строка узла уходит вместе с ней)
        let prev_end = doc.n(kids[pos - 1]).end as usize;
        let comma = text[prev_end..s]
            .find(',')
            .map(|k| prev_end + k)
            .unwrap_or(prev_end);
        Splice {
            start: comma,
            end: e,
            text: String::new(),
        }
    } else {
        // первый: узел + запятая после него
        let next_start = doc.span(kids[1]).0;
        Splice {
            start: s,
            end: next_start,
            text: String::new(),
        }
    }
}

/// Вставить тело в пустой контейнер: с переносами (pretty) или inline.
fn empty_insert(doc: &Json, text: &str, parent: u32, body: &str, st: &Style) -> Splice {
    let p = doc.n(parent);
    let (open, close) = (p.start as usize + 1, p.end as usize - 1);
    if st.pretty {
        let li = line_indent(text, p.start as usize);
        Splice {
            start: open,
            end: close,
            text: format!("\n{li}{}{body}\n{li}", st.unit),
        }
        // минифицированный, но с пробелами (`{ }`): пробелы остаются с двух сторон
    } else if !text[open..close].trim().is_empty() {
        Splice {
            start: open,
            end: close,
            text: body.to_string(),
        }
    } else {
        let inner = &text[open..close];
        Splice {
            start: open,
            end: close,
            text: format!("{inner}{body}{inner}"),
        }
    }
}

/// Куда и с каким разделителем дописать последний член контейнера.
fn append_sep<'a>(
    doc: &Json,
    text: &'a str,
    parent: u32,
    kids: &[u32],
) -> (usize, String, &'a str) {
    // unwrap: оба вызывающих проверяют !kids.is_empty() — last() не None
    let last = *kids.last().unwrap();
    let (ls, _) = doc.span(last);
    let pos = doc.n(last).end as usize;
    let open = doc.n(parent).start as usize + 1;
    let sep = if kids.len() >= 2 {
        let pe = doc.n(kids[kids.len() - 2]).end as usize;
        let comma = text[pe..ls].find(',').map(|k| pe + k).unwrap_or(pe);
        text[comma + 1..ls].to_string()
    } else {
        let w = &text[open..ls];
        if w.contains('\n') || !(w.is_empty() && doc.style().space_comma) {
            w.to_string()
        } else {
            " ".to_string()
        }
    };
    (pos, sep, line_indent(text, ls))
}

#[allow(clippy::too_many_arguments)]
fn put_splices(
    doc: &Json,
    text: &str,
    steps: &[String],
    src: &ValueSrc,
    op: &str,
    upsert: bool,
    path: &str,
) -> Result<Vec<Splice>> {
    let (last, head) = steps.split_last().expect("a non-empty path");
    let parent = if head.is_empty() {
        ROOT
    } else {
        resolve(doc, head, op)?.node
    };
    let p = doc.n(parent);
    let st = doc.style();
    match p.kind {
        Kind::Object => {
            if let Some(existing) = doc.member(parent, last) {
                if !upsert {
                    return Err(Error::apply(format!(
                        "{op}: the key {last:?} at the path {path:?} already exists — use set"
                    )));
                }
                let n = doc.n(existing);
                return Ok(vec![Splice {
                    start: n.start as usize,
                    end: n.end as usize,
                    text: src.print(line_indent(text, n.start as usize), &st),
                }]);
            }
            let body = |li: &str| {
                let mut b = serde_json::to_string(last).unwrap_or_default();
                b.push_str(if st.space_colon { ": " } else { ":" });
                b.push_str(&src.print(li, &st));
                b
            };
            let kids = doc.kids(parent);
            if kids.is_empty() {
                let li = format!("{}{}", line_indent(text, p.start as usize), st.unit);
                Ok(vec![empty_insert(doc, text, parent, &body(&li), &st)])
            } else {
                let (pos, sep, li) = append_sep(doc, text, parent, &kids);
                Ok(vec![Splice {
                    start: pos,
                    end: pos,
                    text: format!(",{sep}{}", body(li)),
                }])
            }
        }
        Kind::Array => {
            let kids = doc.kids(parent);
            let idx = if last == "-" {
                kids.len()
            } else {
                parse_index(last).ok_or_else(|| {
                    Error::apply(format!(
                        "{op}: the step {last:?} at the path {path:?} is not an array index"
                    ))
                })?
            };
            if idx > kids.len() {
                return Err(Error::apply(format!(
                    "{op}: path {path:?}: the index {idx} is outside the array of {} element(s)",
                    kids.len()
                )));
            }
            if idx == kids.len() {
                if kids.is_empty() {
                    let li = format!("{}{}", line_indent(text, p.start as usize), st.unit);
                    return Ok(vec![empty_insert(
                        doc,
                        text,
                        parent,
                        &src.print(&li, &st),
                        &st,
                    )]);
                }
                let (pos, sep, li) = append_sep(doc, text, parent, &kids);
                return Ok(vec![Splice {
                    start: pos,
                    end: pos,
                    text: format!(",{sep}{}", src.print(li, &st)),
                }]);
            }
            let (cs, _) = doc.span(kids[idx]);
            let open = p.start as usize + 1;
            let ws_after = if idx > 0 {
                let pe = doc.n(kids[idx - 1]).end as usize;
                let comma = text[pe..cs].find(',').map(|k| pe + k).unwrap_or(pe);
                text[comma + 1..cs].to_string()
            } else if cs > open {
                text[open..cs].to_string()
            } else if st.space_comma {
                " ".to_string()
            } else {
                String::new()
            };
            Ok(vec![Splice {
                start: cs,
                end: cs,
                text: format!("{},{ws_after}", src.print(line_indent(text, cs), &st)),
            }])
        }
        _ => Err(Error::apply(format!(
            "{op}: path {path:?}: the parent is neither an object nor an array"
        ))),
    }
}

// ── Операции ────────────────────────────────────────────────────────────────

pub fn step(text: &str, op: &str, args: &[Value]) -> Result<super::StepOut> {
    let doc = parse(text)?;
    let splices = step_splices(&doc, text, op, args)?;
    let w = window(&doc, &splices);
    Ok(super::StepOut::new(splices, w))
}

/// Окно повторной проверки L1: дети корня, которых коснулись замены, и их
/// соседи — разделители между детьми оказываются внутри окна. `None` —
/// проверка всего текста (правка в скобках корня, скалярный корень, без детей).
fn window(doc: &Json, splices: &[Splice]) -> Option<(usize, usize, char, char)> {
    let root = doc.n(ROOT);
    let (open, close) = match root.kind {
        Kind::Object => (b'{', b'}'),
        Kind::Array => (b'[', b']'),
        _ => return None,
    };
    let (rs, re) = (root.start as usize, root.end as usize);
    if splices.iter().any(|s| s.start <= rs || s.end >= re) {
        return None;
    }
    let kids = doc.kids(ROOT);
    let mut hit: Option<(usize, usize)> = None;
    for (k, &id) in kids.iter().enumerate() {
        let (cs, ce) = doc.span(id);
        if splices.iter().any(|s| cs <= s.end && ce >= s.start) {
            hit = Some((hit.map_or(k, |h| h.0), k));
        }
    }
    let (first, last) = hit?;
    let lo = first.saturating_sub(1);
    let hi = (last + 1).min(kids.len() - 1);
    Some((
        doc.span(kids[lo]).0,
        doc.span(kids[hi]).1,
        open as char,
        close as char,
    ))
}

fn step_splices(doc: &Json, text: &str, op: &str, args: &[Value]) -> Result<Vec<Splice>> {
    match op {
        "set" => {
            arity(args, op, 2)?;
            let loc = resolve(doc, &parse_pointer(arg_s(args, op, 0)?)?, op)?;
            let n = doc.n(loc.node);
            let mut out = String::new();
            print_value(
                &args[1],
                line_indent(text, n.start as usize),
                &doc.style(),
                &mut out,
            );
            Ok(vec![Splice {
                start: n.start as usize,
                end: n.end as usize,
                text: out,
            }])
        }
        "remove" => {
            arity(args, op, 1)?;
            let path = arg_s(args, op, 0)?;
            let steps = parse_pointer(path)?;
            if steps.is_empty() {
                return Err(Error::apply(
                    "remove: the path is empty — the document root cannot be removed".to_string(),
                ));
            }
            let loc = resolve(doc, &steps, op)?;
            Ok(vec![remove_splice(doc, text, loc)])
        }
        "insert" | "put" => {
            arity(args, op, 2)?;
            let path = arg_s(args, op, 0)?;
            let steps = parse_pointer(path)?;
            if steps.is_empty() {
                return Err(Error::apply(format!(
                    "{op}: the path is empty — inserting a root is not supported"
                )));
            }
            put_splices(
                doc,
                text,
                &steps,
                &ValueSrc::Val(&args[1]),
                op,
                op == "put",
                path,
            )
        }
        "rename_key" => {
            arity(args, op, 2)?;
            let (path, new_key) = (arg_s(args, op, 0)?, arg_s(args, op, 1)?);
            let loc = resolve(doc, &parse_pointer(path)?, op)?;
            let n = doc.n(loc.node);
            if n.key_s == 0 {
                return Err(Error::apply(format!(
                    "{op}: the path {path:?} does not point at an object member"
                )));
            }
            let cur = &text[n.key_s as usize..n.key_e as usize];
            if serde_json::to_string(new_key).unwrap_or_default() != cur
                && doc.member(loc.parent, new_key).is_some()
            {
                return Err(Error::apply(format!(
                    "{op}: the key {new_key:?} already exists in the object {path:?}"
                )));
            }
            Ok(vec![Splice {
                start: n.key_s as usize,
                end: n.key_e as usize,
                text: serde_json::to_string(new_key).unwrap_or_default(),
            }])
        }
        "move" => {
            arity(args, op, 2)?;
            let (from, to) = (arg_s(args, op, 0)?, arg_s(args, op, 1)?);
            let (from_steps, to_steps) = (parse_pointer(from)?, parse_pointer(to)?);
            if from_steps.is_empty() {
                return Err(Error::apply(
                    "move: the document root cannot be moved".to_string(),
                ));
            }
            if to_steps.is_empty() {
                return Err(Error::apply(
                    "move: the destination is the document root — use set with an empty path",
                ));
            }
            let loc = resolve(doc, &from_steps, op)?;
            let ns = doc.n(loc.node).start as usize;
            let raw = text[ns..doc.n(loc.node).end as usize].to_string();
            let src_indent = line_indent(text, ns).len();
            let rm = remove_splice(doc, text, loc);
            let mid = super::apply_splices(text, std::slice::from_ref(&rm));
            let doc2 = parse(&mid)?;
            let sp2 = put_splices(
                &doc2,
                &mid,
                &to_steps,
                &ValueSrc::Raw {
                    text: raw,
                    indent: src_indent,
                },
                op,
                true,
                to,
            )?;
            // координаты промежуточного текста → исходного
            let shift = rm.end - rm.start;
            let rm_start = rm.start;
            let mut out = vec![rm];
            for mut s in sp2 {
                if s.start >= rm_start {
                    s.start += shift;
                    s.end += shift;
                }
                out.push(s);
            }
            super::normalize(out)
        }
        _ => Err(Error::program(format!("json: unknown operation {op:?}"))),
    }
}

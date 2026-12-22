//! HTML/XML: один движок (этап 3) — токенайзер (теги; атрибуты в `"`, `'`
//! и без кавычек; комментарии; doctype; CDATA; инструкции обработки; сырой
//! текст `script`, `style`, `textarea`, `title`) и построитель дерева с
//! байтовыми диапазонами у каждого узла и атрибута. Без regex.
//!
//! - Режим HTML (`html`, `htm`): имена без учёта регистра; void-элементы без
//!   закрывающего тега; необязательные закрывающие теги (`li`, `p`, `td`…)
//!   закрываются неявно — как в браузере; незакрытое к концу файла тоже.
//! - Режим XML (`xml`, `svg`): строго — все элементы закрыты, `/>` разрешён,
//!   один корень, имена с учётом регистра, атрибуты в кавычках и без дублей.
//! - Шаблоны Jinja/Handlebars (`{{ }}`, `{% %}`) — обычный текст.
//! - Документ, который движок разобрать не может, — Err до правки.
//!
//! Адрес — подмножество селекторов: `tag`, `#id`, `.class` (несколько),
//! `[attr=value]`, `[i]` (i-й среди подходящих); «потомок» (пробел) и
//! «ребёнок» (`>`). По умолчанию первый матч в порядке документа;
//! последний аргумент `true` — все матчи.
//!
//! Операции (аргументы позиционные; `sel` — селектор, `markup` — разметка,
//! проверяется на сбалансированность до вставки):
//!   set_attr(sel, name, value)      remove_attr(sel, name)
//!   set_text(sel, text)             set_html(sel, markup)
//!   insert_child(sel, i, markup)    i = -1 — в конец (среди дочерних элементов)
//!   insert_before(sel, markup)      remove_element(sel)
//!   wrap_element(sel, open_tag, close_tag)   replace_element(sel, markup)
//!   add_class(sel, class)           remove_class(sel, class)

use std::borrow::Cow;

use serde_json::Value;

use super::{
    Splice, arg_b, arg_i, arg_s, arg_vs, arity_range, detect_unit, line_indent, normalize,
};
use crate::error::{Error, Result};

/// `val_s == NOVAL` — атрибут без значения.
pub const NOVAL: u32 = u32::MAX;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Html,
    Xml,
}

#[derive(Clone, Copy)]
pub struct Attr {
    pub name_s: u32,
    pub name_e: u32,
    pub val_s: u32,
    pub val_e: u32,
    /// Кавычка значения: `"`, `'`, 0 — без кавычек.
    pub quote: u8,
    /// Начало пробелов перед атрибутом (для удаления).
    pub lead: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NK {
    Root,
    Element,
    Text,
    Comment,
    Doctype,
    Cdata,
    Pi,
}

#[derive(Clone, Copy)]
pub struct HNode {
    pub kind: NK,
    pub s: u32,
    pub e: u32,
    pub name_s: u32,
    pub name_e: u32,
    /// Позиция сразу после `>` открывающего тега.
    pub open_end: u32,
    /// Диапазон закрывающего тега (0 — нет: void, `/>`, закрыт неявно).
    pub close_s: u32,
    pub close_e: u32,
    pub attr_s: u32,
    pub attr_n: u32,
    pub parent: u32,
    pub first: u32,
    pub last: u32,
    pub next: u32,
    pub self_closing: bool,
}

pub struct Tree<'a> {
    pub text: &'a str,
    pub mode: Mode,
    pub nodes: Vec<HNode>,
    pub attrs: Vec<Attr>,
}

const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
const RAW: &[&str] = &[
    "script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes",
];
/// Сырой текст без экранирования (в `textarea`/`title` сущности всё же разбираются).
const RAW_RAW: &[&str] = &["script", "style", "xmp", "iframe", "noembed", "noframes"];
const P_CLOSERS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "center",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "ul",
    "listing",
    "plaintext",
    "xmp",
];

fn is_name_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b':' || b >= 0x80
}

fn find(t: &[u8], from: usize, pat: &[u8]) -> Option<usize> {
    let first = *pat.first()?;
    let mut i = from;
    loop {
        let k = t[i..].iter().position(|&b| b == first)? + i;
        if k + pat.len() <= t.len() && &t[k..k + pat.len()] == pat {
            return Some(k);
        }
        i = k + 1;
    }
}

// ── Токенайзер + построитель дерева ─────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum TK {
    Text,
    Open,
    Close,
    Comment,
    Doctype,
    Cdata,
    Pi,
}

struct Tok {
    k: TK,
    s: usize,
    e: usize,
    ns: usize,
    ne: usize,
    a_s: u32,
    a_n: u32,
    sc: bool,
}

impl Tok {
    fn simple(k: TK, s: usize, e: usize) -> Tok {
        Tok {
            k,
            s,
            e,
            ns: 0,
            ne: 0,
            a_s: 0,
            a_n: 0,
            sc: false,
        }
    }
}

struct B<'a> {
    t: &'a [u8],
    i: usize,
    mode: Mode,
    /// Строить узлы (false — только проверка/балансировка).
    build: bool,
    /// Фрагмент: к концу всё должно быть закрыто (проверка вставляемой разметки).
    fragment: bool,
    nodes: Vec<HNode>,
    attrs: Vec<Attr>,
    /// Открытые элементы: (name_s, name_e, id); [0] — корень.
    stack: Vec<(u32, u32, u32)>,
    /// Сырой текст: диапазон имени элемента, до `</name`.
    raw: Option<(u32, u32)>,
    roots: u32,
}

impl<'a> B<'a> {
    fn err(&self, msg: &str) -> Error {
        let pos = self.i.min(self.t.len());
        let head = &self.t[..pos];
        let line = head.iter().filter(|&&b| b == b'\n').count() + 1;
        let col = head.len() - head.iter().rposition(|&b| b == b'\n').map_or(0, |k| k + 1) + 1;
        let lang = if self.mode == Mode::Html {
            "HTML"
        } else {
            "XML"
        };
        Error::apply(format!("{lang}: {msg} (line {line}, column {col})"))
    }

    fn at(&self, k: usize) -> u8 {
        self.t.get(self.i + k).copied().unwrap_or(0)
    }

    fn starts(&self, pat: &[u8]) -> bool {
        self.t[self.i..].starts_with(pat)
    }

    /// Диапазон имени == `s` (для HTML `s` — в нижнем регистре).
    fn eq(&self, a: u32, b: u32, s: &str) -> bool {
        self.eq_str(a as usize, b as usize, s)
    }

    fn eq_str(&self, a: usize, b: usize, s: &str) -> bool {
        let x = &self.t[a..b];
        if self.mode == Mode::Xml {
            x == s.as_bytes()
        } else {
            x.len() == s.len()
                && x.iter()
                    .zip(s.bytes())
                    .all(|(u, v)| u.to_ascii_lowercase() == v)
        }
    }

    fn eq_rr(&self, a: usize, b: usize, c: usize, d: usize) -> bool {
        let (x, y) = (&self.t[a..b], &self.t[c..d]);
        if self.mode == Mode::Xml {
            x == y
        } else {
            x.len() == y.len()
                && x.iter()
                    .zip(y.iter())
                    .all(|(u, v)| u.eq_ignore_ascii_case(v))
        }
    }

    fn next_tok(&mut self) -> Result<Option<Tok>> {
        let t = self.t;
        if let Some((ns, ne)) = self.raw {
            // сырой текст до закрывающего тега этого же элемента
            let s = self.i;
            let mut j = s;
            let mut end = None;
            while let Some(k) = find(t, j, b"</") {
                let q = k + 2 + (ne - ns) as usize;
                if q <= t.len()
                    && self.eq_rr(k + 2, q, ns as usize, ne as usize)
                    && t.get(q)
                        .is_none_or(|b| super::is_ws(*b) || *b == b'>' || *b == b'/')
                {
                    end = Some(k);
                    break;
                }
                j = k + 2;
            }
            self.raw = None;
            match end {
                Some(p) => {
                    self.i = p;
                    if p > s {
                        return Ok(Some(Tok::simple(TK::Text, s, p)));
                    }
                }
                None => {
                    self.i = t.len();
                    return Ok(Some(Tok::simple(TK::Text, s, t.len())));
                }
            }
        }
        let s = self.i;
        if s >= t.len() {
            return Ok(None);
        }
        if t[s] != b'<' {
            let e = t[s..]
                .iter()
                .position(|&b| b == b'<')
                .map(|k| s + k)
                .unwrap_or(t.len());
            self.i = e;
            return Ok(Some(Tok::simple(TK::Text, s, e)));
        }
        if self.starts(b"<!--") {
            // `<!-->` и `<!--->` — пустой комментарий
            if self.at(4) == b'>' {
                self.i = s + 5;
                return Ok(Some(Tok::simple(TK::Comment, s, s + 5)));
            }
            if self.at(4) == b'-' && self.at(5) == b'>' {
                self.i = s + 6;
                return Ok(Some(Tok::simple(TK::Comment, s, s + 6)));
            }
            let e = match find(t, s + 4, b"-->") {
                Some(p) => p + 3,
                None if self.mode == Mode::Html => t.len(),
                None => {
                    self.i = t.len();
                    return Err(self.err("an unterminated comment"));
                }
            };
            self.i = e;
            return Ok(Some(Tok::simple(TK::Comment, s, e)));
        }
        if self.starts(b"<![CDATA[") {
            let Some(p) = find(t, s + 9, b"]]>") else {
                self.i = t.len();
                return Err(self.err("an unterminated CDATA section"));
            };
            self.i = p + 3;
            return Ok(Some(Tok::simple(TK::Cdata, s, p + 3)));
        }
        if self.starts(b"<!") {
            let doctype = t.len() >= s + 9 && t[s + 2..s + 9].eq_ignore_ascii_case(b"doctype");
            if doctype {
                let (mut depth, mut j) = (0i32, s + 2);
                while j < t.len() {
                    match t[j] {
                        b'[' => depth += 1,
                        b']' => depth -= 1,
                        b'>' if depth <= 0 => break,
                        _ => {}
                    }
                    j += 1;
                }
                if j >= t.len() {
                    self.i = t.len();
                    return Err(self.err("an unterminated doctype"));
                }
                self.i = j + 1;
                return Ok(Some(Tok::simple(TK::Doctype, s, j + 1)));
            }
            if self.mode == Mode::Xml {
                return Err(self.err("an unknown declaration `<!…`"));
            }
            // фиктивный комментарий (как в HTML): до первого '>'
            let e = t[s..]
                .iter()
                .position(|&b| b == b'>')
                .map(|k| s + k + 1)
                .unwrap_or(t.len());
            self.i = e;
            return Ok(Some(Tok::simple(TK::Comment, s, e)));
        }
        if self.starts(b"<?") {
            let e = match find(t, s + 2, b"?>") {
                Some(p) => Some(p + 2),
                None if self.mode == Mode::Html => {
                    t[s..].iter().position(|&b| b == b'>').map(|k| s + k + 1)
                }
                None => None,
            };
            let Some(e) = e else {
                self.i = t.len();
                return Err(self.err("an unterminated processing instruction `<?…`"));
            };
            self.i = e;
            return Ok(Some(Tok::simple(TK::Pi, s, e)));
        }
        if self.at(1) == b'/' {
            if is_name_start(self.at(2)) {
                return self.close_tag(s);
            }
            if self.mode == Mode::Html {
                if self.at(2) == b'>' {
                    self.i = s + 3; // `</>` игнорируется
                    return self.next_tok();
                }
                let e = t[s..]
                    .iter()
                    .position(|&b| b == b'>')
                    .map(|k| s + k + 1)
                    .unwrap_or(t.len());
                self.i = e;
                return Ok(Some(Tok::simple(TK::Comment, s, e)));
            }
            return Err(self.err("an element name is expected after `</`"));
        }
        if is_name_start(self.at(1)) {
            return self.open_tag(s).map(Some);
        }
        if self.mode == Mode::Xml {
            return Err(self.err("a bare `<` is not allowed (in XML, escape text as &lt;)"));
        }
        self.i = s + 1; // одиночный «<» — текст
        Ok(Some(Tok::simple(TK::Text, s, s + 1)))
    }

    fn close_tag(&mut self, s: usize) -> Result<Option<Tok>> {
        let t = self.t;
        let ns = s + 2;
        let mut i = ns;
        while i < t.len() && !super::is_ws(t[i]) && t[i] != b'>' && t[i] != b'/' {
            i += 1;
        }
        let ne = i;
        while i < t.len() && t[i] != b'>' {
            i += 1;
        }
        if i >= t.len() {
            self.i = t.len();
            return Err(self.err("an unterminated closing tag"));
        }
        if self.mode == Mode::Xml && t[ne..i].iter().any(|&b| !super::is_ws(b)) {
            self.i = s;
            return Err(self.err("a closing tag cannot have attributes"));
        }
        self.i = i + 1;
        Ok(Some(Tok {
            k: TK::Close,
            s,
            e: i + 1,
            ns,
            ne,
            a_s: 0,
            a_n: 0,
            sc: false,
        }))
    }

    fn open_tag(&mut self, s: usize) -> Result<Tok> {
        let t = self.t;
        let mut i = s + 1;
        let ns = i;
        while i < t.len() && !super::is_ws(t[i]) && t[i] != b'>' && t[i] != b'/' {
            i += 1;
        }
        let ne = i;
        let a_s = self.attrs.len() as u32;
        let mut sc = false;
        loop {
            let lead = i;
            while i < t.len() && super::is_ws(t[i]) {
                i += 1;
            }
            if i >= t.len() {
                self.i = t.len();
                return Err(self.err("an unterminated tag"));
            }
            match t[i] {
                b'>' => {
                    i += 1;
                    break;
                }
                b'/' => {
                    if t.get(i + 1) == Some(&b'>') {
                        i += 2;
                        sc = true;
                        break;
                    }
                    i += 1; // лишний «/» игнорируется (HTML)
                }
                _ => {
                    let an_s = i;
                    while i < t.len()
                        && !super::is_ws(t[i])
                        && t[i] != b'>'
                        && t[i] != b'/'
                        && t[i] != b'='
                    {
                        i += 1;
                    }
                    let an_e = i;
                    if an_e == an_s {
                        i += 1;
                        continue;
                    }
                    let (mut val_s, mut val_e, mut quote) = (NOVAL, NOVAL, 0u8);
                    let mut j = i;
                    while j < t.len() && super::is_ws(t[j]) {
                        j += 1;
                    }
                    if t.get(j) == Some(&b'=') {
                        j += 1;
                        while j < t.len() && super::is_ws(t[j]) {
                            j += 1;
                        }
                        match t.get(j).copied() {
                            Some(q @ (b'"' | b'\'')) => {
                                j += 1;
                                val_s = j as u32;
                                while j < t.len() && t[j] != q {
                                    j += 1;
                                }
                                if j >= t.len() {
                                    self.i = t.len();
                                    return Err(self.err("an unterminated attribute quote"));
                                }
                                val_e = j as u32;
                                quote = q;
                                j += 1;
                            }
                            Some(b'>') => {
                                // `a=>`: пустое значение
                                val_s = j as u32;
                                val_e = j as u32;
                            }
                            Some(_) => {
                                val_s = j as u32;
                                while j < t.len() && !super::is_ws(t[j]) && t[j] != b'>' {
                                    j += 1;
                                }
                                val_e = j as u32;
                            }
                            None => {
                                self.i = t.len();
                                return Err(self.err("an unterminated tag"));
                            }
                        }
                    }
                    if self.mode == Mode::Xml && quote == 0 && val_s != NOVAL {
                        self.i = an_s;
                        return Err(self.err("in XML, an attribute value must be quoted"));
                    }
                    i = j;
                    self.attrs.push(Attr {
                        name_s: an_s as u32,
                        name_e: an_e as u32,
                        val_s,
                        val_e,
                        quote,
                        lead: lead as u32,
                    });
                }
            }
        }
        self.i = i;
        Ok(Tok {
            k: TK::Open,
            s,
            e: i,
            ns,
            ne,
            a_s,
            a_n: self.attrs.len() as u32 - a_s,
            sc,
        })
    }

    fn add(&mut self, kind: NK, s: usize, e: usize) -> u32 {
        if !self.build {
            return 0;
        }
        let id = self.nodes.len() as u32;
        let p = self.stack.last().map_or(0, |x| x.2);
        self.nodes.push(HNode {
            kind,
            s: s as u32,
            e: e as u32,
            name_s: 0,
            name_e: 0,
            open_end: 0,
            close_s: 0,
            close_e: 0,
            attr_s: 0,
            attr_n: 0,
            parent: p,
            first: 0,
            last: 0,
            next: 0,
            self_closing: false,
        });
        let last = self.nodes[p as usize].last;
        if last == 0 {
            self.nodes[p as usize].first = id;
        } else {
            self.nodes[last as usize].next = id;
        }
        self.nodes[p as usize].last = id;
        id
    }

    fn finish_implicit(&mut self) {
        let (_, _, id) = self.stack.pop().expect("the root remains");
        if self.build {
            let n = &self.nodes[id as usize];
            let e = if n.last != 0 {
                self.nodes[n.last as usize].e
            } else {
                n.open_end
            };
            self.nodes[id as usize].e = e;
        }
    }

    /// Закрыть неявно всё до ближайшего `names` (включительно), пока не
    /// встретили границу `stop`.
    fn close_through(&mut self, names: &[&str], stop: &[&str]) {
        for d in (1..self.stack.len()).rev() {
            let (ns, ne, _) = self.stack[d];
            if names.iter().any(|n| self.eq(ns, ne, n)) {
                while self.stack.len() > d {
                    self.finish_implicit();
                }
                return;
            }
            if stop.iter().any(|n| self.eq(ns, ne, n)) {
                return;
            }
        }
    }

    fn top_is(&self, name: &str) -> bool {
        let (ns, ne, _) = *self.stack.last().expect("the root");
        self.eq(ns, ne, name)
    }

    /// Необязательные закрывающие теги HTML: новый открывающий тег закрывает
    /// открытый элемент того же типа (как в браузере).
    fn implied_start(&mut self, ns: u32, ne: u32) {
        if self.eq(ns, ne, "li") {
            self.close_through(
                &["li"],
                &[
                    "ul", "ol", "table", "td", "th", "caption", "html", "template", "applet",
                    "object", "marquee",
                ],
            );
        } else if self.eq(ns, ne, "dd") || self.eq(ns, ne, "dt") {
            self.close_through(
                &["dd", "dt"],
                &["dl", "html", "table", "td", "th", "caption", "template"],
            );
        } else if P_CLOSERS.iter().any(|n| self.eq(ns, ne, n)) {
            self.close_through(
                &["p"],
                &[
                    "button", "html", "table", "td", "th", "caption", "applet", "object",
                    "marquee", "template",
                ],
            );
        } else if self.eq(ns, ne, "option") {
            if self.top_is("option") {
                self.finish_implicit();
            }
        } else if self.eq(ns, ne, "optgroup") {
            if self.top_is("option") {
                self.finish_implicit();
            }
            if self.top_is("optgroup") {
                self.finish_implicit();
            }
        } else if self.eq(ns, ne, "tr") {
            self.close_through(&["tr"], &["table", "html", "template"]);
        } else if self.eq(ns, ne, "td") || self.eq(ns, ne, "th") {
            self.close_through(&["td", "th"], &["tr", "table", "html", "template"]);
        } else if self.eq(ns, ne, "tbody") || self.eq(ns, ne, "thead") || self.eq(ns, ne, "tfoot") {
            self.close_through(&["tbody", "thead", "tfoot"], &["table", "html", "template"]);
        }
    }

    fn open(&mut self, tok: Tok) -> Result<()> {
        let t = self.t;
        if self.mode == Mode::Html {
            self.implied_start(tok.ns as u32, tok.ne as u32);
        }
        if self.mode == Mode::Xml {
            for a in tok.a_s..tok.a_s + tok.a_n {
                let x = &self.attrs[a as usize];
                for b in tok.a_s..a {
                    let y = &self.attrs[b as usize];
                    if t[x.name_s as usize..x.name_e as usize]
                        == t[y.name_s as usize..y.name_e as usize]
                    {
                        self.i = tok.s;
                        return Err(self.err("a duplicate attribute"));
                    }
                }
            }
            if self.stack.len() == 1 && !self.fragment {
                self.roots += 1;
                if self.roots > 1 {
                    self.i = tok.s;
                    return Err(self.err("a second root element"));
                }
            }
        }
        let id = self.add(NK::Element, tok.s, tok.e);
        if self.build {
            let n = &mut self.nodes[id as usize];
            n.name_s = tok.ns as u32;
            n.name_e = tok.ne as u32;
            n.open_end = tok.e as u32;
            n.attr_s = tok.a_s;
            n.attr_n = tok.a_n;
        }
        let void = self.mode == Mode::Html
            && !tok.sc
            && VOID
                .iter()
                .any(|v| self.eq(tok.ns as u32, tok.ne as u32, v));
        let foreign = self.mode == Mode::Html && tok.sc && {
            t[tok.ns..tok.ne].contains(&b':')
                || self.stack[1..]
                    .iter()
                    .any(|&(a, b, _)| self.eq(a, b, "svg") || self.eq(a, b, "math"))
        };
        if !self.build {
            self.attrs.truncate(tok.a_s as usize);
        }
        if void || (tok.sc && (self.mode == Mode::Xml || foreign)) {
            if self.build {
                self.nodes[id as usize].self_closing = tok.sc;
            }
            return Ok(());
        }
        self.stack.push((tok.ns as u32, tok.ne as u32, id));
        if self.mode == Mode::Html && RAW.iter().any(|v| self.eq(tok.ns as u32, tok.ne as u32, v)) {
            self.raw = Some((tok.ns as u32, tok.ne as u32));
        }
        Ok(())
    }

    fn close(&mut self, tok: Tok) -> Result<()> {
        let mut d = self.stack.len();
        while d > 1 {
            d -= 1;
            let (ns, ne, id) = self.stack[d];
            if self.eq_rr(ns as usize, ne as usize, tok.ns, tok.ne) {
                while self.stack.len() > d + 1 {
                    self.finish_implicit();
                }
                self.stack.pop();
                if self.build {
                    let n = &mut self.nodes[id as usize];
                    n.close_s = tok.s as u32;
                    n.close_e = tok.e as u32;
                    n.e = tok.e as u32;
                }
                return Ok(());
            }
            if self.mode == Mode::Xml {
                let (tns, tne, _) = *self.stack.last().expect("the root");
                self.i = tok.s;
                return Err(Error::apply(format!(
                    "XML: expected </{}>, got </{}> (line {})",
                    String::from_utf8_lossy(&self.t[tns as usize..tne as usize]),
                    String::from_utf8_lossy(&self.t[tok.ns..tok.ne]),
                    self.t[..tok.s].iter().filter(|&&b| b == b'\n').count() + 1
                )));
            }
        }
        if self.fragment {
            // во вставляемой разметке лишний закрывающий тег — не сбалансировано
            self.i = tok.s;
            return Err(self.err("a stray closing tag"));
        }
        // HTML: лишний закрывающий тег игнорируется (как в браузере)
        Ok(())
    }

    fn run(&mut self) -> Result<()> {
        if self.build {
            self.nodes.push(HNode {
                kind: NK::Root,
                s: 0,
                e: self.t.len() as u32,
                name_s: 0,
                name_e: 0,
                open_end: 0,
                close_s: 0,
                close_e: 0,
                attr_s: 0,
                attr_n: 0,
                parent: 0,
                first: 0,
                last: 0,
                next: 0,
                self_closing: false,
            });
        }
        self.stack.push((0, 0, 0));
        while let Some(tok) = self.next_tok()? {
            match tok.k {
                TK::Open => self.open(tok)?,
                TK::Close => self.close(tok)?,
                TK::Text => {
                    if self.mode == Mode::Xml
                        && !self.fragment
                        && self.stack.len() == 1
                        && self.t[tok.s..tok.e].iter().any(|&b| !super::is_ws(b))
                    {
                        self.i = tok.s;
                        return Err(self.err("text outside the root element"));
                    }
                    self.add(NK::Text, tok.s, tok.e);
                }
                TK::Comment => {
                    self.add(NK::Comment, tok.s, tok.e);
                }
                TK::Doctype => {
                    self.add(NK::Doctype, tok.s, tok.e);
                }
                TK::Cdata => {
                    self.add(NK::Cdata, tok.s, tok.e);
                }
                TK::Pi => {
                    self.add(NK::Pi, tok.s, tok.e);
                }
            }
        }
        if self.stack.len() > 1 {
            if self.mode == Mode::Xml || self.fragment {
                let (ns, ne, _) = self.stack[1];
                return Err(Error::apply(format!(
                    "{}: the element <{}> is not closed",
                    if self.mode == Mode::Html {
                        "HTML"
                    } else {
                        "XML"
                    },
                    String::from_utf8_lossy(&self.t[ns as usize..ne as usize])
                )));
            }
            while self.stack.len() > 1 {
                self.finish_implicit();
            }
        }
        Ok(())
    }
}

/// Дерево с диапазонами (L1 + адресация).
pub fn parse(text: &str, mode: Mode) -> Result<Tree<'_>> {
    let mut b = B {
        t: text.as_bytes(),
        i: 0,
        mode,
        build: true,
        fragment: false,
        nodes: Vec::new(),
        attrs: Vec::new(),
        stack: Vec::new(),
        raw: None,
        roots: 0,
    };
    b.run()?;
    Ok(Tree {
        text,
        mode,
        nodes: b.nodes,
        attrs: b.attrs,
    })
}

/// Только L1: токенайзер + балансировка, без построения узлов.
pub fn scan(text: &str, mode: Mode) -> Result<()> {
    B {
        t: text.as_bytes(),
        i: 0,
        mode,
        build: false,
        fragment: false,
        nodes: Vec::new(),
        attrs: Vec::new(),
        stack: Vec::new(),
        raw: None,
        roots: 0,
    }
    .run()
}

/// Вставляемая разметка обязана быть сбалансированной (всё закрыто).
pub fn check_fragment(markup: &str, mode: Mode) -> Result<()> {
    B {
        t: markup.as_bytes(),
        i: 0,
        mode,
        build: false,
        fragment: true,
        nodes: Vec::new(),
        attrs: Vec::new(),
        stack: Vec::new(),
        raw: None,
        roots: 0,
    }
    .run()
    .map_err(|e| Error::apply(format!("the markup is not balanced: {}", e.message)))
}

// ── Экранирование и сущности ────────────────────────────────────────────────

/// Конец атрибута (после закрывающей кавычки значения).
pub(crate) fn attr_end(a: &Attr) -> u32 {
    if a.val_s == NOVAL {
        a.name_e
    } else if a.quote != 0 {
        a.val_e + 1
    } else {
        a.val_e
    }
}

/// Точка вставки нового атрибута: перед `>` (или `/>`), с использованием
/// уже имеющихся пробелов. Возвращает (позиция, нужен ли пробел).
pub(crate) fn attr_insert_pos(text: &str, n: &HNode) -> (usize, bool) {
    let g = n.open_end as usize - 1;
    let slash = usize::from(text.as_bytes()[g - 1] == b'/');
    let mut ins = g - slash;
    while ins > 0 && matches!(text.as_bytes()[ins - 1], b' ' | b'\t' | b'\n' | b'\r') {
        ins -= 1;
    }
    let pad = ins == g - slash;
    // есть пробелы: новый атрибут встаёт после первого из них
    (if pad { ins } else { ins + 1 }, pad)
}

/// Значение можно оставить без кавычек (HTML).
fn unquoted_ok(v: &str) -> bool {
    !v.is_empty()
        && !v.bytes().any(|b| {
            b.is_ascii_whitespace() || matches!(b, b'"' | b'\'' | b'=' | b'<' | b'>' | b'`' | b'&')
        })
}

pub fn escape_text(s: &str, raw: bool) -> String {
    if raw {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

/// `quote` — кавычка существующего атрибута (`"`, `'`) или 0 (без кавычек /
/// атрибут новый): тогда значение печатается в `"`.
pub fn escape_attr(s: &str, quote: u8, mode: Mode) -> String {
    let (q, qe) = if quote == b'\'' {
        (b'\'', "&#39;")
    } else {
        (b'"', "&quot;")
    };
    let mut out = String::new();
    if quote == 0 {
        out.push('"');
    }
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' if mode == Mode::Xml => out.push_str("&lt;"),
            c if c == q as char => out.push_str(qe),
            _ => out.push(c),
        }
    }
    if quote == 0 {
        out.push('"');
    }
    out
}

/// Декодировать базовые сущности значения атрибута (неизвестные — как есть).
fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(k) = rest.find('&') {
        out.push_str(&rest[..k]);
        rest = &rest[k..];
        let Some(e) = rest.find(';').filter(|e| *e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..e];
        let ch = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            _ if name.starts_with("#x") || name.starts_with("#X") => {
                u32::from_str_radix(&name[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if name.starts_with('#') => name[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

// ── Селекторы ───────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
struct Compound {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attrs: Vec<(String, Option<String>)>,
}

struct Selector {
    /// (ребёнок `>` | потомок, составной селектор); комбинация — слева от ним.
    chain: Vec<(bool, Compound)>,
    index: Option<usize>,
}

fn is_sel_name(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b':' || b >= 0x80
}

fn sel_name(t: &[u8], i: &mut usize) -> String {
    let s = *i;
    while *i < t.len() && is_sel_name(t[*i]) {
        *i += 1;
    }
    String::from_utf8_lossy(&t[s..*i]).into_owned()
}

fn parse_compound(t: &[u8], i: &mut usize, index: &mut Option<usize>) -> Result<Compound> {
    let mut c = Compound::default();
    if *i < t.len() && (t[*i] == b'*' || is_sel_name(t[*i])) {
        if t[*i] == b'*' {
            *i += 1;
        } else {
            c.tag = Some(sel_name(t, i));
        }
    }
    loop {
        match t.get(*i) {
            Some(b'#') => {
                *i += 1;
                c.id = Some(sel_name(t, i));
            }
            Some(b'.') => {
                *i += 1;
                let n = sel_name(t, i);
                if n.is_empty() {
                    return Err(Error::apply("selector: an empty class name after '.'"));
                }
                c.classes.push(n);
            }
            Some(b'[') => {
                let e = t[*i..]
                    .iter()
                    .position(|&b| b == b']')
                    .map(|k| *i + k)
                    .ok_or_else(|| Error::apply("selector: no ']'"))?;
                let inner = String::from_utf8_lossy(&t[*i + 1..e]).trim().to_string();
                *i = e + 1;
                if !inner.is_empty() && inner.bytes().all(|b| b.is_ascii_digit()) {
                    *index = Some(inner.parse().unwrap_or(usize::MAX));
                } else if let Some((k, v)) = inner.split_once('=') {
                    let v = v.trim();
                    let v = v
                        .strip_prefix('"')
                        .and_then(|x| x.strip_suffix('"'))
                        .or_else(|| v.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')))
                        .unwrap_or(v);
                    c.attrs.push((k.trim().to_string(), Some(v.to_string())));
                } else {
                    c.attrs.push((inner, None));
                }
            }
            _ => break,
        }
    }
    if c.tag.is_none() && c.id.is_none() && c.classes.is_empty() && c.attrs.is_empty() {
        return Err(Error::apply("selector: an empty compound selector"));
    }
    Ok(c)
}

fn parse_selector(sel: &str) -> Result<Selector> {
    let t = sel.as_bytes();
    let mut i = 0;
    let mut index = None;
    while i < t.len() && super::is_ws(t[i]) {
        i += 1;
    }
    let mut chain = vec![(false, parse_compound(t, &mut i, &mut index)?)];
    loop {
        let before = i;
        while i < t.len() && super::is_ws(t[i]) {
            i += 1;
        }
        if i >= t.len() {
            break;
        }
        let child = if t[i] == b'>' {
            i += 1;
            while i < t.len() && super::is_ws(t[i]) {
                i += 1;
            }
            true
        } else if i == before {
            return Err(Error::apply(format!(
                "selector {sel:?}: an unsupported character '{}'",
                t[i] as char
            )));
        } else {
            false
        };
        if i >= t.len() {
            return Err(Error::apply(format!(
                "selector {sel:?}: the input ends after a combinator"
            )));
        }
        chain.push((child, parse_compound(t, &mut i, &mut index)?));
    }
    Ok(Selector { chain, index })
}

// ── Дерево: доступ и поиск ──────────────────────────────────────────────────

impl<'a> Tree<'a> {
    pub fn name(&self, id: u32) -> &'a str {
        let n = &self.nodes[id as usize];
        &self.text[n.name_s as usize..n.name_e as usize]
    }

    pub fn attrs(&self, el: u32) -> &[Attr] {
        let n = &self.nodes[el as usize];
        &self.attrs[n.attr_s as usize..(n.attr_s + n.attr_n) as usize]
    }

    fn name_eq(&self, a: u32, b: u32, s: &str) -> bool {
        if self.mode == Mode::Xml {
            &self.text[a as usize..b as usize] == s
        } else {
            self.text[a as usize..b as usize].eq_ignore_ascii_case(s)
        }
    }

    /// Индекс атрибута по имени в общем `attrs` (первый при дублях).
    pub fn find_attr(&self, el: u32, name: &str) -> Option<u32> {
        let n = &self.nodes[el as usize];
        (n.attr_s..n.attr_s + n.attr_n).find(|&k| {
            let a = &self.attrs[k as usize];
            self.name_eq(a.name_s, a.name_e, name)
        })
    }

    pub fn attr_text(&self, a: &Attr) -> Cow<'a, str> {
        let text: &'a str = self.text;
        if a.val_s == NOVAL {
            return Cow::Borrowed("");
        }
        let raw = &text[a.val_s as usize..a.val_e as usize];
        if raw.contains('&') {
            Cow::Owned(decode_entities(raw))
        } else {
            Cow::Borrowed(raw)
        }
    }

    /// Все дочерние узлы (любого вида) в порядке документа.
    pub fn children(&self, el: u32) -> Vec<u32> {
        let mut v = Vec::new();
        let mut c = self.nodes[el as usize].first;
        while c != 0 {
            v.push(c);
            c = self.nodes[c as usize].next;
        }
        v
    }

    pub fn element_children(&self, el: u32) -> Vec<u32> {
        self.children(el)
            .into_iter()
            .filter(|&c| self.nodes[c as usize].kind == NK::Element)
            .collect()
    }

    fn has_class(&self, el: u32, class: &str) -> bool {
        self.find_attr(el, "class").is_some_and(|k| {
            self.attr_text(&self.attrs[k as usize])
                .split(|c: char| c.is_whitespace())
                .any(|t| t == class)
        })
    }

    fn matches_compound(&self, el: u32, c: &Compound) -> bool {
        let n = self.nodes[el as usize];
        if let Some(tag) = &c.tag
            && !self.name_eq(n.name_s, n.name_e, tag)
        {
            return false;
        }
        if let Some(id) = &c.id
            && !self
                .find_attr(el, "id")
                .is_some_and(|k| self.attr_text(&self.attrs[k as usize]) == id.as_str())
        {
            return false;
        }
        c.classes.iter().all(|cl| self.has_class(el, cl))
            && c.attrs
                .iter()
                .all(|(name, val)| match (self.find_attr(el, name), val) {
                    (None, _) => false,
                    (Some(k), None) => self.attrs[k as usize].val_s != NOVAL,
                    (Some(k), Some(v)) => self.attr_text(&self.attrs[k as usize]) == v.as_str(),
                })
    }

    fn matches(&self, el: u32, chain: &[(bool, Compound)], k: usize) -> bool {
        if !self.matches_compound(el, &chain[k].1) {
            return false;
        }
        if k == 0 {
            return true;
        }
        let p = self.nodes[el as usize].parent;
        if chain[k].0 {
            return p != 0 && self.matches(p, chain, k - 1);
        }
        let mut a = p;
        while a != 0 {
            if self.matches(a, chain, k - 1) {
                return true;
            }
            a = self.nodes[a as usize].parent;
        }
        false
    }

    /// Матчи селектора в порядке документа.
    pub fn find(&self, sel: &str, all: bool) -> Result<Vec<u32>> {
        let s = parse_selector(sel)?;
        let k = s.chain.len() - 1;
        let hits: Vec<u32> = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.kind == NK::Element)
            .map(|(id, _)| id as u32)
            .filter(|&id| self.matches(id, &s.chain, k))
            .collect();
        if let Some(k) = s.index {
            return Ok(vec![*hits.get(k).ok_or_else(|| {
                Error::apply(format!(
                    "selector {sel:?}: match #{k} not found ({} matches in total)",
                    hits.len()
                ))
            })?]);
        }
        if hits.is_empty() {
            return Err(Error::apply(format!(
                "selector {sel:?}: no match in the document"
            )));
        }
        Ok(if all { hits } else { vec![hits[0]] })
    }
}

// ── Операции ────────────────────────────────────────────────────────────────

fn targets(
    tr: &Tree,
    args: &[Value],
    op: &str,
    sel_k: usize,
    all_k: Option<usize>,
) -> Result<Vec<u32>> {
    let sel = arg_s(args, op, sel_k)?;
    let all = match all_k {
        Some(k) => arg_b(args, op, k)?,
        None => false,
    };
    tr.find(sel, all)
}

/// Отступ строки дочернего узла: свой, если узел открывает строку, иначе отступ строки + единица.
fn child_indent(tr: &Tree, child: u32) -> String {
    let cs = tr.nodes[child as usize].s as usize;
    let ls = tr.text[..cs].rfind('\n').map(|k| k + 1).unwrap_or(0);
    let li = line_indent(tr.text, cs);
    if tr.text[ls..cs].trim().is_empty() {
        li.to_string()
    } else {
        format!("{li}{}", detect_unit(tr.text))
    }
}

enum Inner {
    /// Обычный элемент: диапазон содержимого между тегами.
    Range(usize, usize),
    /// `<el/>`: диапазон `/>` — раскрывается в `<el>…</el>`.
    Slash(usize, usize),
}

fn inner_of(n: &HNode) -> Inner {
    if n.self_closing {
        Inner::Slash(n.open_end as usize - 2, n.open_end as usize)
    } else {
        // закрыт неявно (HTML): концом содержимого служит конец последнего ребёнка
        let end = if n.close_s != 0 {
            n.close_s as usize
        } else {
            n.e as usize
        };
        Inner::Range(n.open_end as usize, end)
    }
}

/// Замена содержимого элемента (текст или разметка).
fn content_splice(tr: &Tree, el: u32, content: &str) -> Splice {
    let n = tr.nodes[el as usize];
    match inner_of(&n) {
        Inner::Range(a, b) => Splice {
            start: a,
            end: b,
            text: content.to_string(),
        },
        Inner::Slash(a, b) => {
            let c = if tr.text.contains('\n') {
                let li = line_indent(tr.text, n.s as usize);
                format!(">\n{li}{}{content}\n{li}", detect_unit(tr.text))
            } else {
                format!(">{content}")
            };
            Splice {
                start: a,
                end: b,
                text: format!("{c}</{}>", tr.name(el)),
            }
        }
    }
}

fn is_void(tr: &Tree, el: u32) -> bool {
    tr.mode == Mode::Html && VOID.contains(&tr.name(el).to_ascii_lowercase().as_str())
}

pub fn step(text: &str, mode: Mode, op: &str, args: &[Value]) -> Result<Vec<Splice>> {
    let tr = parse(text, mode)?;
    let mut v: Vec<Splice> = Vec::new();
    match op {
        "set_attr" => {
            arity_range(args, op, 3, 4)?;
            let (name, value) = (arg_s(args, op, 1)?, arg_vs(args, op, 2)?);
            for el in targets(&tr, args, op, 0, Some(3))? {
                let n = tr.nodes[el as usize];
                match tr.find_attr(el, name) {
                    Some(k) => {
                        let a = tr.attrs[k as usize];
                        if a.val_s == NOVAL {
                            // атрибут без значения → name="value"
                            v.push(Splice {
                                start: a.name_e as usize,
                                end: a.name_e as usize,
                                text: format!("=\"{}\"", escape_attr(&value, b'"', mode)),
                            });
                        } else {
                            // без кавычек — остаётся без кавычек, если значение это допускает
                            let text = if a.quote == 0 && unquoted_ok(&value) {
                                value.clone()
                            } else {
                                escape_attr(&value, a.quote, mode)
                            };
                            v.push(Splice {
                                start: a.val_s as usize,
                                end: a.val_e as usize,
                                text,
                            });
                        }
                    }
                    None => {
                        // перед '>' (или '/>'); имеющиеся пробелы используются
                        let (ins, pad) = attr_insert_pos(text, &n);
                        v.push(Splice {
                            start: ins,
                            end: ins,
                            text: format!(
                                "{}{name}=\"{}\"",
                                if pad { " " } else { "" },
                                escape_attr(&value, b'"', mode)
                            ),
                        });
                    }
                }
            }
        }
        "remove_attr" => {
            arity_range(args, op, 2, 3)?;
            let name = arg_s(args, op, 1)?;
            for el in targets(&tr, args, op, 0, Some(2))? {
                if let Some(k) = tr.find_attr(el, name) {
                    let a = tr.attrs[k as usize];
                    if mode == Mode::Xml
                        && tr.text[a.name_s as usize..a.name_e as usize].starts_with("xmlns")
                    {
                        // иначе префиксы документа останутся несвязанными (оракуль ET: unbound prefix)
                        return Err(Error::apply(format!(
                            "{op}: in XML, the namespace declaration {name:?} is not removed"
                        )));
                    }
                    v.push(Splice {
                        start: a.lead as usize,
                        end: attr_end(&a) as usize,
                        text: String::new(),
                    });
                }
            }
        }
        "set_text" => {
            arity_range(args, op, 2, 3)?;
            let t = arg_vs(args, op, 1)?;
            for el in targets(&tr, args, op, 0, Some(2))? {
                v.push(content_splice(
                    &tr,
                    el,
                    &escape_text(
                        &t,
                        mode == Mode::Html
                            && RAW_RAW.contains(&tr.name(el).to_ascii_lowercase().as_str()),
                    ),
                ));
            }
        }
        "set_html" => {
            arity_range(args, op, 2, 3)?;
            let m = arg_s(args, op, 1)?;
            check_fragment(m, mode)?;
            for el in targets(&tr, args, op, 0, Some(2))? {
                v.push(content_splice(&tr, el, m));
            }
        }
        "insert_child" => {
            arity_range(args, op, 3, 4)?;
            let (i, m) = (arg_i(args, op, 1)?, arg_s(args, op, 2)?);
            check_fragment(m, mode)?;
            for el in targets(&tr, args, op, 0, Some(3))? {
                let n = tr.nodes[el as usize];
                if is_void(&tr, el) {
                    return Err(Error::apply(format!(
                        "{op}: {} is a void element and has no children",
                        tr.name(el)
                    )));
                }
                let kids = tr.element_children(el);
                let idx = if i < 0 { kids.len() } else { i as usize };
                if idx > kids.len() {
                    return Err(Error::apply(format!(
                        "{op}: index {i} is outside the child list ({} children)",
                        kids.len()
                    )));
                }
                let sp = match inner_of(&n) {
                    Inner::Slash(a, b) => {
                        let c = if text.contains('\n') {
                            let li = line_indent(text, n.s as usize);
                            format!(">\n{li}{}{m}\n{li}", detect_unit(text))
                        } else {
                            format!(">{m}")
                        };
                        Splice {
                            start: a,
                            end: b,
                            text: format!("{c}</{}>", tr.name(el)),
                        }
                    }
                    Inner::Range(open_end, close_s) => {
                        let all: Vec<u32> = tr
                            .children(el)
                            .into_iter()
                            .filter(|&c| {
                                let k = tr.nodes[c as usize];
                                !(k.kind == NK::Text
                                    && tr.text[k.s as usize..k.e as usize].trim().is_empty())
                            })
                            .collect();
                        if idx == kids.len() {
                            match all.last() {
                                // в конец: после последнего ребёнка; закрывающий тег — на своей строке
                                Some(&last) => {
                                    let le = tr.nodes[last as usize].e as usize;
                                    let ws = &text[le..close_s];
                                    match ws.find('\n') {
                                        Some(nl) => Splice {
                                            start: le,
                                            end: close_s,
                                            text: format!(
                                                "{}{}{}\n{}",
                                                &ws[..=nl],
                                                child_indent(&tr, last),
                                                m,
                                                &ws[nl + 1..]
                                            ),
                                        },
                                        None => Splice {
                                            start: close_s,
                                            end: close_s,
                                            text: m.to_string(),
                                        },
                                    }
                                }
                                // пустой элемент `<el></el>` или `<el>\n</el>`
                                None => {
                                    let ws = &text[open_end..close_s];
                                    match ws.find('\n') {
                                        Some(_) => {
                                            let li = line_indent(text, n.s as usize);
                                            let unit = detect_unit(text);
                                            Splice {
                                                start: open_end,
                                                end: close_s,
                                                text: format!("\n{li}{unit}{m}\n{li}"),
                                            }
                                        }
                                        None => Splice {
                                            start: close_s,
                                            end: close_s,
                                            text: m.to_string(),
                                        },
                                    }
                                }
                            }
                        } else {
                            // перед элементом-ребёнком idx: новый занимает его место,
                            // тот уходит после с тем же разделителем
                            let c = kids[idx];
                            let cs = tr.nodes[c as usize].s as usize;
                            let prev_end = if idx > 0 {
                                tr.nodes[kids[idx - 1] as usize].e as usize
                            } else {
                                open_end
                            };
                            let ws = &text[prev_end..cs];
                            Splice {
                                start: cs,
                                end: cs,
                                text: if ws.contains('\n') {
                                    format!("{m}{ws}")
                                } else {
                                    m.to_string()
                                },
                            }
                        }
                    }
                };
                v.push(sp);
            }
        }
        "insert_before" => {
            arity_range(args, op, 2, 3)?;
            let m = arg_s(args, op, 1)?;
            check_fragment(m, mode)?;
            for el in targets(&tr, args, op, 0, Some(2))? {
                let s = tr.nodes[el as usize].s as usize;
                v.push(Splice {
                    start: s,
                    end: s,
                    text: m.to_string(),
                });
            }
        }
        "remove_element" => {
            arity_range(args, op, 1, 2)?;
            for el in targets(&tr, args, op, 0, Some(1))? {
                let n = tr.nodes[el as usize];
                // элемент один на своей строке — уходит вместе со строкой
                let (s, e) = (n.s as usize, n.e as usize);
                let b = text.as_bytes();
                let ls = text[..s].rfind('\n').map(|k| k + 1).unwrap_or(0);
                let mut k = e;
                while k < b.len() && (b[k] == b' ' || b[k] == b'\t') {
                    k += 1;
                }
                let alone = text[ls..s].trim().is_empty() && (k >= b.len() || b[k] == b'\n');
                v.push(Splice {
                    start: if alone { ls } else { s },
                    end: if alone && k < b.len() { k + 1 } else { e },
                    text: String::new(),
                });
            }
        }
        "wrap_element" => {
            arity_range(args, op, 3, 4)?;
            let (open, close) = (arg_s(args, op, 1)?, arg_s(args, op, 2)?);
            check_fragment(&format!("{open}{close}"), mode)?;
            for el in targets(&tr, args, op, 0, Some(3))? {
                let n = tr.nodes[el as usize];
                v.push(Splice {
                    start: n.s as usize,
                    end: n.s as usize,
                    text: open.to_string(),
                });
                v.push(Splice {
                    start: n.e as usize,
                    end: n.e as usize,
                    text: close.to_string(),
                });
            }
        }
        "replace_element" => {
            arity_range(args, op, 2, 3)?;
            let m = arg_s(args, op, 1)?;
            check_fragment(m, mode)?;
            for el in targets(&tr, args, op, 0, Some(2))? {
                let n = tr.nodes[el as usize];
                v.push(Splice {
                    start: n.s as usize,
                    end: n.e as usize,
                    text: m.to_string(),
                });
            }
        }
        "add_class" => {
            arity_range(args, op, 2, 3)?;
            let class = arg_s(args, op, 1)?;
            for el in targets(&tr, args, op, 0, Some(2))? {
                match tr.find_attr(el, "class") {
                    None => {
                        let (ins, pad) = attr_insert_pos(text, &tr.nodes[el as usize]);
                        v.push(Splice {
                            start: ins,
                            end: ins,
                            text: format!(
                                "{}class=\"{}\"",
                                if pad { " " } else { "" },
                                escape_attr(class, b'"', mode)
                            ),
                        });
                    }
                    Some(k) => {
                        let a = tr.attrs[k as usize];
                        if a.val_s == NOVAL {
                            v.push(Splice {
                                start: a.name_e as usize,
                                end: a.name_e as usize,
                                text: format!("=\"{}\"", escape_attr(class, b'"', mode)),
                            });
                        } else {
                            if tr.has_class(el, class) {
                                continue; // уже есть
                            }
                            let raw = &text[a.val_s as usize..a.val_e as usize];
                            if raw.is_empty() {
                                v.push(Splice {
                                    start: a.val_s as usize,
                                    end: a.val_s as usize,
                                    text: class.to_string(),
                                });
                            } else if raw.ends_with(|c: char| c.is_whitespace()) {
                                v.push(Splice {
                                    start: a.val_e as usize,
                                    end: a.val_e as usize,
                                    text: class.to_string(),
                                });
                            } else {
                                v.push(Splice {
                                    start: a.val_e as usize,
                                    end: a.val_e as usize,
                                    text: format!(" {class}"),
                                });
                            }
                        }
                    }
                }
            }
        }
        "remove_class" => {
            arity_range(args, op, 2, 3)?;
            let class = arg_s(args, op, 1)?;
            for el in targets(&tr, args, op, 0, Some(2))? {
                let Some(k) = tr.find_attr(el, "class") else {
                    continue;
                };
                let a = tr.attrs[k as usize];
                if a.val_s == NOVAL {
                    continue;
                }
                let val = &text[a.val_s as usize..a.val_e as usize];
                let b = val.as_bytes();
                let mut start = 0usize;
                loop {
                    while start < b.len() && b[start].is_ascii_whitespace() {
                        start += 1;
                    }
                    if start >= b.len() {
                        break;
                    }
                    let mut end = start;
                    while end < b.len() && !b[end].is_ascii_whitespace() {
                        end += 1;
                    }
                    if &val[start..end] == class {
                        // убрать лексему и один соседний пробельный прогон
                        let mut ws_end = end;
                        while ws_end < b.len() && b[ws_end].is_ascii_whitespace() {
                            ws_end += 1;
                        }
                        let (s, e) = if ws_end > end {
                            (start, ws_end)
                        } else if start > 0 {
                            let mut ws = start;
                            while ws > 0 && b[ws - 1].is_ascii_whitespace() {
                                ws -= 1;
                            }
                            (ws, end)
                        } else {
                            (start, end)
                        };
                        v.push(Splice {
                            start: a.val_s as usize + s,
                            end: a.val_s as usize + e,
                            text: String::new(),
                        });
                        break;
                    }
                    start = end;
                }
            }
        }
        _ => {
            return Err(Error::program(format!(
                "{}: unknown operation {op:?}",
                if mode == Mode::Html { "html" } else { "xml" }
            )));
        }
    }
    normalize(v)
}

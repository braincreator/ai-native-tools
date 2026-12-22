//! CSS-слой структурных правок fastapply (этап 4): токенайзер (комментарии,
//! строки, at-правила с блоками и вложенностью, объявления `свойство: значение;`,
//! `!important`, кастомные свойства `--x`; minified и pretty) и правки
//! «скальпелем» — байты вне отредактированного объявления/правила не меняются.
//!
//! Адрес — текст селектора (сравнение после нормализации пробелов) с
//! необязательным контекстом at-правила и индексом среди одинаковых:
//! `set_decl(".btn", "color", "red")`, `set_decl(".btn", "color", "red",
//! "@media (min-width: 600px)")`, `…, "@media (min-width: 600px) > @supports (display: grid)", 1)`.
//!
//! Операции (аргументы позиционные; `ctx` — контекст, `i` — индекс):
//!   set_decl(sel, prop, value, [ctx], [i])
//!   remove_decl(sel, prop, [ctx], [i])
//!   add_rule(sel, decls, [ctx], [i])     decls — строка объявлений или объект
//!   remove_rule(sel, [ctx], [i])
//!   replace_selector(sel, new_sel, [ctx], [i])
//!   append(text)                         дописать в конец (проверяется разбором)

use serde_json::Value;

use super::{Splice, arg_s, arg_vs, arity, arity_range, detect_unit, line_indent, normalize};
use crate::error::{Error, Result};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CK {
    #[default]
    AtStmt,
    AtBlock,
    Rule,
    Decl,
    Comment,
}

#[derive(Clone, Debug, Default)]
pub struct CNode {
    pub kind: CK,
    pub s: usize,
    pub e: usize,
    /// Начало пробелов перед узлом.
    pub lead: usize,
    /// Прелоад (селектор правила / заголовок at-правила) без крайних пробелов.
    pub ps: usize,
    pub pe: usize,
    /// Позиция `{` у блока.
    pub brace: usize,
    pub prop_s: usize,
    pub prop_e: usize,
    pub val_s: usize,
    pub val_e: usize,
    /// Объявление заканчивалось `;`.
    pub semi: bool,
    pub kids: Vec<CNode>,
}

fn css_err(t: &[u8], pos: usize, msg: &str) -> Error {
    let head = &t[..pos.min(t.len())];
    let line = head.iter().filter(|&&b| b == b'\n').count() + 1;
    Error::apply(format!("CSS: {msg} (line {line})"))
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

fn skip_string(t: &[u8], mut i: usize) -> Result<usize> {
    let q = t[i];
    i += 1;
    while i < t.len() {
        match t[i] {
            b'\\' => i += 2,
            b if b == q => return Ok(i + 1),
            _ => i += 1,
        }
    }
    Err(css_err(t, i, "an unterminated string"))
}

fn trim_end(t: &[u8], s: usize, e: usize) -> usize {
    let mut e = e;
    while e > s && super::is_ws(t[e - 1]) {
        e -= 1;
    }
    e
}

fn trim_start(t: &[u8], s: usize, e: usize) -> usize {
    let mut s = s;
    while s < e && super::is_ws(t[s]) {
        s += 1;
    }
    s
}

/// Первый `target` верхнего уровня (вне скобок и строк) в [s, e).
fn top_find(t: &[u8], s: usize, e: usize, target: u8) -> Option<usize> {
    let (mut paren, mut brk) = (0i32, 0i32);
    let mut i = s;
    while i < e {
        match t[i] {
            b'"' | b'\'' => {
                i = skip_string(t, i).unwrap_or(e);
                continue;
            }
            b'(' => paren += 1,
            b')' => paren -= 1,
            b'[' => brk += 1,
            b']' => brk -= 1,
            b if b == target && paren <= 0 && brk <= 0 => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Узлы на одном уровне: до конца текста (вне блока) или до `}` блока.
fn items(t: &[u8], mut i: usize, depth: u32, in_block: bool) -> Result<(Vec<CNode>, usize)> {
    if depth > 200 {
        return Err(Error::apply("CSS: the nesting depth is exceeded"));
    }
    let mut out = Vec::new();
    loop {
        let lead = i;
        while i < t.len() && super::is_ws(t[i]) {
            i += 1;
        }
        if i >= t.len() {
            return Ok((out, i));
        }
        if t[i] == b'}' {
            if in_block {
                return Ok((out, i));
            }
            return Err(css_err(t, i, "a «}» outside a block"));
        }
        if t[i..].starts_with(b"/*") {
            let e =
                find(t, i + 2, b"*/").ok_or_else(|| css_err(t, i, "an unterminated comment"))? + 2;
            out.push(CNode {
                kind: CK::Comment,
                s: i,
                e,
                lead,
                ..Default::default()
            });
            i = e;
            continue;
        }
        let s = i;
        let (mut paren, mut brk) = (0i32, 0i32);
        // 0 — конец текста, 1 — `{`, 2 — `;`, 3 — `}` блока
        let (mut stop, mut brace) = (0u8, 0usize);
        while i < t.len() {
            match t[i] {
                b'"' | b'\'' => {
                    i = skip_string(t, i)?;
                    continue;
                }
                b'/' if t.get(i + 1) == Some(&b'*') => {
                    i = find(t, i + 2, b"*/")
                        .ok_or_else(|| css_err(t, i, "an unterminated comment"))?
                        + 2;
                    continue;
                }
                b'(' => paren += 1,
                b')' => paren -= 1,
                b'[' => brk += 1,
                b']' => brk -= 1,
                b'{' if paren <= 0 && brk <= 0 => {
                    stop = 1;
                    brace = i;
                    break;
                }
                b';' if paren <= 0 && brk <= 0 => {
                    stop = 2;
                    break;
                }
                b'}' if paren <= 0 && brk <= 0 => {
                    if in_block {
                        stop = 3;
                        break;
                    }
                    return Err(css_err(t, i, "a «}» outside a block"));
                }
                _ => {}
            }
            i += 1;
        }
        let is_at = t[s] == b'@';
        if stop == 1 {
            let (kids, j) = items(t, brace + 1, depth + 1, true)?;
            if t.get(j) != Some(&b'}') {
                return Err(css_err(
                    t,
                    brace,
                    "an unterminated block, a «{» is still open",
                ));
            }
            let e = j + 1;
            out.push(CNode {
                kind: if is_at { CK::AtBlock } else { CK::Rule },
                s,
                e,
                lead,
                ps: s,
                pe: trim_end(t, s, brace),
                brace,
                kids,
                ..Default::default()
            });
            i = e;
            continue;
        }
        let e = if stop == 2 { i + 1 } else { trim_end(t, s, i) };
        if is_at {
            out.push(CNode {
                kind: CK::AtStmt,
                s,
                e,
                lead,
                ps: s,
                pe: trim_end(t, s, e),
                ..Default::default()
            });
            i = e;
            continue;
        }
        if !in_block {
            return Err(css_err(t, s, "a declaration outside a block"));
        }
        let colon =
            top_find(t, s, e, b':').ok_or_else(|| css_err(t, s, "a declaration without a «:»"))?;
        out.push(CNode {
            kind: CK::Decl,
            s,
            e,
            lead,
            ps: s,
            pe: e,
            brace: 0,
            prop_s: s,
            prop_e: trim_end(t, s, colon),
            val_s: trim_start(t, colon + 1, trim_end(t, colon + 1, i)),
            val_e: trim_end(t, colon + 1, i),
            semi: stop == 2,
            kids: Vec::new(),
        });
        i = e;
    }
}

/// L1: разобрать таблицу целиком.
pub fn parse(text: &str) -> Result<Vec<CNode>> {
    items(text.as_bytes(), 0, 0, false).map(|(n, _)| n)
}

// ── Адрес: селектор + контекст + индекс ─────────────────────────────────────

/// Нормализация пробелов: схлопнуть, убрать вокруг `> + ~ ,`.
fn norm(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut ws = false;
    for c in s.trim().chars() {
        if c.is_whitespace() {
            ws = !out.is_empty();
            continue;
        }
        let comb = matches!(c, '>' | '+' | '~' | ',');
        if ws && !comb {
            out.push(' ');
        }
        ws = false;
        if comb {
            while out.ends_with(' ') {
                out.pop();
            }
        }
        out.push(c);
    }
    out
}

#[derive(Clone)]
struct RRef<'a> {
    n: &'a CNode,
    /// Цепочка at-правил-предков: снаружи внутрь.
    ctx: Vec<(usize, usize)>,
}

fn flatten<'a>(nodes: &'a [CNode], ctx: &mut Vec<(usize, usize)>, out: &mut Vec<RRef<'a>>) {
    for n in nodes {
        match n.kind {
            CK::Rule => out.push(RRef {
                n,
                ctx: ctx.clone(),
            }),
            CK::AtBlock => {
                out.push(RRef {
                    n,
                    ctx: ctx.clone(),
                });
                let l = ctx.len();
                ctx.push((n.ps, n.pe));
                flatten(&n.kids, ctx, out);
                ctx.truncate(l);
            }
            _ => {}
        }
    }
}

/// Контекст at-правила сравнивается вовсе без пробелов.
fn norm_ctx(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

fn ctx_ok(text: &str, ctx: &[(usize, usize)], parts: &[String]) -> bool {
    ctx.len() >= parts.len()
        && ctx[ctx.len() - parts.len()..]
            .iter()
            .zip(parts)
            .all(|((s, e), p)| norm_ctx(&text[*s..*e]) == *p)
}

fn where_(ctx: &str) -> String {
    if ctx.is_empty() {
        String::new()
    } else {
        format!(" in the context of {ctx:?}")
    }
}

/// Адрес одной строкой: «@media (…) > .btn» (контекст at-правила, затем
/// селектор). Явный аргумент контекста имеет приоритет.
fn split_address<'a>(sel: &'a str, ctx: &'a str) -> (&'a str, &'a str) {
    if !ctx.is_empty() {
        return (sel, ctx);
    }
    if let Some(k) = sel.rfind(" > ") {
        let (c, s) = (&sel[..k], sel[k + 3..].trim_start());
        if c.trim_start().starts_with('@') && !s.is_empty() {
            return (s, c);
        }
    }
    (sel, ctx)
}

/// Цели `kind` (правило или at-правило) по селектору/заголовку, контексту и индексу.
fn find_rules<'a>(
    text: &str,
    nodes: &'a [CNode],
    sel: &str,
    ctx: &str,
    idx: usize,
    op: &str,
    kind: CK,
) -> Result<Vec<RRef<'a>>> {
    let mut all = Vec::new();
    flatten(nodes, &mut Vec::new(), &mut all);
    let (sel, ctx) = split_address(sel, ctx);
    let at = kind == CK::AtBlock;
    let want = if at { norm_ctx(sel) } else { norm(sel) };
    let parts: Vec<String> = ctx
        .split('>')
        .map(norm_ctx)
        .filter(|p| !p.is_empty())
        .collect();
    let hits: Vec<RRef<'a>> = all
        .into_iter()
        .filter(|r| {
            let p = &text[r.n.ps..r.n.pe];
            r.n.kind == kind
                && (if at {
                    norm_ctx(p) == want
                } else {
                    norm(p) == want
                })
                && ctx_ok(text, &r.ctx, &parts)
        })
        .collect();
    let what = if at {
        "the at-rule"
    } else {
        "the rule with the selector"
    };
    if hits.is_empty() {
        return Err(Error::apply(format!(
            "{op}: {what} {sel:?}{} is not found",
            where_(ctx)
        )));
    }
    if idx >= hits.len() {
        return Err(Error::apply(format!(
            "{op}: {what} {sel:?}{}: {} rule(s) in total, the index {idx} was requested",
            where_(ctx),
            hits.len()
        )));
    }
    Ok(vec![hits[idx].clone()])
}

/// At-правило по цепочке контекста (снаружи внутрь).
fn find_at_block<'a>(text: &str, nodes: &'a [CNode], parts: &[String]) -> Result<&'a CNode> {
    let (p, rest) = parts.split_first().expect("a non-empty context");
    let n = nodes
        .iter()
        .find(|n| n.kind == CK::AtBlock && norm_ctx(&text[n.ps..n.pe]) == *p)
        .ok_or_else(|| Error::apply(format!("the at-rule {p:?} is not found")))?;
    if rest.is_empty() {
        Ok(n)
    } else {
        find_at_block(text, &n.kids, rest)
    }
}

fn opt_s(args: &[Value], k: usize) -> String {
    args.get(k)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn opt_i(args: &[Value], op: &str, k: usize) -> Result<Option<usize>> {
    match args.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) if n.as_i64().is_some_and(|i| i >= 0) => {
            Ok(n.as_u64().map(|i| i as usize))
        }
        Some(_) => Err(Error::program(format!(
            "{op}: argument {k} is not a non-negative int (an index)"
        ))),
    }
}

// ── Форматирование по стилю документа ───────────────────────────────────────

fn decls_of(n: &CNode) -> Vec<&CNode> {
    n.kids.iter().filter(|k| k.kind == CK::Decl).collect()
}

fn first_decl(nodes: &[CNode]) -> Option<&CNode> {
    for n in nodes {
        if let Some(d) = decls_of(n).first().copied() {
            return Some(d);
        }
        if let Some(d) = first_decl(&n.kids) {
            return Some(d);
        }
    }
    None
}

fn prop_eq(text: &str, d: &CNode, prop: &str) -> bool {
    let a = &text[d.prop_s..d.prop_e];
    if a.starts_with("--") || prop.starts_with("--") {
        a == prop
    } else {
        a.eq_ignore_ascii_case(prop)
    }
}

/// `свойство: значение;` — пробел после `:` по стилю блока/документа.
fn format_decl(
    text: &str,
    nodes: &[CNode],
    dl: &[&CNode],
    prop: &str,
    value: &str,
    spaced: bool,
) -> String {
    // срез от ':' до значения уже содержит двоеточие и пробелы стиля
    let sep = dl
        .first()
        .copied()
        .or(first_decl(nodes))
        .map_or(if spaced { ": " } else { ":" }, |d| {
            &text[d.prop_e..d.val_s]
        });
    format!("{prop}{sep}{};", value.trim())
}

/// Дописать объявление в блок правила.
fn append_decl(text: &str, n: &CNode, decl: &str, pretty: bool, spaced: bool) -> Splice {
    let close = n.e - 1;
    let open = n.brace + 1;
    if let Some(last) = n.kids.last() {
        let le = last.e;
        let ws = &text[le..close];
        match ws.find('\n') {
            // построчный блок: объявление на строке последнего узла
            Some(nl) => {
                let ls = text[..last.s].rfind('\n').map(|k| k + 1).unwrap_or(0);
                let li = if text[ls..last.s].trim().is_empty() {
                    line_indent(text, last.s).to_string()
                } else {
                    format!("{}{}", line_indent(text, last.s), detect_unit(text))
                };
                Splice {
                    start: le,
                    end: close,
                    text: format!("{}{li}{decl}\n{}", &ws[..=nl], &ws[nl + 1..]),
                }
            }
            None => {
                // строчный блок: `{ a: b; c: d; }` — пробел перед `}` сохраняется
                let semi = last.kind == CK::Decl && !last.semi;
                let head = if semi {
                    if spaced { "; " } else { ";" }
                } else {
                    ws
                };
                Splice {
                    start: le,
                    end: close,
                    text: format!("{head}{decl}{ws}"),
                }
            }
        }
    } else {
        // пустой блок: построчный — с переносами, строчный `{ }` — с теми же пробелами
        let ws = &text[open..close];
        match ws.find('\n') {
            Some(_) if pretty => {
                let li = line_indent(text, n.s);
                let unit = detect_unit(text);
                Splice {
                    start: open,
                    end: close,
                    text: format!("\n{li}{unit}{decl}\n{li}"),
                }
            }
            _ => Splice {
                start: open,
                end: close,
                text: format!("{ws}{decl}{ws}"),
            },
        }
    }
}

/// Удалить узел: целиком строку, если он на ней один; иначе — узел и пробелы после.
fn remove_splice(text: &str, n: &CNode) -> Splice {
    let b = text.as_bytes();
    let mut k = n.e;
    while k < b.len() && (b[k] == b' ' || b[k] == b'\t') {
        k += 1;
    }
    let nl_after = b.get(k).is_none_or(|c| *c == b'\n' || *c == b'\r');
    let ls = text[..n.s].rfind('\n').map(|k| k + 1).unwrap_or(0);
    // узел открывает свою строку (в т.ч. первую строку файла) и строка его — целиком
    if text[ls..n.s].trim().is_empty() && nl_after {
        let mut e = k;
        if b.get(e) == Some(&b'\r') && b.get(e + 1) == Some(&b'\n') {
            e += 2;
        } else if b.get(e) == Some(&b'\n') {
            e += 1;
        }
        Splice {
            start: ls,
            end: e,
            text: String::new(),
        }
    } else {
        Splice {
            start: n.s,
            end: k,
            text: String::new(),
        }
    }
}

/// Объявления для нового правила: строка `a: b; c: d` или объект {prop: value}.
fn decls_list(v: &Value) -> Result<Vec<(String, String)>> {
    match v {
        Value::String(s) => {
            let t = s.as_bytes();
            let mut out = Vec::new();
            let mut start = 0usize;
            let (mut paren, mut brk) = (0i32, 0i32);
            let mut i = 0usize;
            while i <= t.len() {
                if i == t.len() || (t[i] == b';' && paren <= 0 && brk <= 0) {
                    let a = trim_start(t, start, i);
                    let e = trim_end(t, start, i);
                    if a < e {
                        let colon = top_find(t, a, e, b':')
                            .ok_or_else(|| css_err(t, a, "a declaration without a «:»"))?;
                        out.push((
                            String::from_utf8_lossy(&t[a..trim_end(t, a, colon)]).into_owned(),
                            String::from_utf8_lossy(&t[trim_start(t, colon + 1, e)..e])
                                .into_owned(),
                        ));
                    }
                    start = i + 1;
                } else {
                    match t[i] {
                        b'(' => paren += 1,
                        b')' => paren -= 1,
                        b'[' => brk += 1,
                        b']' => brk -= 1,
                        b'"' | b'\'' => i = skip_string(t, i)? - 1,
                        _ => {}
                    }
                }
                i += 1;
            }
            if out.is_empty() {
                return Err(Error::apply("add_rule: decls is empty".to_string()));
            }
            Ok(out)
        }
        Value::Object(m) if !m.is_empty() => Ok(m
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    },
                )
            })
            .collect()),
        _ => Err(Error::program(
            "add_rule: argument 1 (decls) is a string of declarations or an object".to_string(),
        )),
    }
}

/// Текст нового правила в стиле документа; `ind` — отступ строки селектора.
fn format_rule(
    text: &str,
    nodes: &[CNode],
    sel: &str,
    dl: &[(String, String)],
    ind: &str,
) -> String {
    let pretty = text.contains('\n');
    let sep = first_decl(nodes).map_or(if pretty { ": " } else { ":" }, |d| {
        &text[d.prop_e..d.val_s]
    });
    let sel = sel.trim();
    if text.contains('\n') {
        let unit = detect_unit(text);
        let body: String = dl
            .iter()
            .map(|(p, v)| format!("{ind}{unit}{p}{sep}{};\n", v.trim()))
            .collect();
        format!("{ind}{sel} {{\n{body}{ind}}}")
    } else {
        let body: String = dl
            .iter()
            .map(|(p, v)| format!("{p}{sep}{};", v.trim()))
            .collect();
        format!("{sel}{{{body}}}")
    }
}

// ── Операции ────────────────────────────────────────────────────────────────

pub fn step(text: &str, op: &str, args: &[Value]) -> Result<super::StepOut> {
    let nodes = parse(text)?;
    let splices = step_splices(&nodes, text, op, args)?;
    let w = window(&nodes, &splices);
    Ok(super::StepOut::new(splices, w))
}

/// Окно повторной проверки L1: узлы верхнего уровня, которых коснулись замены
/// (целиком). `None` — замена вне узлов (между ними, в конце) или пусто.
fn window(nodes: &[CNode], splices: &[Splice]) -> Option<(usize, usize, char, char)> {
    let mut hit: Option<(usize, usize)> = None;
    for n in nodes {
        if splices.iter().any(|s| n.s <= s.end && n.e >= s.start) {
            hit = Some((hit.map_or(n.s, |h| h.0), n.e.max(hit.map_or(0, |h| h.1))));
        }
    }
    let (a, b) = hit?;
    if splices.iter().any(|s| s.start < a || s.end > b) {
        return None;
    }
    Some((a, b, '\0', '\0'))
}

fn step_splices(nodes: &[CNode], text: &str, op: &str, args: &[Value]) -> Result<Vec<Splice>> {
    let pretty = text.contains('\n');
    let mut v: Vec<Splice> = Vec::new();
    match op {
        "set_decl" => {
            arity_range(args, op, 3, 5)?;
            let (sel, prop, value) = (
                arg_s(args, op, 0)?,
                arg_s(args, op, 1)?,
                arg_vs(args, op, 2)?,
            );
            if value.trim().is_empty() {
                return Err(Error::apply(format!("{op}: the value cannot be empty")));
            }
            let idx = opt_i(args, op, 4)?.unwrap_or(0);
            for r in find_rules(text, nodes, sel, &opt_s(args, 3), idx, op, CK::Rule)? {
                let dl = decls_of(r.n);
                if let Some(d) = dl.iter().rev().find(|d| prop_eq(text, d, prop)) {
                    // последнее вхождение — действующее
                    v.push(Splice {
                        start: d.val_s,
                        end: d.val_e,
                        text: value.trim().to_string(),
                    });
                } else {
                    // пробелы в стиле блока: по его объявлениям либо по `{ }`
                    let spaced = pretty
                        || dl
                            .first()
                            .is_some_and(|d| text[d.prop_e..d.val_s].ends_with(' '))
                        || text[r.n.brace + 1..r.n.e - 1].starts_with(' ');
                    let decl = format_decl(text, nodes, &dl, prop, &value, spaced);
                    v.push(append_decl(text, r.n, &decl, pretty, spaced));
                }
            }
        }
        "remove_decl" => {
            arity_range(args, op, 2, 4)?;
            let (sel, prop) = (arg_s(args, op, 0)?, arg_s(args, op, 1)?);
            let idx = opt_i(args, op, 3)?.unwrap_or(0);
            let mut any = false;
            for r in find_rules(text, nodes, sel, &opt_s(args, 2), idx, op, CK::Rule)? {
                for d in decls_of(r.n).into_iter().filter(|d| prop_eq(text, d, prop)) {
                    v.push(remove_splice(text, d));
                    any = true;
                }
            }
            if !any {
                return Err(Error::apply(format!(
                    "{op}: the rule {sel:?} has no declaration {prop:?}"
                )));
            }
        }
        "add_rule" => {
            arity_range(args, op, 2, 4)?;
            let sel = arg_s(args, op, 0)?;
            let dl = decls_list(&args[1])?;
            let ctx = opt_s(args, 2);
            let i = opt_i(args, op, 3)?;
            let parts: Vec<String> = ctx
                .split('>')
                .map(norm_ctx)
                .filter(|p| !p.is_empty())
                .collect();
            let ab = if parts.is_empty() {
                None
            } else {
                Some(find_at_block(text, nodes, &parts).map_err(|e| {
                    Error::apply(format!("{op}: {e} (the context {ctx:?} was requested)"))
                })?)
            };
            let cont: &[CNode] = ab.map_or(nodes, |a| &a.kids);
            let ind = match ab {
                Some(a) => format!("{}{}", line_indent(text, a.s), detect_unit(text)),
                None => String::new(),
            };
            let rule = format_rule(text, nodes, sel, &dl, &ind);
            let parsed = parse(&rule)
                .map_err(|e| Error::apply(format!("{op}: the rule does not parse — {e}")))?;
            if parsed.len() != 1 || parsed[0].kind != CK::Rule {
                return Err(Error::apply(format!(
                    "{op}: {sel:?} does not parse as a rule selector"
                )));
            }
            let rules: Vec<&CNode> = cont.iter().filter(|n| n.kind == CK::Rule).collect();
            v.push(match i.filter(|k| *k < rules.len()) {
                Some(k) => {
                    // перед правилом k: новый — на его месте, тот уходит после с тем же разделителем
                    let r = rules[k];
                    let ws = &text[r.lead..r.s];
                    let pre = ws.rfind('\n').map(|q| &ws[..=q]).unwrap_or("");
                    Splice {
                        start: r.lead,
                        end: r.lead,
                        text: format!("{pre}{rule}"),
                    }
                }
                None => match cont.last() {
                    // в конец списка: разделитель — как между двумя последними узлами
                    Some(last) => {
                        let sep = match cont.len() >= 2 {
                            true => {
                                let w = &text[cont[cont.len() - 2].e..last.s];
                                if w.contains("\n\n") {
                                    "\n\n"
                                } else if w.contains('\n') {
                                    "\n"
                                } else {
                                    ""
                                }
                            }
                            false if pretty => "\n",
                            false => "",
                        };
                        Splice {
                            start: last.e,
                            end: last.e,
                            text: format!("{sep}{rule}"),
                        }
                    }
                    None => match ab {
                        Some(a) => {
                            let li = line_indent(text, a.s);
                            // правило уже несёт отступ уровня блока
                            Splice {
                                start: a.brace + 1,
                                end: a.e - 1,
                                text: format!("\n{rule}\n{li}"),
                            }
                        }
                        None => Splice {
                            start: text.len(),
                            end: text.len(),
                            text: format!("{rule}\n"),
                        },
                    },
                },
            });
        }
        "remove_rule" => {
            arity_range(args, op, 1, 3)?;
            let sel = arg_s(args, op, 0)?;
            let idx = opt_i(args, op, 2)?.unwrap_or(0);
            // заголовок at-правила («@media …») адресует само at-правило
            let kind = if sel.trim_start().starts_with('@') {
                CK::AtBlock
            } else {
                CK::Rule
            };
            for r in find_rules(text, nodes, sel, &opt_s(args, 1), idx, op, kind)? {
                v.push(remove_splice(text, r.n));
            }
        }
        "replace_selector" => {
            arity_range(args, op, 2, 4)?;
            let (sel, new_sel) = (arg_s(args, op, 0)?, arg_vs(args, op, 1)?);
            let idx = opt_i(args, op, 3)?.unwrap_or(0);
            if new_sel.trim().is_empty() {
                return Err(Error::apply(format!("{op}: the new selector is empty")));
            }
            let kind = if sel.trim_start().starts_with('@') {
                CK::AtBlock
            } else {
                CK::Rule
            };
            for r in find_rules(text, nodes, sel, &opt_s(args, 2), idx, op, kind)? {
                v.push(Splice {
                    start: r.n.ps,
                    end: r.n.pe,
                    text: new_sel.trim().to_string(),
                });
            }
        }
        "append" => {
            arity(args, op, 1)?;
            let a = arg_s(args, op, 0)?;
            let pre = if text.is_empty() || text.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            v.push(Splice {
                start: text.len(),
                end: text.len(),
                text: format!("{pre}{a}"),
            });
        }
        _ => return Err(Error::program(format!("css: unknown operation {op:?}"))),
    }
    normalize(v)
}

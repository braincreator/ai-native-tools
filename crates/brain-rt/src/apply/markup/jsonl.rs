//! JSONL-слой структурных правок fastapply (этап 2): расширения `jsonl`,
//! `ndjson`. Одна запись = одна непустая строка; нетронутые строки —
//! байт-в-бит (правка записи — скальпель внутри её строки, через JSON-слой).
//! Пустые строки допускаются только в конце файла.
//!
//! Операции (аргументы позиционные):
//!   append_record(value)            — дописать запись в конец
//!   insert_record(i, value)         — вставить перед записью i
//!   set_record(sel, path, value)    — правка записи по указателю RFC 6901
//!   remove_record(sel)              — удалить запись (вместе со строкой)
//! `sel` — индекс (int или строка из цифр) либо фильтр «поле=значение»
//! (первая запись-объект со строковым полем `поле` == `значение`).

use serde_json::Value;

use super::{Splice, arg_s, arity, json_dom};
use crate::error::{Error, Result};

pub struct Line {
    pub s: usize,
    /// Конец содержимого (до `\n` либо `\r\n`).
    pub ce: usize,
    /// Конец строки вместе с переводом (== ce, если перевода нет).
    pub e: usize,
}

fn is_blank(line: &str) -> bool {
    line.bytes().all(super::is_ws)
}

fn err(text: &str, pos: usize, msg: &str) -> Error {
    let line = text[..pos].matches('\n').count() + 1;
    Error::apply(format!("JSONL: {msg} (line {line})"))
}

/// Разбить файл на записи; структура (пустые строки только в конце) — L1.
pub fn lines(text: &str) -> Result<Vec<Line>> {
    let mut out = Vec::new();
    let mut ls = 0usize;
    let mut blank = false;
    while ls < text.len() {
        let le = text[ls..]
            .find('\n')
            .map(|k| ls + k + 1)
            .unwrap_or(text.len());
        let nl = le > ls && text.as_bytes()[le - 1] == b'\n';
        let ce = le
            - usize::from(nl)
            - usize::from(nl && le - 1 > ls && text.as_bytes()[le - 2] == b'\r');
        let content = &text[ls..ce];
        if is_blank(content) {
            blank = true;
        } else {
            if blank {
                return Err(err(
                    text,
                    ls,
                    "an empty line is allowed only at the end of the file",
                ));
            }
            out.push(Line { s: ls, ce, e: le });
        }
        ls = le;
    }
    Ok(out)
}

/// Полный L1: структура строк + каждая запись разбирается как JSON.
pub fn scan(text: &str) -> Result<()> {
    for l in lines(text)? {
        json_dom::scan(&text[l.s..l.ce]).map_err(|e| {
            Error::apply(format!(
                "{} [record at line {}]",
                e.message,
                text[..l.s].matches('\n').count() + 1
            ))
        })?;
    }
    Ok(())
}

/// L1 после шага: структура файла + записи, которых коснулись замены
/// (нетронутые строки байт-в-бит — они уже проверены до правки).
pub fn check_after(new: &str, splices: &[Splice]) -> Result<()> {
    let ls = lines(new)?;
    let mut k = 0usize;
    for sp in splices {
        let (a, b) = (sp.start, sp.start + sp.text.len());
        while k < ls.len() && ls[k].e <= a {
            k += 1;
        }
        let mut j = k;
        while j < ls.len() && ls[j].s < b {
            json_dom::scan(&new[ls[j].s..ls[j].ce]).map_err(|e| {
                Error::apply(format!(
                    "{} [line {}]",
                    e.message,
                    new[..ls[j].s].matches('\n').count() + 1
                ))
            })?;
            j += 1;
        }
    }
    Ok(())
}

enum Sel {
    Idx(usize),
    Filter(String, String),
}

fn select(v: &Value, op: &str) -> Result<Sel> {
    if let Some(i) = v.as_u64() {
        return Ok(Sel::Idx(i as usize));
    }
    let s = v
        .as_str()
        .ok_or_else(|| Error::apply(format!("{op}: sel is an index or a field=value filter")))?;
    if let Some((f, val)) = s.split_once('=') {
        if f.is_empty() {
            return Err(Error::apply(format!(
                "{op}: the filter {s:?}: an empty field name"
            )));
        }
        return Ok(Sel::Filter(f.to_string(), val.to_string()));
    }
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(Sel::Idx(s.parse().unwrap_or(usize::MAX)));
    }
    Err(Error::apply(format!(
        "{op}: the sel {s:?} is neither an index nor a field=value filter"
    )))
}

fn plain(s: &str) -> bool {
    s.bytes()
        .all(|b| (0x20..0x7F).contains(&b) && b != b'"' && b != b'\\')
}

fn find(text: &str, recs: &[Line], sel: &Sel, op: &str) -> Result<usize> {
    match sel {
        Sel::Idx(i) => recs.get(*i).map(|_| *i).ok_or_else(|| {
            Error::apply(format!(
                "{op}: no record with the index {i} (the file has {} records)",
                recs.len()
            ))
        }),
        Sel::Filter(f, v) => {
            let pre = plain(f) && plain(v);
            for (k, l) in recs.iter().enumerate() {
                let rec = &text[l.s..l.ce];
                if pre && !(rec.contains(f.as_str()) && rec.contains(v.as_str())) {
                    continue;
                }
                let doc = json_dom::parse(rec)
                    .map_err(|e| Error::apply(format!("{} [record {k}]", e.message)))?;
                if doc.str_field(super::json_dom::ROOT, f).as_deref() == Some(v.as_str()) {
                    return Ok(k);
                }
            }
            Err(Error::apply(format!(
                "{op}: no record found with the field {f}={v}"
            )))
        }
    }
}

fn record(value: &Value) -> Result<String> {
    let s = serde_json::to_string(value)
        .map_err(|e| Error::tool(format!("the record does not serialize: {e}")))?;
    if s.contains('\n') {
        return Err(Error::apply("a record must be a single line".to_string()));
    }
    Ok(s)
}

pub fn step(text: &str, op: &str, args: &[Value]) -> Result<Vec<Splice>> {
    // L1 до правки: файл целиком — структура строк и каждая запись
    scan(text)?;
    let recs = lines(text)?;
    let last_end = recs.last().map_or(0, |l| l.e);
    match op {
        "append_record" | "insert_record" => {
            let (k, i) = if op == "append_record" {
                (0, recs.len())
            } else {
                let i = args.first().and_then(Value::as_u64).ok_or_else(|| {
                    Error::program(format!("{op}: argument 0 is not a non-negative int"))
                })? as usize;
                if i > recs.len() {
                    return Err(Error::apply(format!(
                        "{op}: the index {i} is outside the file ({} records)",
                        recs.len()
                    )));
                }
                (1, i)
            };
            if args.len() != k + 1 {
                return Err(Error::program(format!(
                    "{op}: arity {}, got {}",
                    k + 1,
                    args.len()
                )));
            }
            let rec = record(&args[k])?;
            if i == recs.len() {
                // в конец: после последней записи, до хвостовых пустых строк
                let pre = if recs.last().is_some_and(|l| l.e == l.ce) {
                    "\n"
                } else {
                    ""
                };
                Ok(vec![Splice {
                    start: last_end,
                    end: last_end,
                    text: format!("{pre}{rec}\n"),
                }])
            } else {
                Ok(vec![Splice {
                    start: recs[i].s,
                    end: recs[i].s,
                    text: format!("{rec}\n"),
                }])
            }
        }
        "remove_record" => {
            arity(args, op, 1)?;
            let k = find(text, &recs, &select(&args[0], op)?, op)?;
            let l = &recs[k];
            if l.e > l.ce || k == 0 {
                Ok(vec![Splice {
                    start: l.s,
                    end: l.e,
                    text: String::new(),
                }])
            } else {
                // последняя строка без перевода: убрать и перевод перед ней
                Ok(vec![Splice {
                    start: recs[k - 1].e - 1,
                    end: l.ce,
                    text: String::new(),
                }])
            }
        }
        "set_record" => {
            arity(args, op, 3)?;
            let k = find(text, &recs, &select(&args[0], op)?, op)?;
            let l = &recs[k];
            let path = arg_s(args, op, 1)?;
            let mut sp = json_dom::step(
                &text[l.s..l.ce],
                "put",
                &[Value::String(path.to_string()), args[2].clone()],
            )?
            .splices;
            for s in sp.iter_mut() {
                s.start += l.s;
                s.end += l.s;
            }
            Ok(sp)
        }
        _ => Err(Error::program(format!("jsonl: unknown operation {op:?}"))),
    }
}

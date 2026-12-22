//! fastapply — дифф-примитивы: правка = ПРОГРАММА, не текст.
//!
//! Правка описывается декларативной программой операций, а не поиском и
//! заменой: программа валидируется ДО мутации, любой недействительный шаг
//! валит весь вызов, файл не трогается. Семантика примитивов закреплена
//! тестами этого модуля (идентичный new_text, счётчики строк и сигнатура).
//!
//! Десять примитивов (аргументы позиционные):
//!   add_line(idx, text)            — вставить строку
//!   remove_line(idx)               — удалить строку
//!   replace_block(i, j, lines)     — заменить диапазон
//!   replace_block(i, j, lines, expected) — то же с ЯКОРЕМ:
//!       expected — ожидаемые старые строки; не совпали с i — плавающий
//!       поиск в окне ±250 (хвостовые \s/\r не влияют), нет — Err.
//!       Вставляемые строки адаптируются к EOL файла (CRLF-устойчивость).
//!   move_block(i, j, dst)          — переставить блок
//!   wrap_block(i, j, head, tail)   — обернуть блок
//!   swap_ids(a, b)                 — обменять идентификаторы (word-boundary)
//!   rename_id(old, new)            — переименовать идентификатор
//!   insert_import(stmt)            — импорт после последнего import-блока
//!   dedup_lines()                  — убрать дубли непустых строк
//!   normalize_fmt()                — rstrip + единый хвостовой \n
//!
//! L0 (структурный гейт): арность/типы/диапазоны — ошибка = Err, файл
//! не трогаем. Счётчики add_lines/remove_lines — статические оценки по
//! операциям (корм для reflex-domain diff: deletion_spree гейтит до
//! применения). Сигнатура программы — основа кэша паттернов.

use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use crate::error::{Error, Result};

pub mod markup;
mod word;

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ApplyOut {
    pub new_text: String,
    pub add_lines: usize,
    pub remove_lines: usize,
    pub signature: String,
    /// The changed ranges `[old_start, old_end, new_start, new_end]` — only
    /// for structural operations (the structural markup layer).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<markup::Range4>,
    /// The data of a dry step (`path_stats` — parsing `d` without edits, the
    /// SVG path-data layer). Other operations leave the field out — their
    /// JSON stays byte-for-byte as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info: Option<Value>,
}

/// splitlines(keepends=True): строка кончается на \n; хвост без \n — строка.
fn split_keepends(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        cur.push(ch);
        if ch == '\n' {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn word_replace_all(line: &str, from: &str, to: &str) -> Result<String> {
    // Границы слова — токенайзером (word.rs), без regex; `to` — литерал.
    Ok(word::replace_all(line, from, to))
}

fn arg_kind(v: &Value) -> &'static str {
    match v {
        Value::Number(_) => "i",
        Value::String(_) => "s",
        Value::Array(_) => "L",
        _ => "?",
    }
}

fn as_i(v: &Value, op: &str, pos: usize) -> Result<usize> {
    v.as_i64()
        .filter(|n| *n >= 0)
        .map(|n| n as usize)
        .ok_or_else(|| Error::program(format!("{op}: argument {pos} is not a non-negative int")))
}

fn as_s<'a>(v: &'a Value, op: &str, pos: usize) -> Result<&'a str> {
    v.as_str()
        .ok_or_else(|| Error::program(format!("{op}: argument {pos} is not a string")))
}

fn as_lines(v: &Value, op: &str, pos: usize) -> Result<Vec<String>> {
    let arr = v
        .as_array()
        .ok_or_else(|| Error::program(format!("{op}: argument {pos} is not a list of strings")))?;
    arr.iter()
        .map(|x| {
            x.as_str().map(str::to_string).ok_or_else(|| {
                Error::program(format!("{op}: argument {pos}: a non-string in the list"))
            })
        })
        .collect()
}

/// Нормализация строки для сравнения якорей: хвостовые пробелы,
/// табы и `\r` (CRLF) не влияют на совпадение.
fn norm_anchor(l: &str) -> &str {
    l.trim_end()
}

/// Доминирующий перевод строки файла — для адаптации вставляемых строк
/// в CRLF-файле новые строки не должны ломать концы строк.
fn dominant_eol(lines: &[String]) -> &'static str {
    let (mut lf, mut crlf) = (0usize, 0usize);
    for l in lines {
        if l.ends_with("\r\n") {
            crlf += 1;
        } else if l.ends_with('\n') {
            lf += 1;
        }
    }
    if crlf > lf { "\r\n" } else { "\n" }
}

/// Привести вставляемую строку к EOL файла. Строка без завершающего
/// перевода строки остаётся без него (как и была).
fn adapt_eol(line: &str, eol: &str) -> String {
    if eol == "\n" {
        return line.to_string();
    }
    let bare = line
        .strip_suffix('\n')
        .map(|x| x.strip_suffix('\r').unwrap_or(x))
        .unwrap_or_else(|| line.strip_suffix('\r').unwrap_or(line));
    if line.ends_with('\n') || line.ends_with('\r') {
        format!("{bare}{eol}")
    } else {
        bare.to_string()
    }
}

/// Плавающий якорь: найти реальное начало блока `expected`
/// в текущих строках. Порядок просмотра — по убыванию близости к
/// ожидаемому `i` (0, ±1, ±2, …), точное совпадение (все строки равны
/// по [`norm_anchor`]) возвращается сразу; иначе лучший нечёткий
/// кандидат с порогом ≥ 75% строк (и ≥ 2 строк). Совпадений нет — Err
/// (файл не трогаем), тихой порчи по неверному индексу больше нет.
fn locate_anchor(lines: &[String], i: usize, expected: &[String]) -> Result<usize> {
    let m = expected.len();
    if m == 0 {
        return Ok(i);
    }
    let norm: Vec<&str> = lines.iter().map(|l| norm_anchor(l)).collect();
    let exp: Vec<&str> = expected.iter().map(|l| norm_anchor(l)).collect();
    let window: isize = 250;
    let mut best: Option<(usize, isize, usize)> = None; // (score, |d|, start)
    for dd in 0..=window {
        for s in [i as isize + dd, i as isize - dd] {
            if s < 0 || s + m as isize > lines.len() as isize {
                continue;
            }
            let s = s as usize;
            let mut score = 0usize;
            for k in 0..m {
                if norm[s + k] == exp[k] {
                    score += 1;
                }
            }
            if score == m {
                return Ok(s);
            }
            if score * 4 >= m * 3 && score >= 2 {
                let cand = (score, dd, s);
                let take = match best {
                    None => true,
                    Some(b) => {
                        cand.0 > b.0
                            || (cand.0 == b.0 && cand.1 < b.1)
                            || (cand.0 == b.0 && cand.1 == b.1 && cand.2 < b.2)
                    }
                };
                if take {
                    best = Some(cand);
                }
            }
        }
    }
    match best {
        Some((_score, _, s)) => Ok(s),
        None => Err(Error::apply(format!(
            "replace_block: the anchor matches neither at position {i} nor within the window of ±{window} lines (at least 75% of the {m} lines must match)"
        ))),
    }
}

fn arity(args: &[Value], n: usize, op: &str) -> Result<()> {
    if args.len() != n {
        return Err(Error::program(format!(
            "{op}: arity {n}, got {}",
            args.len()
        )));
    }
    Ok(())
}

/// Префикс шага: у ошибки шага правки нет файла и строки (serde_json
/// позицию шага не отдаёт), поэтому место — в сообщении: `step <n>: …`,
/// где `n` — индекс шага в программе (с нуля). `location` остаётся пустым:
/// настоящих «файл:строка:колонка» у шага нет, а фальшивую координату
/// контракт не поощряет.
pub(crate) fn step_err(i: usize, e: Error) -> Error {
    Error {
        message: format!("step {i}: {}", e.message),
        ..e
    }
}

/// Разобрать шаг программы: `(op, args)`; отсутствующий `args` = пустой
/// список. Ошибка — `INPUT_PROGRAM` (префикс шага навешивает вызывающий,
/// знающий индекс).
fn parse_step(step: &Value) -> Result<(&str, Vec<Value>)> {
    let obj = step
        .as_object()
        .ok_or_else(|| Error::program("a program step is not an object {op, args}"))?;
    let op = obj
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::program("a step without op"))?;
    let args: Vec<Value> = obj
        .get("args")
        .cloned()
        .or_else(|| obj.get("arguments").cloned())
        .and_then(|a| a.as_array().cloned())
        .unwrap_or_default();
    Ok((op, args))
}

/// Один строчный примитив над строками текста (L0-валидация ДО мутации:
/// любая ошибка = Err целиком, строки не тронуты). Ошибка — `INPUT_PROGRAM`
/// или `INPUT_APPLY` (префикс шага навешивает вызывающий).
fn run_step(
    op: &str,
    args: &[Value],
    lines: &mut Vec<String>,
    add: &mut usize,
    rem: &mut usize,
) -> Result<()> {
    match op {
        "add_line" => {
            arity(args, 2, op)?;
            let idx = as_i(&args[0], op, 0)?;
            let text_arg = as_s(&args[1], op, 1)?.to_string();
            if idx > lines.len() {
                return Err(Error::apply(format!(
                    "{op}: idx {idx} > len {}",
                    lines.len()
                )));
            }
            lines.insert(idx, text_arg);
            *add += 1;
        }
        "remove_line" => {
            arity(args, 1, op)?;
            let idx = as_i(&args[0], op, 0)?;
            if idx >= lines.len() {
                return Err(Error::apply(format!(
                    "{op}: idx {idx} >= len {}",
                    lines.len()
                )));
            }
            lines.remove(idx);
            *rem += 1;
        }
        "replace_block" => {
            if args.len() != 3 && args.len() != 4 {
                return Err(Error::program(format!(
                    "{op}: arity 3|4, got {}",
                    args.len()
                )));
            }
            let (i, j) = (as_i(&args[0], op, 0)?, as_i(&args[1], op, 1)?);
            let new_lines = as_lines(&args[2], op, 2)?;
            if i > j || j > lines.len() {
                return Err(Error::apply(format!(
                    "{op}: range {i}..{j} is outside 0..={}",
                    lines.len()
                )));
            }
            if args.len() == 4 {
                // якорная форма — 4-й аргумент это ожидаемые
                // старые строки блока. Совпадают (по norm_anchor) с i —
                // применяем; не совпадают — ищем ближайший блок в окне
                // ±250 строк (плавающий якорь); нет и там — Err.
                let expected = as_lines(&args[3], op, 3)?;
                let eol = dominant_eol(lines);
                let adapted: Vec<String> = new_lines.iter().map(|l| adapt_eol(l, eol)).collect();
                let found = if expected.is_empty() {
                    i
                } else {
                    locate_anchor(lines, i, &expected)?
                };
                let end = found + expected.len();
                *rem += end - found;
                *add += adapted.len();
                lines.splice(found..end, adapted);
            } else {
                *rem += j - i;
                *add += new_lines.len();
                lines.splice(i..j, new_lines);
            }
        }
        "move_block" => {
            arity(args, 3, op)?;
            let (i, j, dst) = (
                as_i(&args[0], op, 0)?,
                as_i(&args[1], op, 1)?,
                as_i(&args[2], op, 2)?,
            );
            if i > j || j > lines.len() {
                return Err(Error::apply(format!(
                    "{op}: range {i}..{j} is outside 0..={}",
                    lines.len()
                )));
            }
            if dst > lines.len() - (j - i) {
                return Err(Error::apply(format!(
                    "{op}: dst {dst} is outside the range"
                )));
            }
            let blk: Vec<String> = lines.drain(i..j).collect();
            for (k, l) in blk.into_iter().enumerate() {
                lines.insert(dst + k, l);
            }
        }
        "wrap_block" => {
            arity(args, 4, op)?;
            let (i, j) = (as_i(&args[0], op, 0)?, as_i(&args[1], op, 1)?);
            let head = as_s(&args[2], op, 2)?.to_string();
            let tail = as_s(&args[3], op, 3)?.to_string();
            if i > j || j > lines.len() {
                return Err(Error::apply(format!(
                    "{op}: range {i}..{j} is outside 0..={}",
                    lines.len()
                )));
            }
            lines.insert(i, head);
            // +1: голова перед блоком сдвинула конец блока
            lines.insert(j + 1, tail);
            *add += 2;
        }
        "swap_ids" => {
            arity(args, 2, op)?;
            let (a, b) = (as_s(&args[0], op, 0)?, as_s(&args[1], op, 1)?);
            if a == b {
                return Err(Error::program(format!("{op}: a == b")));
            }
            for ln in lines.iter_mut() {
                // трюк с placeholder: a→\x00, b→a, \x00→b
                let step1 = word_replace_all(ln, a, "\u{0}")?;
                let step2 = word_replace_all(&step1, b, a)?;
                *ln = step2.replace('\u{0}', b);
            }
        }
        "rename_id" => {
            arity(args, 2, op)?;
            let (old, new) = (as_s(&args[0], op, 0)?, as_s(&args[1], op, 1)?);
            for ln in lines.iter_mut() {
                *ln = word_replace_all(ln, old, new)?;
            }
        }
        "insert_import" => {
            arity(args, 1, op)?;
            let stmt = as_s(&args[0], op, 0)?.to_string();
            let head = lines.len().min(80);
            let mut k = 0usize;
            for (i, ln) in lines.iter().take(head).enumerate() {
                if ln.starts_with("import ") || ln.starts_with("from ") {
                    k = i + 1;
                }
            }
            lines.insert(k, stmt);
            *add += 1;
        }
        "dedup_lines" => {
            arity(args, 0, op)?;
            let mut seen = std::collections::HashSet::new();
            let mut out: Vec<String> = Vec::with_capacity(lines.len());
            for ln in lines.iter() {
                let t = ln.trim();
                if !t.is_empty() {
                    if seen.contains(t)
                        && !t.starts_with('#')
                        && !t.starts_with('"')
                        && !t.starts_with('\'')
                    {
                        continue;
                    }
                    seen.insert(t.to_string());
                }
                out.push(ln.clone());
            }
            *rem += lines.len() - out.len();
            *lines = out;
        }
        "normalize_fmt" => {
            arity(args, 0, op)?;
            *lines = lines
                .iter()
                .map(|s| format!("{}\n", s.trim_end()))
                .collect();
        }
        other => return Err(Error::program(format!("unknown primitive {other:?}"))),
    }
    Ok(())
}

/// Применить дифф-программу [{op, args:[...]}] к тексту. L0-валидация
/// каждого примитива ДО мутации состояния: любая ошибка = Err целиком.
/// Ошибка шага несёт индекс шага в сообщении (`step <n>: …`).
pub fn apply_program(text: &str, program: &[Value]) -> Result<ApplyOut> {
    let mut lines = split_keepends(text);
    let (mut add, mut rem) = (0usize, 0usize);
    let mut sig_parts: Vec<String> = Vec::new();

    for (idx, step) in program.iter().enumerate() {
        let (op, args) = parse_step(step).map_err(|e| step_err(idx, e))?;
        sig_parts.push(format!(
            "{}:{}",
            op,
            args.iter().map(arg_kind).collect::<Vec<_>>().join(",")
        ));
        run_step(op, &args, &mut lines, &mut add, &mut rem).map_err(|e| step_err(idx, e))?;
    }

    Ok(ApplyOut {
        new_text: lines.join(""),
        add_lines: add,
        remove_lines: rem,
        signature: sig_parts.join("|"),
        changed: Vec::new(),
        info: None,
    })
}

/// Структурный слой языков разметки: язык — по расширению `path`.
///
/// - неизвестное расширение (или пустой путь) — строчные примитивы как раньше
///   (`apply_program`), бит-в-бит; структурная операция на таком файле — Err;
/// - `json`, `jsonl`, `ndjson`, `html`, `htm`, `xml`, `svg`, `css` —
///   структурные операции [`markup`] (адрес — путь/селектор, не номер строки);
///   программа из одних строчных примитивов работает и здесь как раньше;
///   смешанная программа идёт по шагам, структурный шаг требует L1.
///
/// Ошибка любого шага — Err целиком, текст не тронут. Сигнатура — та же
/// схема `op:типы,аргументов|…`. Счётчики структурного шага — число
/// добавленных/удалённых переводов строк в его диапазонах.
pub fn apply_markup(text: &str, path: &str, program: &[Value]) -> Result<ApplyOut> {
    let mut steps: Vec<(String, Vec<Value>)> = Vec::with_capacity(program.len());
    let mut sig_parts: Vec<String> = Vec::with_capacity(program.len());
    for (idx, step) in program.iter().enumerate() {
        let (op, args) = parse_step(step).map_err(|e| step_err(idx, e))?;
        sig_parts.push(format!(
            "{}:{}",
            op,
            args.iter().map(arg_kind).collect::<Vec<_>>().join(",")
        ));
        steps.push((op.to_string(), args));
    }
    let Some(lang) = markup::lang_of(path) else {
        if let Some((op, _)) = steps.iter().find(|(op, _)| markup::is_structural(op)) {
            return Err(Error::apply(format!(
                "the structural operation {op:?}: the file {path:?} has an unknown extension (the structural layer covers json, jsonl, ndjson, html, htm, xml, svg, css)"
            )));
        }
        return apply_program(text, program);
    };
    if steps.iter().all(|(op, _)| markup::is_structural(op)) {
        let out = markup::run(lang, text, steps, 0)?;
        return Ok(ApplyOut {
            new_text: out.text,
            add_lines: out.add,
            remove_lines: out.rem,
            signature: sig_parts.join("|"),
            changed: out.changed,
            info: out.info,
        });
    }
    // смешанная программа на файле разметки: по шагам
    let mut cur = text.to_string();
    let (mut add, mut rem) = (0usize, 0usize);
    let mut out_info: Option<Value> = None;
    for (idx, (op, args)) in steps.into_iter().enumerate() {
        if markup::is_structural(&op) {
            let out = markup::run(lang, &cur, vec![(op, args)], idx)?;
            add += out.add;
            rem += out.rem;
            cur = out.text;
            // данные «сухих» шагов склеиваются
            out_info = match (out_info, out.info) {
                (Some(Value::Array(mut a)), Some(Value::Array(b))) => {
                    a.extend(b);
                    Some(Value::Array(a))
                }
                (None, v) => v,
                (prev, None) => prev,
                (Some(p), Some(v)) => Some(serde_json::json!([p, v])),
            };
        } else {
            let mut ls = split_keepends(&cur);
            let (mut line_add, mut line_rem) = (0usize, 0usize);
            run_step(&op, &args, &mut ls, &mut line_add, &mut line_rem)
                .map_err(|e| step_err(idx, e))?;
            add += line_add;
            rem += line_rem;
            cur = ls.join("");
        }
    }
    let changed = if cur == text {
        Vec::new()
    } else {
        vec![[0, text.len(), 0, cur.len()]]
    };
    Ok(ApplyOut {
        new_text: cur,
        add_lines: add,
        remove_lines: rem,
        signature: sig_parts.join("|"),
        changed,
        info: out_info,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SRC: &str = "import os\n\ndef foo():\n    return 1\n";

    #[test]
    fn add_remove_replace() {
        let out = apply_program(
            SRC,
            &[
                json!({"op": "add_line", "args": [2, "# comment\n"]}),
                json!({"op": "remove_line", "args": [0]}),
                json!({"op": "replace_block", "args": [1, 2, ["def bar():\n"]]}),
            ],
        )
        .unwrap();
        assert_eq!(out.new_text, "\ndef bar():\ndef foo():\n    return 1\n");
        assert_eq!((out.add_lines, out.remove_lines), (2, 2));
    }

    #[test]
    fn wrap_and_move() {
        let src = "a\nb\nc\nd\n";
        let out = apply_program(
            src,
            &[
                json!({"op": "wrap_block", "args": [1, 3, "if x:\n", "# end\n"]}),
                json!({"op": "move_block", "args": [3, 4, 0]}),
            ],
        )
        .unwrap();
        assert_eq!(out.new_text, "c\na\nif x:\nb\n# end\nd\n");
        assert_eq!(out.add_lines, 2);
    }

    #[test]
    fn swap_rename_ids() {
        let src = "foo = bar\nbar = foo\n";
        let out = apply_program(
            src,
            &[
                json!({"op": "swap_ids", "args": ["foo", "bar"]}),
                json!({"op": "rename_id", "args": ["bar", "qux"]}),
            ],
        )
        .unwrap();
        assert_eq!(out.new_text, "qux = foo\nfoo = qux\n");
    }

    #[test]
    fn insert_import_after_block() {
        let src = "import os\nimport sys\n\nx = 1\n";
        let out = apply_program(
            src,
            &[json!({"op": "insert_import", "args": ["import json\n"]})],
        )
        .unwrap();
        assert_eq!(
            out.new_text,
            "import os\nimport sys\nimport json\n\nx = 1\n"
        );
    }

    #[test]
    fn dedup_and_normalize() {
        let src = "x = 1   \nx = 1\n\ny = 2  \n";
        let out = apply_program(
            src,
            &[json!({"op": "dedup_lines"}), json!({"op": "normalize_fmt"})],
        )
        .unwrap();
        assert_eq!(out.new_text, "x = 1\n\ny = 2\n");
        assert_eq!(out.remove_lines, 1);
    }

    #[test]
    fn l0_errors_do_not_mutate() {
        assert!(apply_program(SRC, &[json!({"op": "remove_line", "args": [99]})]).is_err());
        assert!(apply_program(SRC, &[json!({"op": "replace_block", "args": [3, 1, []]})]).is_err());
        assert!(apply_program(SRC, &[json!({"op": "teleport", "args": []})]).is_err());
        assert!(apply_program(SRC, &[json!({"op": "add_line", "args": [1]})]).is_err());
    }

    #[test]
    fn signature_stable() {
        let prog = [
            json!({"op": "add_line", "args": [0, "x\n"]}),
            json!({"op": "replace_block", "args": [0, 1, ["y\n"]]}),
        ];
        let out = apply_program("", &prog).unwrap();
        assert_eq!(out.signature, "add_line:i,s|replace_block:i,i,L");
    }

    #[test]
    fn rename_id_replacement_is_literal() {
        // `$bar` не должен разворачиваться как regex-группа (иначе `def (x):`)
        let src = "def foo3(x):\n    return x\n";
        let out =
            apply_program(src, &[json!({"op": "rename_id", "args": ["foo3", "$bar"]})]).unwrap();
        assert_eq!(out.new_text, "def $bar(x):\n    return x\n");
    }

    #[test]
    fn last_line_without_newline() {
        let out = apply_program("a\nb", &[json!({"op": "add_line", "args": [1, "x\n"]})]).unwrap();
        assert_eq!(out.new_text, "a\nx\nb");
    }

    // ── плавающий якорь replace_block ────────────────────────────

    fn rb(i: usize, j: usize, new: &[&str], old: &[&str]) -> Value {
        json!({"op": "replace_block", "args": [
            json!(i), json!(j),
            new.iter().map(|s| format!("{s}\n")).collect::<Vec<_>>(),
            old.iter().map(|s| format!("{s}\n")).collect::<Vec<_>>(),
        ]})
    }

    #[test]
    fn anchor_exact_match_applies() {
        let src = "a\nb\nc\nd\n";
        let out = apply_program(src, &[rb(1, 2, &["X"], &["b"])]).unwrap();
        assert_eq!(out.new_text, "a\nX\nc\nd\n");
    }

    #[test]
    fn anchor_floats_forward_after_shift() {
        // индекс сдвинулся на +3 (в файл добавили строки сверху) —
        // якорь находит блок, результат побитно правильный
        let src = "s1\ns2\ns3\na\nb\nc\n";
        let out = apply_program(src, &[rb(0, 1, &["X"], &["b"])]).unwrap();
        assert_eq!(out.new_text, "s1\ns2\ns3\na\nX\nc\n");
    }

    #[test]
    fn anchor_floats_backward() {
        let src = "a\nb\nc\n";
        let out = apply_program(src, &[rb(2, 3, &["X"], &["a"])]).unwrap();
        assert_eq!(out.new_text, "X\nb\nc\n");
    }

    #[test]
    fn anchor_no_match_refuses() {
        // якорь ни на позиции, ни в окне — Err, файл не тронут
        let src = "a\nb\nc\n";
        assert!(apply_program(src, &[rb(1, 2, &["X"], &["zzz", "yyy"])]).is_err());
    }

    #[test]
    fn anchor_tolerates_trailing_ws_and_crlf() {
        let src = "a\nb   \nc\r\n";
        let out = apply_program(src, &[rb(1, 2, &["X"], &["b\t"])]).unwrap();
        assert_eq!(out.new_text, "a\nX\nc\r\n");
    }

    #[test]
    fn anchor_repeated_context_nearest_wins() {
        // контекст повторяется трижды — берётся ближайший к ожидаемому i
        let src = "b\nb\nmid\nb\nb\nb\n";
        let out = apply_program(src, &[rb(4, 5, &["X"], &["b"])]).unwrap();
        assert_eq!(out.new_text, "b\nb\nmid\nb\nX\nb\n");
    }

    #[test]
    fn anchor_crlf_file_adapts_new_lines() {
        // CRLF-файл: вставляемые LF-строки приводятся к CRLF — побитно чисто
        let src = "a\r\nb\r\nc\r\n";
        let prog = json!({"op": "replace_block", "args": [
            1, 2, ["X\n", "Y\n"], ["b\n"]
        ]});
        let out = apply_program(src, &[prog]).unwrap();
        assert_eq!(out.new_text, "a\r\nX\r\nY\r\nc\r\n");
    }

    #[test]
    fn anchor_fuzzy_75pct_matches() {
        // 3 из 4 строк якоря совпали (одна изменена по делу) — порог 75% пройден
        let src = "keep1\nCHANGED\nkeep2\nkeep3\ntail\n";
        let prog = json!({"op": "replace_block", "args": [
            0, 1, ["NEW\n"], ["keep1", "stale", "keep2", "keep3"]
        ]});
        let out = apply_program(src, &[prog]).unwrap();
        // якорь покрывает 4 строки (0..4) — они целиком заменяются на NEW
        assert_eq!(out.new_text, "NEW\ntail\n");
    }

    #[test]
    fn anchor_below_threshold_refuses() {
        // 1 из 3 строк совпала (33% < 75%) — отказ
        let src = "a\nb\nc\n";
        let prog = json!({"op": "replace_block", "args": [
            0, 1, ["X\n"], ["a", "zzz", "yyy"]
        ]});
        assert!(apply_program(src, &[prog]).is_err());
    }

    #[test]
    fn anchor_bad_arity_rejected() {
        assert!(
            apply_program(
                "a\n",
                &[json!({"op": "replace_block", "args": [0, 1, ["x\n"], ["a\n"], "лишний"]})]
            )
            .is_err()
        );
    }

    #[test]
    fn anchor_empty_expected_is_plain_insert() {
        // пустой якорь = обычная семантика вставки по индексу
        let src = "a\nb\n";
        let prog = json!({"op": "replace_block", "args": [1, 1, ["X\n"], []]});
        let out = apply_program(src, &[prog]).unwrap();
        assert_eq!(out.new_text, "a\nX\nb\n");
    }

    #[test]
    fn anchor_double_apply_refuses() {
        // та же anchored-программа дважды: второй раз якорь уже не
        // совпадает — отказ, а не тихий повторный патч
        let src = "a\nb\nc\n";
        let prog = rb(1, 2, &["X"], &["b"]);
        let once = apply_program(src, std::slice::from_ref(&prog)).unwrap();
        assert_eq!(once.new_text, "a\nX\nc\n");
        assert!(apply_program(&once.new_text, &[prog]).is_err());
    }
}

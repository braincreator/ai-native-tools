//! Структурный слой fastapply: правки языков разметки по
//! адресу (путь / селектор), а не по номеру строки.
//!
//! Правка по-прежнему программа: список шагов `{op, args}`. Структурный
//! шаг разбирает ВЕСЬ текст собственным парсером, вычисляет набор замен
//! байтовых диапазонов ([Splice]) и применяется в памяти; после каждого
//! шага текст обязан разбираться структурным парсером этого языка (L1),
//! иначе Err — целиком, текст не тронут. Всё вне диапазонов — байт-в-бит:
//! отступы, порядок ключей, запись чисел и escape-последовательности не
//! перепечатываются.
//!
//! Языки: `json` (RFC 8259 / RFC 6901), `jsonl`/`ndjson`, `html`/`htm`,
//! `xml`/`svg` (один движок, два режима), `css`. Парсеры свои
//! (токенайзером, без regex и тяжёлых зависимостей).

use crate::error::{Error, Result};
use serde_json::Value;

pub mod css;
pub mod html;
pub mod json_dom;
pub mod jsonl;
pub mod svg;

#[cfg(test)]
mod gates;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_web;

/// Замена байтового диапазона [start, end) текста на `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Splice {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// Изменённый диапазон: `[старый_старт, старый_конец, новый_старт, новый_конец]`.
/// Всё вне этих диапазонов в старом и новом тексте совпадает байт-в-бит.
pub type Range4 = [usize; 4];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Json,
    Jsonl,
    Html,
    Xml,
    Css,
}

/// Результат шага: замены и — если язык умеет — окно повторной проверки L1
/// `[старый_старт, старый_конец, открывающая скобка, закрывающая]` (0 — нет
/// скобок). Байты вне окна не менялись и уже разобраны ДО правки, поэтому после
/// правки структурный парсер проверяет только окно — целиком, со скобками
/// контейнера и разделителями между узлами. `None` — проверка всего текста.
#[derive(Debug)]
pub struct StepOut {
    pub splices: Vec<Splice>,
    pub window: Option<[usize; 4]>,
    /// The data of a dry step (the SVG path-data layer: `path_stats` — parsing without edits).
    pub info: Option<Value>,
}

impl StepOut {
    /// Замены с полной проверкой текста после шага.
    fn full(splices: Vec<Splice>) -> Result<Self> {
        Ok(StepOut {
            splices,
            window: None,
            info: None,
        })
    }

    fn new(splices: Vec<Splice>, window: Option<(usize, usize, char, char)>) -> Self {
        StepOut {
            splices,
            window: window.map(|(a, b, o, c)| [a, b, o as usize, c as usize]),
            info: None,
        }
    }
}

impl Lang {
    pub fn step(self, text: &str, op: &str, args: &[Value]) -> Result<StepOut> {
        match self {
            Lang::Json => json_dom::step(text, op, args),
            Lang::Jsonl => jsonl::step(text, op, args).and_then(StepOut::full),
            Lang::Html => html::step(text, html::Mode::Html, op, args).and_then(StepOut::full),
            // SVG: операции над данными пути `d`; остальное — XML-движок
            Lang::Xml if svg::is_op(op) => svg::step(text, op, args),
            Lang::Xml => html::step(text, html::Mode::Xml, op, args).and_then(StepOut::full),
            Lang::Css => css::step(text, op, args),
        }
    }

    /// L1 после шага: новый текст обязан разбираться структурным парсером.
    /// JSON и CSS — окном (изменившиеся узлы верхнего уровня с соседями),
    /// JSONL — изменёнными записями, HTML/XML — целиком.
    fn check_after(
        self,
        _old: &str,
        new: &str,
        splices: &[Splice],
        window: Option<[usize; 4]>,
    ) -> Result<()> {
        match self {
            Lang::Jsonl => return jsonl::check_after(new, splices),
            Lang::Html => return html::scan(new, html::Mode::Html),
            Lang::Xml => return html::scan(new, html::Mode::Xml),
            Lang::Json | Lang::Css => {}
        }
        let whole = match self {
            Lang::Json => json_dom::scan(new),
            Lang::Css => css::parse(new).map(|_| ()),
            _ => unreachable!(),
        };
        let Some([ws, we, o, c]) = window else {
            return whole;
        };
        if !splices.iter().all(|s| s.start >= ws && s.end <= we) {
            return whole;
        }
        // координаты окна в новом тексте: сдвиг на замены, целиком левее точки
        let shift = |p: usize| -> isize {
            splices
                .iter()
                .filter(|s| s.end <= p)
                .map(|s| s.text.len() as isize - (s.end - s.start) as isize)
                .sum()
        };
        let (nws, nwe) = (
            (ws as isize + shift(ws)) as usize,
            (we as isize + shift(we)) as usize,
        );
        let Some(inner) = new.get(nws..nwe) else {
            return Err(Error::tool(
                "the L1 check window is outside the text (the window invariant is broken)",
            ));
        };
        // 0 — без скобок (CSS-фрагмент самостоятелен на верхнем уровне)
        let bracket = |x: usize| match x {
            0 => String::new(),
            _ => char::from_u32(x as u32)
                .map(String::from)
                .unwrap_or_default(),
        };
        let frag = format!("{}{}{}", bracket(o), inner, bracket(c));
        match self {
            Lang::Json => json_dom::scan(&frag),
            Lang::Css => css::parse(&frag).map(|_| ()),
            _ => unreachable!(),
        }
    }
}

/// Язык по расширению пути; `None` — файл неизвестного расширения
/// (строчные примитивы работают как раньше, структурная операция — Err).
pub fn lang_of(path: &str) -> Option<Lang> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or("");
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .filter(|e| !e.is_empty());
    match ext.as_deref() {
        Some("json") => Some(Lang::Json),
        Some("jsonl") | Some("ndjson") => Some(Lang::Jsonl),
        Some("html") | Some("htm") => Some(Lang::Html),
        Some("xml") | Some("svg") => Some(Lang::Xml),
        Some("css") => Some(Lang::Css),
        _ => None,
    }
}

/// Имена структурных операций (не совпадают с десятью строчными примитивами).
pub const STRUCTURAL: &[&str] = &[
    // JSON
    "set",
    "remove",
    "insert",
    "move",
    "rename_key",
    "put",
    // JSONL
    "append_record",
    "insert_record",
    "set_record",
    "remove_record",
    // HTML / XML
    "set_attr",
    "remove_attr",
    "set_text",
    "set_html",
    "insert_child",
    "insert_before",
    "remove_element",
    "wrap_element",
    "replace_element",
    "add_class",
    "remove_class",
    // CSS
    "set_decl",
    "remove_decl",
    "add_rule",
    "remove_rule",
    "replace_selector",
    "append",
    // SVG: данные пути `d`
    "path_stats",
    "path_abs",
    "path_translate",
    "path_scale",
    "path_rotate",
    "path_fit",
    "path_round",
    "viewbox_fit",
];

pub fn is_structural(op: &str) -> bool {
    STRUCTURAL.contains(&op)
}

#[inline]
pub(crate) fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0C)
}

/// Отступ строки, в которой стоит байт `pos` (ведущие пробелы/табы строки).
pub(crate) fn line_indent(text: &str, pos: usize) -> &str {
    let b = text.as_bytes();
    let ls = text[..pos].rfind('\n').map(|k| k + 1).unwrap_or(0);
    let mut e = ls;
    while e < b.len() && (b[e] == b' ' || b[e] == b'\t') {
        e += 1;
    }
    &text[ls..e]
}

/// Единица отступа по самому документу: первая строка, отступ которой глубже
/// отступа предыдущей непустой строки. Нет такой — 2 пробела.
pub(crate) fn detect_unit(text: &str) -> String {
    let mut prev = "";
    for line in text.split('\n') {
        let b = line.as_bytes();
        let mut n = 0;
        while n < b.len() && (b[n] == b' ' || b[n] == b'\t') {
            n += 1;
        }
        let ws = &line[..n];
        if n == line.trim_end().len() && line.trim_end().is_empty() {
            continue; // пустая строка
        }
        if n > prev.len() && ws.starts_with(prev) {
            return ws[prev.len()..].to_string();
        }
        prev = ws;
    }
    "  ".to_string()
}

/// Применить непересекающиеся замены (в порядке возрастания start).
pub(crate) fn apply_splices(text: &str, splices: &[Splice]) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    let mut pos = 0usize;
    for sp in splices {
        out.push_str(&text[pos..sp.start]);
        out.push_str(&sp.text);
        pos = sp.end;
    }
    out.push_str(&text[pos..]);
    out
}

/// Отсортировать замены и выбросить вложенные в другие (например, при
/// `all: true` на вложенных элементах). Частичное перекрытие — Err.
pub(crate) fn normalize(mut v: Vec<Splice>) -> Result<Vec<Splice>> {
    v.sort_by_key(|s| (s.start, s.end));
    let mut out: Vec<Splice> = Vec::with_capacity(v.len());
    for s in v {
        if let Some(last) = out.last_mut()
            && s.start < last.end
        {
            if s.end <= last.end {
                continue; // вложенная
            }
            return Err(Error::tool(
                "overlapping edit ranges (the normalize invariant is broken)",
            ));
        }
        out.push(s);
    }
    Ok(out)
}

/// Результат структурной программы.
pub(crate) struct RunOut {
    pub text: String,
    pub add: usize,
    pub rem: usize,
    /// Изменённые диапазоны в координатах исходного и итогового текста.
    pub changed: Vec<Range4>,
    /// Данные «сухих» шагов (`path_stats`): списки шагов склеиваются.
    pub info: Option<Value>,
}

/// Полный прогон структурной программы (шаги уже разобраны по `{op, args}`).
/// Шаги применяются к тексту по очереди; ошибка любого — Err целиком.
/// `first_step` — индекс первого шага в ИСХОДНОЙ программе: ошибка шага
/// несёт `step <n>: …` в сообщении (позиции файла/строки у шага нет).
pub(crate) fn run(
    lang: Lang,
    text: &str,
    steps: Vec<(String, Vec<Value>)>,
    first_step: usize,
) -> Result<RunOut> {
    let mut owned: Option<String> = None; // текст становится владельцем после первого шага
    let mut queue: std::collections::VecDeque<(String, Vec<Value>)> = steps.into();
    let (mut add, mut rem) = (0usize, 0usize);
    let mut changed: Vec<Range4> = Vec::new();
    let mut info: Option<Value> = None;
    let mut idx = first_step;
    while let Some((op, args)) = queue.pop_front() {
        let cur = owned.as_deref().unwrap_or(text);
        let step = lang
            .step(cur, &op, &args)
            .map_err(|e| super::step_err(idx, e))?;
        if let Some(new) = step.info {
            info = Some(match (info, new) {
                (Some(Value::Array(mut a)), Value::Array(b)) => {
                    a.extend(b);
                    Value::Array(a)
                }
                (None, v) => v,
                // не None: вариант (None, _) уже забран рукой выше — unwrap не падает
                (prev, v) => Value::Array(vec![prev.unwrap(), v]),
            });
        }
        let splices = normalize(step.splices).map_err(|e| super::step_err(idx, e))?;
        owned = Some(
            commit(
                lang,
                cur,
                &splices,
                step.window,
                &mut add,
                &mut rem,
                &mut changed,
            )
            .map_err(|e| super::step_err(idx, e))?,
        );
        idx += 1;
    }
    // диапазоны — в порядке исходного текста
    changed.sort_by_key(|r| r[0]);
    Ok(RunOut {
        text: owned.unwrap_or_else(|| text.to_string()),
        add,
        rem,
        changed,
        info,
    })
}

/// Внести замены, проверить L1 и учесть счётчики/диапазоны; возвращает новый текст.
fn commit(
    lang: Lang,
    old: &str,
    splices: &[Splice],
    window: Option<[usize; 4]>,
    add: &mut usize,
    rem: &mut usize,
    changed: &mut Vec<Range4>,
) -> Result<String> {
    let new = apply_splices(old, splices);
    lang.check_after(old, &new, splices, window)?;
    for sp in splices {
        *rem += old[sp.start..sp.end].matches('\n').count();
        *add += sp.text.matches('\n').count();
    }
    // изменённые диапазоны — композиция отображений (исходный → текущий → новый)
    *changed = compose(std::mem::take(changed), splices);
    Ok(new)
}

/// Составить изменённые диапазоны: `changed` — (исходный, текущий), `splices` —
/// (текущий, новый); обе последовательности отсортированы и не пересекаются.
/// Результат — (исходный, новый). Замена внутри уже изменённого диапазона
/// расширяет его, замена между диапазонами даёт новый диапазон; координаты
/// исходного текста восстанавливаются через уже накопленный сдвиг.
fn compose(changed: Vec<Range4>, splices: &[Splice]) -> Vec<Range4> {
    let mut out: Vec<Range4> = Vec::with_capacity(changed.len() + splices.len());
    let mut it = changed.into_iter().peekable();
    // текущий → новый правее обработанных замен; исходный − текущий правее поглощённых диапазонов
    let (mut shift, mut off) = (0isize, 0isize);
    for sp in splices {
        let d = sp.text.len() as isize - (sp.end - sp.start) as isize;
        while it.peek().is_some_and(|r| r[3] <= sp.start) {
            let r = it.next().unwrap();
            out.push([
                r[0],
                r[1],
                (r[2] as isize + shift) as usize,
                (r[3] as isize + shift) as usize,
            ]);
            off += r[1] as isize - r[3] as isize;
        }
        let (o0, c0, mut o1, mut c1) = match it.peek() {
            // замена начинается внутри уже изменённого диапазона
            Some(r) if r[2] <= sp.start => {
                let r = it.next().unwrap();
                off += r[1] as isize - r[3] as isize;
                (r[0], r[2], r[1], r[3])
            }
            _ => (
                (sp.start as isize + off) as usize,
                sp.start,
                (sp.end as isize + off) as usize,
                sp.end,
            ),
        };
        // диапазоны, которых касается конец замены
        while it.peek().is_some_and(|r2| r2[2] < sp.end || r2[2] < c1) {
            let r2 = it.next().unwrap();
            o1 = r2[1];
            c1 = r2[3];
            off += r2[1] as isize - r2[3] as isize;
        }
        if c1 < sp.end {
            o1 = (sp.end as isize + off) as usize;
            c1 = sp.end;
        }
        out.push([
            o0,
            o1,
            (c0 as isize + shift) as usize,
            (c1 as isize + shift + d) as usize,
        ]);
        shift += d;
    }
    for r in it {
        out.push([
            r[0],
            r[1],
            (r[2] as isize + shift) as usize,
            (r[3] as isize + shift) as usize,
        ]);
    }
    out
}

// ── Позиционные аргументы структурных операций ─────────────────────────────

pub(crate) fn arg_s<'a>(args: &'a [Value], op: &str, k: usize) -> Result<&'a str> {
    args.get(k)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::program(format!("{op}: argument {k} is not a string")))
}

/// Значение для записи: строка как есть, число — его запись.
pub(crate) fn arg_vs(args: &[Value], op: &str, k: usize) -> Result<String> {
    match args.get(k) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(v @ Value::Number(_)) => Ok(v.to_string()),
        _ => Err(Error::program(format!(
            "{op}: argument {k} is not a string (the value)"
        ))),
    }
}

pub(crate) fn arg_i(args: &[Value], op: &str, k: usize) -> Result<i64> {
    args.get(k)
        .and_then(Value::as_i64)
        .ok_or_else(|| Error::program(format!("{op}: argument {k} is not an int")))
}

/// Необязательный позиционный флаг (`all: true`).
pub(crate) fn arg_b(args: &[Value], op: &str, k: usize) -> Result<bool> {
    match args.get(k) {
        None => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(Error::program(format!("{op}: argument {k} is not a bool"))),
    }
}

pub(crate) fn arity(args: &[Value], op: &str, n: usize) -> Result<()> {
    if args.len() != n {
        Err(Error::program(format!(
            "{op}: arity {n}, got {}",
            args.len()
        )))
    } else {
        Ok(())
    }
}

pub(crate) fn arity_range(args: &[Value], op: &str, lo: usize, hi: usize) -> Result<()> {
    if args.len() < lo || args.len() > hi {
        Err(Error::program(format!(
            "{op}: arity {lo}..={hi}, got {}",
            args.len()
        )))
    } else {
        Ok(())
    }
}

/// L1: разбирается ли текст структурным парсером языка расширения `path`.
pub fn l1(text: &str, path: &str) -> Result<()> {
    match lang_of(path) {
        Some(Lang::Json) => json_dom::scan(text),
        Some(Lang::Jsonl) => jsonl::scan(text),
        Some(Lang::Html) => html::scan(text, html::Mode::Html),
        Some(Lang::Xml) => html::scan(text, html::Mode::Xml),
        Some(Lang::Css) => css::parse(text).map(|_| ()),
        None => Err(Error::apply(format!(
            "{path}: unknown extension (L1 exists for json, jsonl, ndjson, html, htm, xml, svg, css)"
        ))),
    }
}

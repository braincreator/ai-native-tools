//! HTTP-демон brain-rt — движок (граф + текст-индекс + энкодер) живёт
//! в ОДНОМ процессе; клиенты ходят по localhost-HTTP и платят
//! микросекунды вместо холодного старта (энкодер + сборка графа).
//!
//! Транспорт: тонкий HTTP/1.1 на tokio (уже в workspace), БЕЗ новых
//! крейтов (axum/hyper не тащим). Токен не нужен: bind 127.0.0.1.
//!
//! Протокол (JSON; GET без тела, POST с Content-Length):
//!   GET  /health        → статус, root'ы, узлы графа, энкодер,
//!                         размер корпуса, watch-статистика
//!   POST /build         {"root": "...", "corpus": "…", "hot_n": N,
//!                         "exclude": [...]} — одиночный (namespace
//!                         "default", id без префикса — совместимо,
//!                         бит-в-бит), ЛИБО {"roots": [{"name","root"} |
//!                         {name: path}, …]} — МНОГОРЕПОЗИТОРНОСТЬ
//!                         id = "namespace:rel", в ответах
//!                         запросов поле namespace; corpus/hot_n/exclude
//!                         применяются к каждому корню
//!   POST /watch         {"root": "..."} → FSEvents-вотчер на
//!                         корень: изменение → пофайловый инкремент графа
//!                         + дельта текст-индекса В ТОМ ЖЕ
//!                         режиме корпуса; {"stop": true} → стоп всех,
//!                         {"stop": true, "root": R} → стоп одного
//!   POST /query_hybrid  {"query", "k", "ns"?}  → RRF text+semantic
//!   POST /query_graph   {"query", "k", "expand"?, "decay"?}  → графовый
//!   POST /semantic      {"query", "k", "ns"?}  → семантика-одиночка
//!   POST /text_index    {"query", "k", "ns"?}  → BM25-одиночка
//! "ns" — запрос по ОДНОМУ namespace; без ns — по всем (в
//! legacy-режиме один — прежнее поведение). Несколько namespace'ов
//! сливаются: hybrid/semantic — RRF по ранжированным спискам, text/graph
//! — max-score; hits несут поле "namespace". Один namespace — список
//! без слияния, бит-в-бит прежнему.
//! Ответ запросов: {"hits": [{"id","score","namespace"}], "count", "ms"}.
//! Ошибки: HTTP 400 + {"error": "..."}.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::embed::TextEmbed;
use crate::error::{Error, Result};
use crate::text_index::{SemanticTextIndex, TextDoc, rrf};
use crate::warpbuild;
use crate::warpsearch::WarpSearch;
use crate::watch::{WatchHandle, WatchStats};

/// Порт по умолчанию (localhost-only).
pub const DEFAULT_PORT: u16 = 8795;

const MAX_BODY: usize = 4 * 1024 * 1024;
const MAX_HEAD: usize = 16 * 1024;

/// Один namespace: корень репозитория + его граф + текст-индекс +
/// режим корпуса, которым он построен (инкремент watch обязан
/// пересобирать в ТОМ ЖЕ режиме).
pub struct Ns {
    pub name: String,
    pub root: PathBuf,
    /// Префикс id текст-корпуса: multi-режим Some("name") → id
    /// "name:rel"; legacy-режим — None (id = rel, бит-в-бит). meta ВСЕГДА
    /// unprefixed rel — дельта watch удаляет по id свежего корпуса.
    pub id_prefix: Option<String>,
    pub ws: Option<WarpSearch>,
    pub graph_meta: Option<warpbuild::BuildOut>,
    /// None — индекс не собран (нет энкодера или не строили).
    pub texts: Option<SemanticTextIndex>,
    pub mode: CorpusMode,
    pub hot_n: usize,
    pub exclude: Vec<String>,
}

/// Слот watch: наблюдение одного корня; хэндл + статистика,
/// общая с колбэком демона (видна из /health).
pub struct WatchSlot {
    pub root: PathBuf,
    pub handle: Mutex<WatchHandle>,
    pub stats: Arc<Mutex<WatchStats>>,
}

/// Состояние демона: всё, что дорого строить, строится один раз.
#[derive(Default)]
pub struct Daemon {
    /// namespace'ы; legacy-режим — один с именем "default".
    pub ns: Vec<Ns>,
    /// None — энкодер не загружен (нет весов): semantic/hybrid → 400.
    pub te: Option<TextEmbed>,
    /// стоимость разового старта демона: загрузка энкодера (мс)
    pub encoder_load_ms: u64,
    /// активные watch-слоты по корням; потоки вотчеров получают
    /// Arc-состояние демона и выполняют инкремент сами.
    pub watch: Vec<WatchSlot>,
}

impl Daemon {
    /// Энкодер опционален: BRAIN_RT_WEIGHTS_DIR → $HOME/weights/text_embed.
    /// Дефолтный Daemon::new() уже грузит веса (единственная дорогая часть
    /// старта демона; замеряется в encoder_load_ms).
    pub fn new() -> Self {
        let t = std::time::Instant::now();
        let te = Self::load_encoder();
        Self {
            ns: Vec::new(),
            te,
            encoder_load_ms: t.elapsed().as_millis() as u64,
            watch: Vec::new(),
        }
    }

    pub fn load_encoder() -> Option<TextEmbed> {
        let dir = match std::env::var("BRAIN_RT_WEIGHTS_DIR") {
            Ok(d) => PathBuf::from(d),
            Err(_) => {
                let home = std::env::var("HOME").ok()?;
                Path::new(&home).join("weights/text_embed")
            }
        };
        if !crate::embed::weights_present(&dir) {
            return None;
        }
        TextEmbed::load(&dir).ok()
    }

    fn corpus_docs(root: &Path) -> Vec<TextDoc> {
        warpbuild::list_code_files(root)
            .into_iter()
            .filter_map(|p| {
                let rel = p
                    .strip_prefix(root)
                    .map(|r| r.to_string_lossy().to_string())
                    .unwrap_or_else(|_| p.to_string_lossy().to_string());
                let text = std::fs::read_to_string(&p).ok()?;
                (!text.is_empty()).then(|| TextDoc {
                    id: rel.clone(),
                    text,
                    meta: rel,
                })
            })
            .collect()
    }

    /// Корпус по режиму. Default Full без exclude — бит-в-бит
    /// прежнему corpus_docs (тот же порядок, те же доки).
    /// - Full: полные тексты код-файлов;
    /// - Signatures: один текст назначения на файл — путь + docstring
    ///   модуля + (kind name signature — docstring) по AST-чанкам
    ///   (astchunks, tree-sitter); файлы без AST (md/прочее) — путь +
    ///   голова ≤600 симв.;
    /// - TwoTier: Signatures для всех + ПОЛНЫЕ тела hot_n «горячих»
    ///   файлов (in-degree import-графа из пофайлового кэша warpbuild:
    ///   сколько ДРУГИХ файлов импортируют стем данного);
    /// - Docstrings: только rationale-слой — docstring'и чанков и модуля
    ///   отдельными короткими текстами с привязкой (id = путь#Lстрока);
    /// - Units: единица = ОДИН AST-чанк = один текст
    ///   «{rel}#L{line} — kind name signature — docstring» — БЕЗ склейки
    ///   в файл-док и БЕЗ окон (текст ≤ ~700 симв < CHUNK_CHARS),
    ///   модульный docstring — отдельный текст {rel}#mod; файл без AST —
    ///   путь + голова ≤600 символов.
    ///
    /// exclude — префиксы путей («runs/»): файлы вне нейро-корпуса.
    fn corpus_docs_mode(
        root: &Path,
        mode: CorpusMode,
        hot_n: usize,
        exclude: &[String],
    ) -> Vec<TextDoc> {
        if mode == CorpusMode::Full && exclude.is_empty() {
            return Daemon::corpus_docs(root);
        }
        let excluded = |rel: &str| exclude.iter().any(|p| rel.starts_with(p.as_str()));
        let rels: Vec<String> = warpbuild::list_code_files(root)
            .into_iter()
            .filter_map(|p| {
                let rel = p
                    .strip_prefix(root)
                    .map(|r| r.to_string_lossy().to_string())
                    .unwrap_or_else(|_| p.to_string_lossy().to_string());
                (!excluded(&rel)).then_some(rel)
            })
            .collect();
        if mode == CorpusMode::Full {
            // Full с exclude: те же доки, минус исключённые префиксы
            return rels
                .into_iter()
                .filter_map(|rel| {
                    let text = std::fs::read_to_string(root.join(&rel)).ok()?;
                    (!text.is_empty()).then(|| TextDoc {
                        id: rel.clone(),
                        text,
                        meta: rel,
                    })
                })
                .collect();
        }
        // горячие для TwoTier: in-degree import-графа (кэш warpbuild)
        let hot: std::collections::HashSet<String> = if mode == CorpusMode::TwoTier {
            let cache = root.join(".brain-rt/graph_cache.json");
            Daemon::hot_by_indegree(&cache, &rels, hot_n)
                .into_iter()
                .collect()
        } else {
            Default::default()
        };
        let mut docs = Vec::new();
        for rel in rels {
            let text = match std::fs::read_to_string(root.join(&rel)) {
                Ok(t) if !t.is_empty() => t,
                _ => continue,
            };
            let ext = std::path::Path::new(&rel)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("");
            if mode == CorpusMode::Docstrings {
                docs.extend(Daemon::docstring_docs(&rel, &text, ext));
                continue;
            }
            if mode == CorpusMode::Units {
                docs.extend(Daemon::unit_docs(&rel, &text, ext));
                continue;
            }
            let body = if mode == CorpusMode::TwoTier && hot.contains(&rel) {
                text // горячее: полное тело
            } else {
                Daemon::signature_doc(&rel, &text, ext)
            };
            docs.push(TextDoc {
                id: rel.clone(),
                text: body,
                meta: rel,
            });
        }
        docs
    }

    /// Текст назначения файла (Signatures/TwoTier): путь, docstring
    /// модуля, по строке на AST-чанк: kind name signature — docstring.
    fn signature_doc(rel: &str, text: &str, ext: &str) -> String {
        let mut out = String::from(rel);
        out.push('\n');
        let md = crate::astchunks::module_doc(text, ext);
        if !md.is_empty() {
            out.push_str("mod ");
            out.push_str(&md);
            out.push('\n');
        }
        let chunks = crate::astchunks::extract_chunks(text, ext);
        if chunks.is_empty() {
            // нет AST (md/ш/прочее): путь + голова ≤600 символов
            let head: String = text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(600)
                .collect();
            out.push_str(&head);
            out.push('\n');
            return out;
        }
        for c in chunks {
            out.push_str(c.kind);
            out.push(' ');
            out.push_str(&c.name);
            if !c.signature.is_empty() {
                out.push(' ');
                out.push_str(&c.signature);
            }
            if !c.doc.is_empty() {
                out.push_str(" — ");
                out.push_str(&c.doc);
            }
            out.push('\n');
        }
        out
    }

    /// Rationale-слой (Docstrings): модульный docstring + docstring'и
    /// чанков отдельными короткими текстами (id = путь#Lстрока).
    fn docstring_docs(rel: &str, text: &str, ext: &str) -> Vec<TextDoc> {
        let mut out = Vec::new();
        let md = crate::astchunks::module_doc(text, ext);
        if !md.is_empty() {
            out.push(TextDoc {
                id: format!("{rel}#mod"),
                meta: rel.to_string(),
                text: format!("{rel} mod — {md}"),
            });
        }
        for c in crate::astchunks::extract_chunks(text, ext) {
            if c.doc.is_empty() {
                continue;
            }
            out.push(TextDoc {
                id: format!("{rel}#L{}", c.start_line),
                meta: rel.to_string(),
                text: format!("{rel} {} {} — {}", c.kind, c.name, c.doc),
            });
        }
        out
    }

    /// Единицы (Units): один AST-чанк = один текст, БЕЗ склейки в
    /// файл-док — путь и строка в КАЖДОМ тексте (запрос находит файл
    /// по назначению функции, а не только по первому чанку файла).
    /// Вид: «{rel}#L{line} — kind name signature — docstring ≤400»;
    /// суммарно текст ≤ ~700 симв < CHUNK_CHARS → chunk_plan даёт
    /// ровно 1 чанк (окно не нужно). id = {rel}#L{line}, meta = rel;
    /// модульный docstring — отдельный текст {rel}#mod; файл без AST
    /// (md/прочее) — один текст: путь + голова ≤600 символов.
    fn unit_docs(rel: &str, text: &str, ext: &str) -> Vec<TextDoc> {
        let chunks = crate::astchunks::extract_chunks(text, ext);
        if chunks.is_empty() {
            // нет AST: путь + голова ≤600 символов (как в signature_doc)
            let head: String = text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(600)
                .collect();
            return if head.is_empty() {
                Vec::new()
            } else {
                vec![TextDoc {
                    id: rel.to_string(),
                    meta: rel.to_string(),
                    text: format!("{rel}\n{head}"),
                }]
            };
        }
        let mut out = Vec::new();
        let md = crate::astchunks::module_doc(text, ext);
        if !md.is_empty() {
            out.push(TextDoc {
                id: format!("{rel}#mod"),
                meta: rel.to_string(),
                text: format!("{rel} — module — {}", Daemon::clip(&md, 400)),
            });
        }
        for c in chunks {
            let pre = format!("{rel}#L{} — ", c.start_line);
            let cap = 700usize.saturating_sub(pre.chars().count());
            // голова (kind name signature) — в одну строку, ≤400;
            // docstring добивает до cap, сам ≤400
            let head0 = format!("{} {} {}", c.kind, c.name, c.signature);
            let head0: String = head0.split_whitespace().collect::<Vec<_>>().join(" ");
            let head = Daemon::clip(&head0, cap.min(400));
            let rest = cap.saturating_sub(head.chars().count() + 3);
            let body = if c.doc.is_empty() || rest == 0 {
                head
            } else {
                format!("{} — {}", head, Daemon::clip(&c.doc, rest))
            };
            out.push(TextDoc {
                id: pre.trim_end_matches(" — ").to_string(),
                meta: rel.to_string(),
                text: format!("{pre}{body}"),
            });
        }
        out
    }

    /// Обрезка строки до n символов юникода.
    fn clip(s: &str, n: usize) -> String {
        s.chars().take(n).collect()
    }

    /// Горячие файлы (TwoTier): top-hot_n по in-degree import-графа —
    /// сколько ДРУГИХ файлов кэша warpbuild импортируют стем данного.
    /// Порядок: (-indegree, путь); кэш не читается → первые hot_n путей.
    // сигнатура без type-alias коллекций кэша — читаемее; clippy::type_complexity.
    #[allow(clippy::type_complexity)]
    fn hot_by_indegree(cache: &Path, rels: &[String], hot_n: usize) -> Vec<String> {
        let want: std::collections::HashSet<&String> = rels.iter().collect();
        let (mut stem_of, mut imports_of): (
            std::collections::HashMap<String, String>,
            Vec<(String, Vec<String>)>,
        ) = (Default::default(), Vec::new());
        if let Ok(b) = std::fs::read(cache)
            && let Ok(v) = serde_json::from_slice::<Value>(&b)
            && let Some(files) = v.get("files").and_then(Value::as_object)
        {
            for (rel, e) in files {
                if !want.contains(rel) {
                    continue;
                }
                let stem = e
                    .get(1)
                    .and_then(|m| m.get("stem").and_then(Value::as_str))
                    .unwrap_or("")
                    .to_string();
                let imps: Vec<String> = e
                    .get(1)
                    .and_then(|m| m.get("imports").and_then(Value::as_array))
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default();
                if !stem.is_empty() {
                    stem_of.insert(stem, rel.clone());
                }
                imports_of.push((rel.clone(), imps));
            }
        }
        let mut indeg: std::collections::HashMap<String, usize> = Default::default();
        for (rel, imps) in &imports_of {
            for imp in imps {
                if let Some(target) = stem_of.get(imp)
                    && target != rel
                {
                    *indeg.entry(target.clone()).or_insert(0) += 1;
                }
            }
        }
        let mut ranked: Vec<(String, usize)> = rels
            .iter()
            .map(|r| (r.clone(), indeg.get(r).copied().unwrap_or(0)))
            .collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        ranked.into_iter().take(hot_n).map(|(r, _)| r).collect()
    }

    /// Ключ кэша текст-корпуса: sha256(dim + отсортированные
    /// (id, len, sha256(текста))). По СОДЕРЖАНИЮ, а не по mtime: touch без
    /// правки не инвалидирует часы энкодирования, правка — инвалидирует
    /// всегда (даже при совпавших len и mtime).
    /// РЕЖИМ корпуса участвует в ключе (разные корпуса = разные
    /// ключи кэша) — кроме дефолта Full без exclude: там ключ бит-в-бит
    /// прежнему (переживает апгрейд без пересборки).
    fn corpus_cache_key(
        te: &TextEmbed,
        docs: &[TextDoc],
        mode: CorpusMode,
        hot_n: usize,
        exclude: &[String],
    ) -> String {
        use sha2::{Digest, Sha256};
        let legacy = mode == CorpusMode::Full && exclude.is_empty();
        let mut items: Vec<(&str, usize, String)> = docs
            .iter()
            .map(|d| {
                let mut h = Sha256::new();
                h.update(d.text.as_bytes());
                (
                    d.id.as_str(),
                    d.text.len(),
                    crate::sha256_hex(&h.finalize()),
                )
            })
            .collect();
        items.sort();
        let mut h = Sha256::new();
        if !legacy {
            h.update(mode.as_str().as_bytes());
            h.update([0u8]);
            h.update((hot_n as u64).to_le_bytes());
            for e in exclude {
                h.update((e.len() as u32).to_le_bytes());
                h.update(e.as_bytes());
            }
            h.update([0x1eu8]);
        }
        h.update(te.dim().to_le_bytes());
        for (id, len, sha) in items {
            h.update((id.len() as u32).to_le_bytes());
            h.update(id.as_bytes());
            h.update((len as u64).to_le_bytes());
            h.update(sha.as_bytes());
        }
        crate::sha256_hex(&h.finalize())[..32].to_string()
    }
}

/// Режим корпуса текст-индекса. Default — Full (бит-в-бит).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CorpusMode {
    Full,
    Signatures,
    TwoTier,
    Docstrings,
    Units,
}

impl CorpusMode {
    /// Поле "corpus" тела /build: отсутствует/""/"full" → Full
    /// (бит-в-бит); иное значение — честная ошибка 400.
    pub fn parse(v: Option<&str>) -> Result<Self> {
        match v {
            None | Some("") | Some("full") => Ok(CorpusMode::Full),
            Some("signatures") => Ok(CorpusMode::Signatures),
            Some("two_tier") => Ok(CorpusMode::TwoTier),
            Some("docstrings") => Ok(CorpusMode::Docstrings),
            Some("units") => Ok(CorpusMode::Units),
            Some(other) => Err(Error::program(format!(
                "an unknown corpus mode {other:?} \
                 (full|signatures|two_tier|docstrings|units)"
            ))),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            CorpusMode::Full => "full",
            CorpusMode::Signatures => "signatures",
            CorpusMode::TwoTier => "two_tier",
            CorpusMode::Docstrings => "docstrings",
            CorpusMode::Units => "units",
        }
    }
}

/// "exclude": ["runs/", …] → нормализованные префиксы каталогов.
fn norm_exclude(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|s| {
                    let s = s.trim().trim_start_matches("./");
                    if s.ends_with('/') {
                        s.to_string()
                    } else {
                        format!("{s}/")
                    }
                })
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// POST /build: граф (инкрементально) + текст-корпус, 1..N namespace'ов.
/// Тело: {"root", "corpus": "full|signatures|two_tier|docstrings|units"
/// (default full, бит-в-бит), "hot_n": N (default 40, two_tier),
/// "exclude": ["runs/", …] (префиксы-каталоги вне нейро-корпуса)}.
/// Вместо root — {"roots": [{"name","root"}, …] | {name: path, …}};
/// corpus/hot_n/exclude применяются к каждому корню, id = "name:rel".
/// Каждый /build задаёт ПОЛНЫЙ набор namespace'ов (прежние вытесняются).
fn do_build(d: &mut Daemon, body: &Value) -> Result<Value> {
    let mode = CorpusMode::parse(body.get("corpus").and_then(Value::as_str))?;
    let hot_n = body.get("hot_n").and_then(Value::as_u64).unwrap_or(40) as usize;
    let exclude = body.get("exclude").map(norm_exclude).unwrap_or_default();
    // режим валиден — только теперь меняем состояние (набор namespace'ов)
    d.ns.clear();
    // много репозиториев
    if let Some(roots) = body.get("roots") {
        let mut specs: Vec<(String, PathBuf)> = Vec::new();
        match roots {
            Value::Array(a) => {
                for v in a {
                    let name = v
                        .get("name")
                        .and_then(Value::as_str)
                        .ok_or_else(|| Error::program("roots[]: no field name"))?
                        .to_string();
                    let root = v
                        .get("root")
                        .and_then(Value::as_str)
                        .ok_or_else(|| Error::program("roots[]: no field root"))?;
                    specs.push((name, PathBuf::from(root)));
                }
            }
            Value::Object(m) => {
                for (name, v) in m {
                    let root = v
                        .as_str()
                        .ok_or_else(|| Error::program("roots: every value must be a path"))?;
                    specs.push((name.clone(), PathBuf::from(root)));
                }
            }
            _ => return Err(Error::program("roots: an array or an object")),
        }
        if specs.is_empty() {
            return Err(Error::program("roots is empty"));
        }
        let mut ns_out = Vec::new();
        let mut tot_files = 0usize;
        let mut tot_cached = 0usize;
        let mut max_ms = 0u64;
        let mut texts_sum = 0u64;
        let mut any_enc = false;
        for (name, root) in &specs {
            let out = build_one(d, name, root, true, mode, hot_n, &exclude)?;
            tot_files += out.build.files;
            tot_cached += out.build.cached_files;
            max_ms = max_ms.max(out.build.graph_ms);
            if out
                .texts
                .get("encoder")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                any_enc = true;
                texts_sum += out.texts.get("texts").and_then(Value::as_u64).unwrap_or(0);
            }
            ns_out.push(json!({
                "name": name,
                "root": root.display().to_string(),
                "build": out.build_val,
                "texts": out.texts,
            }));
        }
        let build_agg = json!({"files": tot_files,
                               "cached_files": tot_cached,
                               "graph_ms": max_ms});
        let texts_agg = if any_enc {
            json!({"encoder": true, "texts": texts_sum})
        } else {
            json!({"encoder": false})
        };
        return Ok(json!({"ok": true, "namespaces": ns_out,
                         "build": build_agg, "texts": texts_agg}));
    }
    // legacy: одиночный root, namespace "default", id БЕЗ префикса
    // (бит-в-бит прежнему контракту)
    let root = body
        .get("root")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::program("no field root (or roots)"))?;
    let out = build_one(d, "default", Path::new(root), false, mode, hot_n, &exclude)?;
    Ok(json!({"ok": true, "build": out.build_val, "texts": out.texts}))
}

struct OneOut {
    build_val: Value,
    build: warpbuild::BuildOut,
    texts: Value,
}

/// Сборка одного namespace'а: граф пофайлово-инкрементально,
/// текст-корпус в режиме mode с персистентностью кэша по содержимому
/// (GTI1); prefixed → id = "name:rel".
fn build_one(
    d: &mut Daemon,
    name: &str,
    root: &Path,
    prefixed: bool,
    mode: CorpusMode,
    hot_n: usize,
    exclude: &[String],
) -> Result<OneOut> {
    if !root.is_dir() {
        return Err(Error::graph(format!("not a directory: {}", root.display())));
    }
    let cache = root.join(".brain-rt/graph_cache.json");
    let tg = std::time::Instant::now();
    let (graph_json, mut meta) = warpbuild::build_graph_with_cache(root, Some(&cache))?;
    meta.graph_ms = tg.elapsed().as_millis() as u64;
    let ws = WarpSearch::load(&graph_json)?;

    let id_prefix = prefixed.then(|| name.to_string());
    // BuildOut сериализуем сам крейт — не может не сериализоваться
    let build_val = serde_json::to_value(&meta).unwrap_or_else(|_| json!({}));

    let mut ns = Ns {
        name: name.to_string(),
        root: root.to_path_buf(),
        id_prefix: id_prefix.clone(),
        ws: Some(ws),
        graph_meta: Some(meta.clone()),
        texts: None,
        mode,
        hot_n,
        exclude: exclude.to_vec(),
    };

    // текст-корпус только с энкодером (чанки требуют эмбеддинги)
    let mut texts_info = json!({"encoder": false});
    if let Some(te) = &d.te {
        let tc = std::time::Instant::now();
        let mut docs = Daemon::corpus_docs_mode(root, mode, hot_n, exclude);
        if let Some(pre) = &id_prefix {
            for doc in &mut docs {
                doc.id = format!("{pre}:{}", doc.id);
            }
        }
        // корпус ПЕРСИСТЕНТЕН (формат кэша — text_index.rs). Ключ =
        // sha256(dim + (id, len, sha256) всех текстов корпуса): содержимое
        // изменилось → новый ключ → честная пересборка; не изменилось →
        // load с диска за миллисекунды. В ключе участвует РЕЖИМ
        // (+hot_n/exclude). Кэш scoped по корню
        // (root/.brain-rt/text_cache) — namespace'ы не пересекаются.
        let corpus_key = Daemon::corpus_cache_key(te, &docs, mode, hot_n, exclude);
        let cache_dir = root.join(".brain-rt/text_cache");
        let mut from_cache = false;
        let idx = match SemanticTextIndex::load(&cache_dir, &corpus_key) {
            Ok(loaded) => {
                from_cache = true;
                loaded
            }
            Err(_) => {
                let mut idx = SemanticTextIndex::new(te, corpus_key.clone());
                idx.replace_corpus(te, &docs)?;
                // сохранение не критично: ошибка → просто без кэша
                let _ = idx.save(&cache_dir);
                idx
            }
        };
        let corpus_ms = tc.elapsed().as_millis() as u64;
        let n = idx.len();
        let n_chunks: usize = idx.texts.iter().map(|t| t.chunks.len()).sum();
        texts_info = json!({"encoder": true, "texts": n, "chunks": n_chunks,
                            "dim": te.dim(),
                            "corpus_mode": mode.as_str(),
                            "corpus_exclude": exclude,
                            "corpus_encode_ms": corpus_ms,
                            "corpus_from_cache": from_cache});
        ns.texts = Some(idx);
    }
    d.ns.retain(|n| n.name != name);
    d.ns.push(ns);
    Ok(OneOut {
        build_val,
        build: meta,
        texts: texts_info,
    })
}

/// Хиты с namespace-тегом: тег проставляется ПО ЗАПРОСУ (в каком
/// namespace'е искали — тот и тег; id-снифинг не нужен), legacy →
/// "default".
fn hits_json(hits: Vec<(String, f64, String)>, ms: u128) -> Value {
    let hits: Vec<Value> = hits
        .into_iter()
        .map(|(id, score, ns)| json!({"id": id, "score": score, "namespace": ns}))
        .collect();
    let count = hits.len();
    json!({"hits": hits, "count": count, "ms": ms})
}

fn do_query(d: &mut Daemon, body: &Value, mode: &str) -> Result<Value> {
    let q = body
        .get("query")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::program("no field query"))?;
    let k = body.get("k").and_then(Value::as_u64).unwrap_or(10) as usize;
    let t0 = std::time::Instant::now();
    // "ns" — запрос по одному namespace (изоляция); без ns — по
    // всем (в legacy один — прежнее поведение, список без слияния).
    let ns_filter = body.get("ns").and_then(Value::as_str);
    let names: Vec<String> = match ns_filter {
        Some(n) => {
            if !d.ns.iter().any(|x| x.name == n) {
                let have: Vec<&str> = d.ns.iter().map(|x| x.name.as_str()).collect();
                return Err(Error::program(format!(
                    "no namespace {n:?} (the existing ones: {have:?})"
                )));
            }
            vec![n.to_string()]
        }
        None => d.ns.iter().map(|x| x.name.clone()).collect(),
    };
    let in_targets = |n: &str| names.iter().any(|x| x == n);
    // по одному списку хитов на КАЖДЫЙ внесший вклад namespace
    // (id, score, namespace); один список → бит-в-бит прежнему ответу
    let mut lists: Vec<Vec<(String, f64, String)>> = Vec::new();
    match mode {
        "text" => {
            if !d
                .ns
                .iter()
                .any(|x| in_targets(&x.name) && x.texts.is_some())
            {
                return Err(Error::program(
                    "the text index is not built: run /build with the encoder",
                ));
            }
            for x in &d.ns {
                if !in_targets(&x.name) {
                    continue;
                }
                if let Some(idx) = &x.texts {
                    lists.push(
                        idx.bm25_rank(q, k)
                            .into_iter()
                            .map(|(id, s)| (id, s, x.name.clone()))
                            .collect(),
                    );
                }
            }
        }
        // графовый режим с опциональным расширением запроса —
        // соседи 1-го уровня топ-хитов с затуханием. Тело:
        // {"query","k","mode":"graph","expand":true,"decay":0.6}
        "graph" => {
            if !d.ns.iter().any(|x| in_targets(&x.name) && x.ws.is_some()) {
                return Err(Error::program("the graph is not built: run /build"));
            }
            let expand = body.get("expand").and_then(Value::as_bool).unwrap_or(false);
            let decay = body.get("decay").and_then(Value::as_f64).unwrap_or(0.6);
            for x in &mut d.ns {
                if !in_targets(&x.name) {
                    continue;
                }
                if let Some(ws) = &mut x.ws {
                    let hits = if expand {
                        ws.query_expanded(q, 2, k, 4, decay)
                    } else {
                        ws.query(q, 2, k)
                    };
                    lists.push(
                        hits.into_iter()
                            .map(|h| (h.id.clone(), h.score(), x.name.clone()))
                            .collect(),
                    );
                }
            }
        }
        _ => {
            let te = d.te.as_ref().ok_or_else(|| {
                Error::weights_missing("the encoder is not loaded (no weights): text-only mode")
            })?;
            if !d
                .ns
                .iter()
                .any(|x| in_targets(&x.name) && x.texts.is_some())
            {
                return Err(Error::program(
                    "the text index is not built: run /build with the encoder",
                ));
            }
            for x in &d.ns {
                if !in_targets(&x.name) {
                    continue;
                }
                if let Some(idx) = &x.texts {
                    let hits = idx.query_hybrid(te, q, k, mode)?;
                    lists.push(
                        hits.into_iter()
                            .map(|(id, s)| (id, s, x.name.clone()))
                            .collect(),
                    );
                }
            }
        }
    }
    // слияние нескольких namespace'ов: hybrid/semantic — RRF по ранжиро-
    // ванным спискам, text/graph — max-score; один список — без слияния
    let hits: Vec<(String, f64, String)> = if lists.len() == 1 {
        lists.pop().unwrap_or_default()
    } else if mode == "text" || mode == "graph" {
        // BM25-скоры/графовые скоры между корпусами сопоставимы грубо —
        // max-score merge, ties — id asc
        let mut all: Vec<(String, f64, String)> = lists.into_iter().flatten().collect();
        // scores are finite (BM25/RRF/graph formulas over finite f64);
        // a NaN sorts as Equal instead of panicking
        all.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
        });
        all.truncate(k.max(1));
        all
    } else {
        // ранги разных корпусов несопоставимы — RRF (детерминизм: id asc)
        let plain: Vec<Vec<(String, f64)>> = lists
            .iter()
            .map(|l| l.iter().map(|(i, s, _)| (i.clone(), *s)).collect())
            .collect();
        rrf(&plain, k)
            .into_iter()
            .map(|(id, score)| {
                let ns = lists
                    .iter()
                    .flatten()
                    .find(|(i, _, _)| *i == id)
                    .map(|(_, _, n)| n.clone())
                    .unwrap_or_default();
                (id, score, ns)
            })
            .collect()
    };
    Ok(hits_json(hits, t0.elapsed().as_millis()))
}

/// POST /watch — запустить/остановить FSEvents-вотчер по корню.
/// {"root": R} — старт (или перезапуск) слота корня R; {"stop": true} —
/// стоп всех; {"stop": true, "root": R} — стоп одного. Требует
/// Arc-состояния: поток вотчера сам выполняет инкремент (watch_update).
fn do_watch(state: &Arc<Mutex<Daemon>>, d: &mut Daemon, body: &Value) -> Result<Value> {
    let stop = body.get("stop").and_then(Value::as_bool).unwrap_or(false);
    let root_field = body.get("root").and_then(Value::as_str);
    if stop {
        return match root_field {
            Some(r) => {
                let had = d.watch.iter().any(|s| s.root == Path::new(r));
                // удаление слота дропает WatchHandle → поток останавливается
                d.watch.retain(|s| s.root != Path::new(r));
                Ok(json!({"ok": true, "watch": {"active": false, "root": r,
                          "stopped": had}}))
            }
            None => {
                let stopped = d.watch.len();
                d.watch.clear();
                Ok(json!({"ok": true, "watch": {"active": false},
                          "stopped": stopped}))
            }
        };
    }
    let root = root_field.ok_or_else(|| Error::program("no field root"))?;
    let root = PathBuf::from(root);
    if !root.is_dir() {
        return Err(Error::graph(format!("not a directory: {}", root.display())));
    }
    // прежний слот этого корня — стоп (поток + подписка FSEvents)
    d.watch.retain(|s| s.root != root);
    let stats: Arc<Mutex<WatchStats>> = Arc::new(Mutex::new(WatchStats::default()));
    let stats_cb = stats.clone();
    let state_cb = state.clone();
    let root_cb = root.clone();
    let handle = crate::watch::spawn(root.clone(), move |paths| {
        let t = std::time::Instant::now();
        let mut d = state_cb.lock().unwrap_or_else(|e| e.into_inner());
        watch_update(&mut d, &root_cb, &paths);
        let mut st = stats_cb.lock().unwrap_or_else(|e| e.into_inner());
        st.rebuilds += 1;
        st.last_rebuild_ms = Some(crate::watch::now_ms());
        st.last_rebuild_ms_dur = Some(t.elapsed().as_millis() as u64);
    })?;
    let slot = WatchSlot {
        root: root.clone(),
        handle: Mutex::new(handle),
        stats,
    };
    let status = {
        let st = slot.stats.lock().unwrap_or_else(|e| e.into_inner());
        st.status_json(&root.display().to_string())
    };
    d.watch.push(slot);
    Ok(json!({"ok": true, "watch": status}))
}

/// Инкремент по событию watch. Граф — инкрементальная пересборка
/// (пофайловый кэш: перекачиваются только изменённые файлы;
/// добавленные появляются, удалённые вычищаются). Текст-индекс — дельта
/// sync_corpus в ТОМ ЖЕ режиме корпуса, которым строился корень:
/// перекодируются только изменившиеся файлы, удалённые исчезают; затем
/// ключ корпуса по свежему содержимому и сохранение — дельта
/// переживает рестарт: следующий /build находит кэш по ключу.
fn watch_update(d: &mut Daemon, root: &Path, paths: &[PathBuf]) {
    // Собственные записи кэшей демона (.brain-rt/…) сами порождают
    // события FSEvents — без гейта получили бы бесконечный цикл
    // «событие → пересборка → запись → событие». Скрытая первая
    // компонента пути (.brain-rt, .git, …) — не наш клиент.
    let relevant: Vec<&PathBuf> = paths
        .iter()
        .filter(|p| {
            p.strip_prefix(root)
                .ok()
                .and_then(|r| r.components().next())
                .map(|c| !c.as_os_str().to_string_lossy().starts_with('.'))
                .unwrap_or(false)
        })
        .collect();
    if relevant.is_empty() {
        return;
    }
    let Some(ns) = d.ns.iter_mut().find(|n| n.root == root) else {
        return; // watch на не-build'нутый корень — граф не трогаем
    };
    // 1) граф: инкрементальная пересборка
    let cache = root.join(".brain-rt/graph_cache.json");
    if let Ok((graph_json, meta)) = warpbuild::build_graph_with_cache(root, Some(&cache))
        && let Ok(ws) = WarpSearch::load(&graph_json)
    {
        ns.ws = Some(ws);
        ns.graph_meta = Some(meta);
    }
    // 2) текст-индекс: дельта корпуса (sync_corpus — перекодируется
    // только изменённое) + персистентность под ключом свежего корпуса
    let Some(idx) = &mut ns.texts else { return };
    let Some(te) = d.te.as_ref() else { return };
    let mut fresh = Daemon::corpus_docs_mode(root, ns.mode, ns.hot_n, &ns.exclude);
    if let Some(pre) = &ns.id_prefix {
        for doc in &mut fresh {
            doc.id = format!("{pre}:{}", doc.id);
        }
    }
    if idx.sync_corpus(te, &fresh).is_ok() {
        idx.key = Daemon::corpus_cache_key(te, &fresh, ns.mode, ns.hot_n, &ns.exclude);
        // сохранение не критично: ошибка → дельта без кэша (как в /build)
        let _ = idx.save(&root.join(".brain-rt/text_cache"));
    }
}

/// Маршрутизация: (метод, путь, JSON-тело) → (код, JSON-ответ).
/// Принимает Arc-состояние: /watch спавнит поток с этим Arc;
/// d — уже залоченный guard того же состояния.
fn route(
    state: &Arc<Mutex<Daemon>>,
    d: &mut Daemon,
    method: &str,
    path: &str,
    body: &str,
) -> (u16, Value) {
    let parsed: std::result::Result<Value, serde_json::Error> = if body.trim().is_empty() {
        Ok(Value::Null)
    } else {
        serde_json::from_str(body)
    };
    let (code, val) = match (method, path) {
        ("GET", "/health") => {
            let (mut nodes, mut edges) = (0usize, 0usize);
            for ns in &d.ns {
                if let Some(w) = &ns.ws {
                    let s = w.stats();
                    nodes += s.0;
                    edges += s.1;
                }
            }
            let texts: usize =
                d.ns.iter()
                    .filter_map(|n| n.texts.as_ref())
                    .map(|t| t.texts.len())
                    .sum();
            let watch = if d.watch.is_empty() {
                Value::Null
            } else {
                json!({"active": true, "slots": d.watch.iter()
                    .map(|s| {
                        let st = s.stats.lock()
                            .unwrap_or_else(|e| e.into_inner());
                        st.status_json(&s.root.display().to_string())
                    })
                    .collect::<Vec<_>>()})
            };
            (
                200,
                json!({
                    "status": "ok",
                    "root": d.ns.first().map(|n| n.root.display().to_string()),
                    "namespaces": d.ns.iter()
                        .map(|n| json!({"name": n.name,
                                        "root": n.root.display().to_string()}))
                        .collect::<Vec<_>>(),
                    "graph": {"nodes": nodes, "edges": edges},
                    "texts": texts,
                    "encoder": d.te.is_some(),
                    "encoder_load_ms": d.encoder_load_ms,
                    "watch": watch,
                }),
            )
        }
        // ошибки демона отвечают телом {"error": "<сообщение>"} — код
        // Error Join'ит в контракт на CLI-уровне (см. error.rs)
        ("POST", "/build") => match parsed {
            Ok(v) => match do_build(d, &v) {
                Ok(out) => (200, out),
                Err(e) => (400, json!({"error": e.message})),
            },
            Err(e) => (400, json!({"error": format!("json: {e}")})),
        },
        ("POST", "/watch") => match parsed {
            Ok(v) => match do_watch(state, d, &v) {
                Ok(out) => (200, out),
                Err(e) => (400, json!({"error": e.message})),
            },
            Err(e) => (400, json!({"error": format!("json: {e}")})),
        },
        ("POST", "/query_hybrid") => match parsed {
            Ok(v) => match do_query(d, &v, "hybrid") {
                Ok(out) => (200, out),
                Err(e) => (400, json!({"error": e.message})),
            },
            Err(e) => (400, json!({"error": format!("json: {e}")})),
        },
        ("POST", "/query_graph") => match parsed {
            Ok(v) => match do_query(d, &v, "graph") {
                Ok(out) => (200, out),
                Err(e) => (400, json!({"error": e.message})),
            },
            Err(e) => (400, json!({"error": format!("json: {e}")})),
        },
        ("POST", "/semantic") => match parsed {
            Ok(v) => match do_query(d, &v, "semantic") {
                Ok(out) => (200, out),
                Err(e) => (400, json!({"error": e.message})),
            },
            Err(e) => (400, json!({"error": format!("json: {e}")})),
        },
        ("POST", "/text_index") => match parsed {
            Ok(v) => match do_query(d, &v, "text") {
                Ok(out) => (200, out),
                Err(e) => (400, json!({"error": e.message})),
            },
            Err(e) => (400, json!({"error": format!("json: {e}")})),
        },
        _ => (404, json!({"error": format!("no such path {path}")})),
    };
    (code, val)
}

/// Прочитать один HTTP-запрос (until \r\n\r\n + Content-Length body).
/// Все ошибки — `INPUT_PROGRAM` (код и сообщение уходят в 400-ответ).
async fn read_request(sock: &mut TcpStream) -> Result<(String, String, String)> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        let n = sock
            .read(&mut chunk)
            .await
            .map_err(|e| Error::program(format!("read: {e}")))?;
        if n == 0 {
            return Err(Error::program("the client closed the connection"));
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > MAX_HEAD + MAX_BODY {
            return Err(Error::program("the request is too large"));
        }
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if buf.len() > MAX_HEAD {
            return Err(Error::program("the headers are too large"));
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let req = lines.next().unwrap_or("").to_string();
    let mut clen = 0usize;
    for l in lines {
        if let Some(v) = l.to_ascii_lowercase().strip_prefix("content-length:") {
            clen = v
                .trim()
                .parse()
                .map_err(|_| Error::program("content-length"))?;
        }
    }
    if clen > MAX_BODY {
        return Err(Error::program("the body is too large"));
    }
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < clen {
        let n = sock
            .read(&mut chunk)
            .await
            .map_err(|e| Error::program(format!("read: {e}")))?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(clen);
    let mut parts = req.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    Ok((method, path, String::from_utf8_lossy(&body).to_string()))
}

async fn handle_conn(mut sock: TcpStream, state: Arc<Mutex<Daemon>>) {
    let res = read_request(&mut sock).await;
    let (code, val) = match res {
        Ok((method, path, body)) => {
            let mut d = state.lock().unwrap_or_else(|e| e.into_inner());
            route(&state, &mut d, &method, &path, &body)
        }
        Err(e) => (400, json!({"error": e.message})),
    };
    let payload = val.to_string();
    let status = match code {
        200 => "200 OK",
        400 => "400 Bad Request",
        404 => "404 Not Found",
        _ => "500 Internal Server Error",
    };
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{}",
        payload.len(),
        payload
    );
    let _ = sock.write_all(resp.as_bytes()).await;
    let _ = sock.shutdown().await;
}

/// Поднять демона на указанном адресе (block forever). Ошибка bind/accept
/// — `TOOL_IO` (сообщение — текст io-ошибки): один тип ошибки крейта для
/// всех падающих публичных функций.
pub async fn serve(addr: SocketAddr, daemon: Daemon) -> Result<()> {
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| Error::io(e.to_string()))?;
    let state = Arc::new(Mutex::new(daemon));
    loop {
        let (sock, _) = listener
            .accept()
            .await
            .map_err(|e| Error::io(e.to_string()))?;
        let st = state.clone();
        tokio::spawn(handle_conn(sock, st));
    }
}

/// Тестовый/программный запуск: bind 127.0.0.1:0 (случайный свободный
/// порт), вернуть фактический адрес. Ошибка bind/local_addr — `TOOL_IO`.
pub async fn spawn_test_daemon(daemon: Daemon) -> Result<SocketAddr> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| Error::io(e.to_string()))?;
    let addr = listener
        .local_addr()
        .map_err(|e| Error::io(e.to_string()))?;
    let state = Arc::new(Mutex::new(daemon));
    tokio::spawn(async move {
        loop {
            if let Ok((sock, _)) = listener.accept().await {
                let st = state.clone();
                tokio::spawn(handle_conn(sock, st));
            }
        }
    });
    Ok(addr)
}

/// Мини-клиент (тесты/бенч): один HTTP-запрос → (код, JSON).
pub async fn http_json(
    addr: SocketAddr,
    method: &str,
    path: &str,
    body: &str,
) -> Result<(u16, Value)> {
    let req = if body.is_empty() {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: x\r\n\
                 Connection: close\r\n\r\n"
        )
    } else {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: x\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
    };
    let mut sock =
        tokio::time::timeout(std::time::Duration::from_secs(10), TcpStream::connect(addr))
            .await
            .map_err(|_| Error::io("a connect timeout"))?
            .map_err(|e| Error::io(format!("connect: {e}")))?;
    sock.write_all(req.as_bytes())
        .await
        .map_err(|e| Error::io(format!("write: {e}")))?;
    let mut raw = Vec::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        sock.read_to_end(&mut raw),
    )
    .await
    .map_err(|_| Error::io("a response timeout"))?
    .map_err(|e| Error::io(format!("read: {e}")))?;
    let text = String::from_utf8_lossy(&raw);
    let code: u16 = text
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let json_part = text.split("\r\n\r\n").nth(1).unwrap_or("{}");
    let val = serde_json::from_str(json_part).unwrap_or_else(|_| json!({"raw": json_part}));
    Ok((code, val))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_project(d: &Path) {
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(
            d.join("src/alpha_mod.py"),
            concat!(
                "import beta_mod\n\ndef alpha_fn():\n    pass\n\n",
                "class BetaCls:\n    pass\n"
            ),
        )
        .unwrap();
        std::fs::write(
            d.join("src/beta_mod.py"),
            concat!(
                "from alpha_mod import alpha_fn\n\ndef gamma_fn(x):\n",
                "    return x\n\n",
                "def deliver_payment(user):\n    return 'ok'\n"
            ),
        )
        .unwrap();
        // третий файл: без токенов запроса (иначе idf=0 на крошечном
        // корпусе: термин в половине чанков даёт ln(1)=0)
        std::fs::write(
            d.join("src/gamma_mod.py"),
            "def gamma_fn(x):\n    return x\n",
        )
        .unwrap();
    }

    fn fixture_daemon() -> Daemon {
        let weights = crate::embed::fixture_weights_dir(false).unwrap();
        let te = TextEmbed::load(&weights).unwrap();
        Daemon {
            te: Some(te),
            ..Daemon::default()
        }
    }

    /// /health на случайном порту отвечает статусом.
    #[tokio::test]
    async fn health_on_random_port() {
        let addr = spawn_test_daemon(Daemon::default()).await.unwrap(); // без энкодера (REAL-веса из ~ не подмешиваем)
        let (code, v) = http_json(addr, "GET", "/health", "").await.unwrap();
        assert_eq!(code, 200);
        assert_eq!(v["status"], "ok");
        assert_eq!(v["encoder"], false);
        assert_eq!(v["watch"], Value::Null, "watch не активен до /watch");
        // мусорный путь → 404
        let (code, _) = http_json(addr, "GET", "/нет", "").await.unwrap();
        assert_eq!(code, 404);
    }

    fn tmp(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    /// Полный цикл: /build маленького корпуса → /text_index, /query_hybrid,
    /// /semantic (фикстурный энкодер, timeout на всех запросах).
    #[tokio::test]
    async fn build_and_queries_small_corpus() {
        let dir = std::env::temp_dir().join(format!(
            "daemon-t-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        mk_project(&dir);
        let addr = spawn_test_daemon(fixture_daemon()).await.unwrap();

        let (code, v) = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            http_json(addr, "POST", "/build", &json!({"root": dir}).to_string()),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(code, 200, "{v}");
        assert!(v["build"]["files"].as_u64().unwrap() >= 2);
        assert_eq!(v["texts"]["encoder"], true);

        // повторный /build — пофайловый кэш: 0 перекачано
        let (_, v2) = http_json(addr, "POST", "/build", &json!({"root": dir}).to_string())
            .await
            .unwrap();
        assert_eq!(
            v2["build"]["cached_files"].as_u64().unwrap(),
            v2["build"]["files"].as_u64().unwrap()
        );

        let q = json!({"query": "deliver_payment", "k": 3}).to_string();
        let (code, v) = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            http_json(addr, "POST", "/text_index", &q),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(code, 200, "{v}");
        assert_eq!(
            v["hits"][0]["id"], "src/beta_mod.py",
            "BM25 должен найти файл по токенам"
        );

        let (code, v) = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            http_json(addr, "POST", "/query_hybrid", &q),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(code, 200, "{v}");
        let ids: Vec<&str> = v["hits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["id"].as_str().unwrap())
            .collect();
        assert!(ids.contains(&"src/beta_mod.py"), "{v}");

        let (code, _) = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            http_json(addr, "POST", "/semantic", &q),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(code, 200);

        // ошибка: запрос без query → 400
        let (code, v) = http_json(addr, "POST", "/query_hybrid", "{}")
            .await
            .unwrap();
        assert_eq!(code, 400);
        assert!(v["error"].as_str().unwrap().contains("query"));

        // /query_graph — база и с расширением; расширение не
        // теряет базовый топ-хит
        let qg = json!({"query": "deliver_payment", "k": 5,
                        "mode": "graph"})
        .to_string();
        let (code, v) = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            http_json(addr, "POST", "/query_graph", &qg),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(code, 200, "{v}");
        assert!(
            v["hits"]
                .as_array()
                .unwrap()
                .iter()
                .any(|h| { h["id"].as_str().unwrap_or("").contains("deliver_payment") })
        );
        let qgx = json!({"query": "deliver_payment", "k": 5,
                         "mode": "graph", "expand": true,
                         "decay": 0.6})
        .to_string();
        let (code, vx) = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            http_json(addr, "POST", "/query_graph", &qgx),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(code, 200, "{vx}");
        assert!(
            vx["hits"]
                .as_array()
                .unwrap()
                .iter()
                .any(|h| { h["id"].as_str().unwrap_or("").contains("deliver_payment") }),
            "расширение потеряло сид: {vx}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Текст-корпус ПЕРСИСТЕНТЕН между /build и рестартами демона
    /// (урок боя: энкодирование большого корпуса на CPU — часы, они
    /// выбрасывались при каждом рестарте). Второй /build того же содержимого — из кэша;
    /// правка файла — честная пересборка (ключ по СОДЕРЖАНИЮ); touch без
    /// правки содержимого кэш НЕ инвалидирует.
    #[tokio::test]
    async fn corpus_cache_persists_and_invalidates_on_content() {
        let dir = std::env::temp_dir().join(format!(
            "daemon-dc-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        mk_project(&dir);
        let addr = spawn_test_daemon(fixture_daemon()).await.unwrap();
        let body = json!({"root": dir}).to_string();

        // 1-й /build: строит (кэша нет)
        let (code, v1) = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            http_json(addr, "POST", "/build", &body),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(code, 200, "{v1}");
        assert_eq!(v1["texts"]["corpus_from_cache"], false, "{v1}");
        let n1 = v1["texts"]["texts"].as_u64().unwrap();
        assert!(n1 >= 2);
        let key_file = std::fs::read_dir(dir.join(".brain-rt/text_cache"))
            .expect("каталог кэша корпуса создан")
            .flatten()
            .find(|e| e.path().extension().and_then(|x| x.to_str()) == Some("bin"))
            .expect("файл кэша .bin создан")
            .path();

        // 2-й /build: то же содержимое → из кэша
        let (code, v2) = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            http_json(addr, "POST", "/build", &body),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(code, 200, "{v2}");
        assert_eq!(v2["texts"]["corpus_from_cache"], true, "{v2}");
        assert_eq!(v2["texts"]["texts"].as_u64().unwrap(), n1);

        // поиск по загруженному из кэша корпусу работает
        let q = json!({"query": "deliver_payment", "k": 3}).to_string();
        let (code, vq) = http_json(addr, "POST", "/text_index", &q).await.unwrap();
        assert_eq!(code, 200);
        assert_eq!(vq["hits"][0]["id"], "src/beta_mod.py");

        // touch без правки содержимого: mtime меняется, ключ — нет
        let f = dir.join("src/beta_mod.py");
        let before = f.metadata().unwrap().modified().unwrap();
        let later = before + std::time::Duration::from_secs(600);
        std::fs::File::options()
            .write(true)
            .open(&f)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(later))
            .ok();
        let (_, v3) = http_json(addr, "POST", "/build", &body).await.unwrap();
        assert_eq!(
            v3["texts"]["corpus_from_cache"], true,
            "touch без правки не должен инвалидировать кэш: {v3}"
        );

        // правка содержимого → ключ другой → пересборка и новый файл кэша
        std::fs::write(&f, "def deliver_payment(amount):\n    return amount + 1\n").unwrap();
        let (code, v4) = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            http_json(addr, "POST", "/build", &body),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(code, 200, "{v4}");
        assert_eq!(
            v4["texts"]["corpus_from_cache"], false,
            "правка содержимого обязана инвалидировать кэш: {v4}"
        );
        assert!(
            key_file.exists(),
            "старый кэш не удалён (другой ключ живёт)"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Без энкодера и без /build semantic/hybrid дают 400 (честный
    /// текст ошибки), /health показывает encoder=false.
    #[tokio::test]
    async fn no_encoder_errors_honest() {
        let dir = std::env::temp_dir().join(format!(
            "daemon-t2-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        mk_project(&dir);
        let addr = spawn_test_daemon(Daemon::default()).await.unwrap(); // без энкодера (REAL-веса из ~ не подмешиваем)
        let (code, v) = http_json(addr, "POST", "/build", &json!({"root": dir}).to_string())
            .await
            .unwrap();
        assert_eq!(code, 200);
        assert_eq!(v["texts"]["encoder"], false);
        let (code, v) = http_json(
            addr,
            "POST",
            "/query_hybrid",
            &json!({"query": "x"}).to_string(),
        )
        .await
        .unwrap();
        assert_eq!(code, 400);
        assert!(v["error"].as_str().unwrap().contains("encoder"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ── режимы корпуса (signatures/two_tier/docstrings/exclude)

    /// Фикс-репо с докстрингами: alpha импортирует beta, у файлов
    /// модульные докстринги, у функций — свои.
    fn mk_docs_project(d: &Path) {
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(
            d.join("src/alpha_mod.py"),
            concat!(
                "\"\"\"Модуль альфы: импортирует бету.\n\"\"\"\n",
                "import beta_mod\n\n",
                "def alpha_fn():\n    \"\"\"Считает альфу.\"\"\"\n    pass\n\n",
                "class BetaCls:\n    \"\"\"Класс-обёртка.\"\"\"\n    pass\n"
            ),
        )
        .unwrap();
        std::fs::write(
            d.join("src/beta_mod.py"),
            concat!(
                "\"\"\"Модуль беты: платежи и гамма.\"\"\"\n",
                "from alpha_mod import alpha_fn\n\n",
                "def gamma_fn(x):\n    return x\n\n",
                "def deliver_payment(user):\n    return 'ok'\n"
            ),
        )
        .unwrap();
    }

    /// parse режима: default full, неизвестное значение — честный Err.
    #[test]
    fn corpus_mode_parse_default_and_errors() {
        assert_eq!(CorpusMode::parse(None).unwrap(), CorpusMode::Full);
        assert_eq!(CorpusMode::parse(Some("")).unwrap(), CorpusMode::Full);
        assert_eq!(CorpusMode::parse(Some("full")).unwrap(), CorpusMode::Full);
        assert_eq!(
            CorpusMode::parse(Some("signatures")).unwrap(),
            CorpusMode::Signatures
        );
        assert_eq!(
            CorpusMode::parse(Some("two_tier")).unwrap(),
            CorpusMode::TwoTier
        );
        assert_eq!(
            CorpusMode::parse(Some("docstrings")).unwrap(),
            CorpusMode::Docstrings
        );
        assert_eq!(CorpusMode::parse(Some("units")).unwrap(), CorpusMode::Units);
        assert_eq!(CorpusMode::Units.as_str(), "units");
        assert!(CorpusMode::parse(Some("чужой_режим")).is_err());
        let err = CorpusMode::parse(Some("nope")).unwrap_err();
        assert!(err.message.contains("units"), "{err}");
    }

    /// Сигнатурный корпус КОРОЧЕ полного и несёт назначение (путь,
    /// docstring модуля, kind name signature — docstring).
    #[test]
    fn signatures_shorter_than_full_with_purpose() {
        let dir = std::env::temp_dir().join(format!(
            "dcm2-sig-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        mk_docs_project(&dir);
        let full = Daemon::corpus_docs_mode(&dir, CorpusMode::Full, 0, &[]);
        let sig = Daemon::corpus_docs_mode(&dir, CorpusMode::Signatures, 0, &[]);
        assert_eq!(full.len(), sig.len(), "один док на файл в обоих режимах");
        let fsum: usize = full.iter().map(|d| d.text.len()).sum();
        let ssum: usize = sig.iter().map(|d| d.text.len()).sum();
        assert!(ssum < fsum, "сигнатуры {} < полных {}", ssum, fsum);
        let alpha = sig
            .iter()
            .find(|d| d.id == "src/alpha_mod.py")
            .expect("alpha в корпусе");
        assert!(alpha.text.contains("Модуль альфы"), "{}", alpha.text);
        assert!(alpha.text.contains("fn alpha_fn"));
        assert!(alpha.text.contains("Считает альфу"));
        assert!(alpha.text.contains("class BetaCls"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ключ кэша: default (Full, без exclude) бит-в-бит прежнему; режим,
    /// hot_n и exclude меняют ключ (разные корпуса = разные ключи).
    #[test]
    fn corpus_cache_key_mode_dependent() {
        let dir = std::env::temp_dir().join(format!(
            "dcm2-key-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        mk_docs_project(&dir);
        let weights = crate::embed::fixture_weights_dir(false).unwrap();
        let te = TextEmbed::load(&weights).unwrap();
        let docs = Daemon::corpus_docs_mode(&dir, CorpusMode::Full, 0, &[]);
        let k = |m, hn: usize, ex: &[&str]| {
            Daemon::corpus_cache_key(
                &te,
                &docs,
                m,
                hn,
                &ex.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            )
        };
        let legacy = k(CorpusMode::Full, 0, &[]);
        assert_eq!(legacy, k(CorpusMode::Full, 0, &[]), "детерминирован");
        assert_ne!(legacy, k(CorpusMode::Signatures, 0, &[]));
        assert_ne!(legacy, k(CorpusMode::TwoTier, 5, &[]));
        assert_ne!(legacy, k(CorpusMode::Docstrings, 0, &[]));
        assert_ne!(legacy, k(CorpusMode::Units, 0, &[]));
        assert_ne!(
            k(CorpusMode::Signatures, 0, &[]),
            k(CorpusMode::Units, 0, &[]),
            "units ≠ signatures"
        );
        assert_ne!(legacy, k(CorpusMode::Full, 0, &["src/x"]));
        assert_ne!(
            k(CorpusMode::TwoTier, 5, &[]),
            k(CorpusMode::TwoTier, 7, &[]),
            "hot_n в ключе"
        );
        // docs другие → ключ другой даже в одном режиме (ключ по содержимому)
        let mut docs2 = docs.clone();
        docs2[0].text.push_str("// правка\n");
        assert_ne!(
            Daemon::corpus_cache_key(&te, &docs, CorpusMode::Full, 0, &[]),
            Daemon::corpus_cache_key(&te, &docs2, CorpusMode::Full, 0, &[])
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&weights);
    }

    /// TwoTier = сигнатуры всех + ПОЛНОЕ тело ровно hot_n горячих.
    #[test]
    fn two_tier_is_signatures_plus_hot_bodies() {
        let dir = std::env::temp_dir().join(format!(
            "dcm2-tt-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        mk_docs_project(&dir);
        let cache = dir.join(".brain-rt/graph_cache.json");
        warpbuild::build_graph_with_cache(&dir, Some(&cache)).unwrap();
        let sig = Daemon::corpus_docs_mode(&dir, CorpusMode::Signatures, 0, &[]);
        let tt = Daemon::corpus_docs_mode(&dir, CorpusMode::TwoTier, 1, &[]);
        assert_eq!(sig.len(), tt.len());
        let mut hot = Vec::new();
        for (s, t) in sig.iter().zip(tt.iter()) {
            assert_eq!(s.id, t.id, "порядок и id совпадают");
            if s.text != t.text {
                hot.push(t.id.clone());
                assert!(
                    t.text.len() > s.text.len(),
                    "горячий {} длиннее сигнатуры",
                    t.id
                );
            }
        }
        assert_eq!(hot.len(), 1, "hot_n=1 → ровно одно полное тело: {hot:?}");
        // не-горячие — сигнатуры (короче полного текста файла)
        for d in tt.iter().filter(|d| d.id != hot[0]) {
            let full_len = std::fs::read_to_string(dir.join(&d.id)).unwrap().len();
            assert!(d.text.len() < full_len, "{} не тело", d.id);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Docstrings: rationale-слой непуст, привязан к чанку (id#Lстрока),
    /// meta = файл; модульный докстринг представлен.
    #[test]
    fn docstrings_anchored_and_nonempty() {
        let dir = std::env::temp_dir().join(format!(
            "dcm2-ds-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        mk_docs_project(&dir);
        let ds = Daemon::corpus_docs_mode(&dir, CorpusMode::Docstrings, 0, &[]);
        assert!(!ds.is_empty(), "docstring-слой не пуст");
        assert!(
            ds.iter()
                .all(|d| d.id.contains('#') && !d.meta.is_empty() && !d.text.is_empty())
        );
        assert!(ds.iter().any(|d| d.id == "src/alpha_mod.py#mod"));
        assert!(ds.iter().any(|d| d.text.contains("Считает альфу")));
        // у beta только модульный докстринг (у gamma_fn/deliver_payment
        // докстрингов нет) → ровно один привязанный текст
        assert_eq!(
            ds.iter()
                .filter(|d| d.id.starts_with("src/beta_mod.py#"))
                .count(),
            1
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ── DC-2 (DAEMON-CORPUS-2): режим units — один AST-чанк = один текст

    /// Units: единица = AST-чанк (id {rel}#L{line}, meta = rel),
    /// модульный docstring — отдельный текст #mod; файл без AST (md) —
    /// голова, id = путь; текстов больше, чем файлов (нет склейки).
    #[test]
    fn units_one_text_per_ast_chunk() {
        let dir = std::env::temp_dir().join(format!(
            "dcm2-units-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        mk_docs_project(&dir);
        std::fs::write(
            dir.join("README.md"),
            "# Титул\n\nНазначение репо: озеро тулз.\n",
        )
        .unwrap();
        let units = Daemon::corpus_docs_mode(&dir, CorpusMode::Units, 0, &[]);
        let sig = Daemon::corpus_docs_mode(&dir, CorpusMode::Signatures, 0, &[]);
        // нет склейки: текстов больше, чем файлов (3 файла)
        assert_eq!(sig.len(), 3);
        assert!(
            units.len() > sig.len(),
            "units {} > signatures {}",
            units.len(),
            sig.len()
        );
        // каждый текст ≤ CHUNK_CHARS → chunk_plan даёт РОВНО 1 чанк
        for d in &units {
            let chars = d.text.chars().count();
            assert!(
                chars <= crate::embed_index::CHUNK_CHARS,
                "{}: {} симв",
                d.id,
                chars
            );
            let plan = crate::embed_index::chunk_plan(chars, d.text.len() as u64);
            assert_eq!(plan.len(), 1, "{}: {} окна", d.id, plan.len());
        }
        // чанк-единицы: fn alpha_fn — свой текст с докстрингом,
        // id {rel}#L{line}, meta = rel (по id возвращается файл)
        let afn = units
            .iter()
            .find(|d| d.text.contains("fn alpha_fn") && d.text.contains("Считает альфу"))
            .expect("fn alpha_fn отдельным текстом");
        assert!(afn.id.starts_with("src/alpha_mod.py#L"), "{}", afn.id);
        assert_eq!(afn.meta, "src/alpha_mod.py");
        assert!(afn.text.starts_with("src/alpha_mod.py#L"));
        assert!(units.iter().any(|d| d.text.contains("class BetaCls")));
        // модуль — отдельный текст #mod
        let md = units
            .iter()
            .find(|d| d.id == "src/alpha_mod.py#mod")
            .expect("модульный текст #mod");
        assert!(
            md.text.contains("module") && md.text.contains("Модуль альфы"),
            "{}",
            md.text
        );
        // md без AST: путь + голова, id = путь
        let rm = units
            .iter()
            .find(|d| d.id == "README.md")
            .expect("md в корпусе");
        assert_eq!(rm.meta, "README.md");
        assert!(rm.text.contains("Титул"), "{}", rm.text);
        // units-тексты в сумме короче склеенных сигнатурных (нет окна):
        // большой файл — сигнатурный док разбивается на окна, units нет
        let mut big = String::from("\"\"\"Большой модуль.\"\"\"\n");
        for i in 0..40 {
            big.push_str(&format!(
                "def gen_{i}(arg_a, arg_b, arg_c):\n    \"\"\"Генератор №{i}: \
                 делает свою единицу работы над потоком.\"\"\"\n    \
                 return arg_a + arg_b + arg_c\n\n"
            ));
        }
        std::fs::write(dir.join("src/big_mod.py"), &big).unwrap();
        let units2 = Daemon::corpus_docs_mode(&dir, CorpusMode::Units, 0, &[]);
        let sigdoc = Daemon::signature_doc("src/big_mod.py", &big, "py");
        let sig_windows =
            crate::embed_index::chunk_plan(sigdoc.chars().count(), sigdoc.len() as u64).len();
        assert!(
            sig_windows > 1,
            "сигнатурный док требует окна ({})",
            sig_windows
        );
        let big_units: Vec<&TextDoc> = units2
            .iter()
            .filter(|d| d.id.starts_with("src/big_mod.py"))
            .collect();
        assert_eq!(big_units.len(), 41, "40 fn + 1 модуль");
        assert!(
            big_units
                .iter()
                .all(|d| d.text.chars().count() <= crate::embed_index::CHUNK_CHARS)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Units: длинный docstring/сигнатура обрезаются — текст остаётся
    /// ≤ ~700 символов (плюс префикс), содержимое не теряет начало.
    #[test]
    fn units_clips_long_bodies_to_single_chunk() {
        let dir = std::env::temp_dir().join(format!(
            "dcm2-clip-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let long_doc = "Слово ".repeat(200); // 1200 символов
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("src/long_mod.py"),
            format!(
                "\"\"\"Длинный модуль {}.\n\"\"\"\n\
             def wide_fn(alpha, beta, gamma, delta, epsilon, zeta, eta,\n\
             theta, iota, kappa, lambda_, mu, nu, xi, omicron):\n    \
             \"\"\"{}\"\"\"\n    pass\n",
                "и".repeat(500),
                long_doc
            ),
        )
        .unwrap();
        let units = Daemon::corpus_docs_mode(&dir, CorpusMode::Units, 0, &[]);
        assert!(
            units.len() >= 2,
            "модуль + fn: {:?}",
            units.iter().map(|d| d.id.clone()).collect::<Vec<_>>()
        );
        for d in &units {
            let chars = d.text.chars().count();
            assert!(chars <= 750, "{}: {} симв > 750", d.id, chars);
            let plan = crate::embed_index::chunk_plan(chars, d.text.len() as u64);
            assert_eq!(plan.len(), 1, "{}: {} окна", d.id, plan.len());
        }
        let fn_doc = units
            .iter()
            .find(|d| d.id.starts_with("src/long_mod.py#L"))
            .expect("fn-текст");
        assert!(fn_doc.text.contains("def wide_fn"), "{}", fn_doc.text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Default (Full, без exclude) бит-в-бит legacy corpus_docs;
    /// exclude убирает поддерево, остальное сохраняет.
    #[test]
    fn default_full_bit_in_bit_and_exclude() {
        let dir = std::env::temp_dir().join(format!(
            "dcm2-ex-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        mk_project(&dir);
        mk_docs_project(&dir);
        let legacy = Daemon::corpus_docs(&dir);
        let def = Daemon::corpus_docs_mode(&dir, CorpusMode::Full, 0, &[]);
        assert_eq!(legacy.len(), def.len());
        for (a, b) in legacy.iter().zip(def.iter()) {
            assert_eq!(a.id, b.id);
            assert_eq!(a.text, b.text, "бит-в-бит: {}", a.id);
        }
        let ex = Daemon::corpus_docs_mode(&dir, CorpusMode::Full, 0, &["src/alpha".to_string()]);
        assert!(!ex.iter().any(|d| d.id.starts_with("src/alpha")));
        assert!(
            ex.iter().any(|d| d.id == "src/beta_mod.py"),
            "остальные файлы на месте"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Живой /build: corpus=signatures строится и кэшируется; default
    /// отвечает corpus_mode=full; неизвестный режим — 400 с подсказкой.
    #[tokio::test]
    async fn build_corpus_modes_and_cache() {
        let dir = std::env::temp_dir().join(format!(
            "dcm2-live-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        mk_docs_project(&dir);
        let addr = spawn_test_daemon(fixture_daemon()).await.unwrap();
        let body = json!({"root": dir, "corpus": "signatures"}).to_string();
        let (code, v1) = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            http_json(addr, "POST", "/build", &body),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(code, 200, "{v1}");
        assert_eq!(v1["texts"]["corpus_mode"], "signatures");
        assert!(v1["texts"]["chunks"].as_u64().unwrap() >= 1);
        assert_eq!(v1["texts"]["corpus_from_cache"], false);
        // повторный — из кэша (ключ с режимом)
        let (_, v2) = http_json(addr, "POST", "/build", &body).await.unwrap();
        assert_eq!(v2["texts"]["corpus_from_cache"], true, "{v2}");
        // другой режим → другой ключ → честная пересборка
        let (_, v3) = http_json(
            addr,
            "POST",
            "/build",
            &json!({"root": dir, "corpus": "docstrings"}).to_string(),
        )
        .await
        .unwrap();
        assert_eq!(v3["texts"]["corpus_mode"], "docstrings");
        assert_eq!(v3["texts"]["corpus_from_cache"], false, "{v3}");
        // units: свой ключ кэша (≠ signatures) → честная сборка, потом
        // повторный /build того же режима — из кэша
        let ubody = json!({"root": dir, "corpus": "units"}).to_string();
        let (_, u1) = http_json(addr, "POST", "/build", &ubody).await.unwrap();
        assert_eq!(u1["texts"]["corpus_mode"], "units", "{u1}");
        assert_eq!(u1["texts"]["corpus_from_cache"], false, "{u1}");
        assert!(u1["texts"]["texts"].as_u64().unwrap() >= 3, "{u1}");
        let (_, u2) = http_json(addr, "POST", "/build", &ubody).await.unwrap();
        assert_eq!(u2["texts"]["corpus_from_cache"], true, "{u2}");
        // default — full, бит-в-бит поле corpus_mode
        let (_, v4) = http_json(addr, "POST", "/build", &json!({"root": dir}).to_string())
            .await
            .unwrap();
        assert_eq!(v4["texts"]["corpus_mode"], "full");
        // неизвестный режим — 400 с перечислением
        let (code, v5) = http_json(
            addr,
            "POST",
            "/build",
            &json!({"root": dir, "corpus": "nope"}).to_string(),
        )
        .await
        .unwrap();
        assert_eq!(code, 400);
        assert!(v5["error"].as_str().unwrap().contains("full|signatures"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ── namespaces (многорепозиторийность)

    /// Два корня → /build {roots} → запрос находит в ОБОИХ, у каждого
    /// хита namespace его репозитория, id-префикс "ns:rel" сквозной.
    /// Изоляция: запрос с "ns" возвращает только свой namespace;
    /// неизвестный ns — честный 400.
    #[tokio::test]
    async fn multi_repo_two_roots() {
        let ra = tmp("daemon-mr-a");
        let rb = tmp("daemon-mr-b");
        mk_project(&ra);
        std::fs::create_dir_all(rb.join("lib")).unwrap();
        std::fs::write(
            rb.join("lib/unique_lm.py"),
            "def ship_cargo(qty):\n    return qty\n",
        )
        .unwrap();
        std::fs::write(rb.join("lib/plain.py"), "def quiet_fn(x):\n    return x\n").unwrap();
        // третий файл (иначе idf=0 на крошечном корпусе: термин в 1 из
        // 2 чанков даёт ln(1)=0 — ловушка BM25, см. mk_project)
        std::fs::write(
            rb.join("lib/filler.py"),
            "def filler_fn(x):\n    return x\n",
        )
        .unwrap();
        let addr = spawn_test_daemon(fixture_daemon()).await.unwrap();
        let body = json!({"roots": [
            {"name": "tools", "root": ra},
            {"name": "beta-lib", "root": rb},
        ]})
        .to_string();
        let (code, v) = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            http_json(addr, "POST", "/build", &body),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(code, 200, "{v}");
        let names: Vec<&str> = v["namespaces"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["tools", "beta-lib"], "{v}");
        // /health перечисляет namespaces, root — первый
        let (_, h) = http_json(addr, "GET", "/health", "").await.unwrap();
        assert_eq!(h["root"], ra.display().to_string(), "{h}");
        assert_eq!(h["namespaces"].as_array().unwrap().len(), 2);

        // точный токен из tools
        let q = json!({"query": "deliver_payment", "k": 5}).to_string();
        let (_, v) = http_json(addr, "POST", "/text_index", &q).await.unwrap();
        assert_eq!(v["hits"][0]["id"], "tools:src/beta_mod.py", "{v}");
        assert_eq!(v["hits"][0]["namespace"], "tools");

        // точный токен из beta-lib — namespace второй репы
        let q2 = json!({"query": "ship_cargo", "k": 5}).to_string();
        let (_, v2) = http_json(addr, "POST", "/text_index", &q2).await.unwrap();
        assert!(v2["count"].as_u64().unwrap() >= 1, "{v2}");
        assert_eq!(v2["hits"][0]["id"], "beta-lib:lib/unique_lm.py", "{v2}");
        assert_eq!(v2["hits"][0]["namespace"], "beta-lib");

        // hybrid тоже даёт namespace (и видит обе репы по смыслу)
        let (_, v3) = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            http_json(addr, "POST", "/query_hybrid", &q2),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(v3["hits"][0]["namespace"], "beta-lib", "{v3}");
        let nss: Vec<&str> = v3["hits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["namespace"].as_str().unwrap())
            .collect();
        assert!(nss.contains(&"tools"), "{v3}");

        // изоляция: запрос с ns="tools" не возвращает находок из beta-lib
        let (_, vp) = http_json(
            addr,
            "POST",
            "/text_index",
            &json!({"query": "ship_cargo", "k": 5, "ns": "tools"}).to_string(),
        )
        .await
        .unwrap();
        assert!(
            vp["hits"]
                .as_array()
                .unwrap()
                .iter()
                .all(|h| h["namespace"] == "tools"),
            "{vp}"
        );
        let (_, vf) = http_json(
            addr,
            "POST",
            "/text_index",
            &json!({"query": "deliver_payment", "k": 5, "ns": "beta-lib"}).to_string(),
        )
        .await
        .unwrap();
        assert!(
            vf["hits"]
                .as_array()
                .unwrap()
                .iter()
                .all(|h| h["namespace"] == "beta-lib"),
            "{vf}"
        );
        // неизвестный ns — честный 400 с перечнем
        let (code, ve) = http_json(
            addr,
            "POST",
            "/text_index",
            &json!({"query": "x", "ns": "нет-такой"}).to_string(),
        )
        .await
        .unwrap();
        assert_eq!(code, 400, "{ve}");
        assert!(
            ve["error"].as_str().unwrap().contains("no namespace"),
            "{ve}"
        );
        let _ = std::fs::remove_dir_all(&ra);
        let _ = std::fs::remove_dir_all(&rb);
    }

    /// watch: /watch → правка/добавление/удаление файла →
    /// /health показывает rebuilds>0 в пределах ~8 c; добавленный файл
    /// находится, правленый — по новой строке units, удалённый исчезает
    /// из индекса и графа; дельта персистентна (второй /build — из кэша).
    #[tokio::test]
    async fn watch_updates_graph_and_index() {
        let dir = tmp("daemon-w");
        mk_project(&dir);
        let addr = spawn_test_daemon(fixture_daemon()).await.unwrap();
        let (code, _) = http_json(addr, "POST", "/build", &json!({"root": dir}).to_string())
            .await
            .unwrap();
        assert_eq!(code, 200);
        let (code, v) = http_json(addr, "POST", "/watch", &json!({"root": dir}).to_string())
            .await
            .unwrap();
        assert_eq!(code, 200, "{v}");
        assert_eq!(v["watch"]["active"], true, "{v}");
        assert_eq!(v["watch"]["root"], dir.display().to_string(), "{v}");

        // правка: новый файл с уникальным токеном
        std::thread::sleep(std::time::Duration::from_millis(300));
        std::fs::write(
            dir.join("src/watched_mod.py"),
            "def orchard_belt(x):\n    return x\n",
        )
        .unwrap();

        // ждём инкремент ≤ 8 c (слот корня в /health.watch.slots)
        let mut rebuilt = false;
        let dl = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while std::time::Instant::now() < dl {
            let (_, h) = http_json(addr, "GET", "/health", "").await.unwrap();
            if h["watch"]["slots"]
                .as_array()
                .map(|a| a.iter().any(|s| s["rebuilds"].as_u64().unwrap_or(0) > 0))
                .unwrap_or(false)
            {
                rebuilt = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        assert!(rebuilt, "watch не вызвал инкремент за 8 c");

        // новый файл в индексе (дельта)
        let q = json!({"query": "orchard_belt", "k": 5}).to_string();
        let (code, v) = http_json(addr, "POST", "/text_index", &q).await.unwrap();
        assert_eq!(code, 200, "{v}");
        assert_eq!(v["hits"][0]["id"], "src/watched_mod.py", "{v}");

        // удаление: файл исчезает из индекса И графа
        let (_, h1) = http_json(addr, "GET", "/health", "").await.unwrap();
        let nodes_before = h1["graph"]["nodes"].as_u64().unwrap();
        std::fs::remove_file(dir.join("src/watched_mod.py")).unwrap();
        let mut gone = false;
        let dl = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while std::time::Instant::now() < dl {
            let (_, h) = http_json(addr, "GET", "/health", "").await.unwrap();
            if h["graph"]["nodes"].as_u64().unwrap() < nodes_before {
                gone = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        assert!(gone, "удалённый файл не исчез из графа за 8 c");
        let (_, v) = http_json(addr, "POST", "/text_index", &q).await.unwrap();
        assert!(
            v["hits"]
                .as_array()
                .unwrap()
                .iter()
                .all(|h| h["id"] != "src/watched_mod.py"),
            "удалённый файл остался в индексе: {v}"
        );

        // персистентность дельты: второй /build того же корня
        // загружает кэш по ключу СВЕЖЕГО корпуса — дельта пережила бы
        // рестарт (новый демон, тот же корень)
        let addr2 = spawn_test_daemon(fixture_daemon()).await.unwrap();
        let (_, v2) = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            http_json(addr2, "POST", "/build", &json!({"root": dir}).to_string()),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            v2["texts"]["corpus_from_cache"], true,
            "дельта не пережила рестарт: {v2}"
        );

        // stop → watch.active=false
        let (code, v) = http_json(addr, "POST", "/watch", &json!({"stop": true}).to_string())
            .await
            .unwrap();
        assert_eq!(code, 200, "{v}");
        assert_eq!(v["watch"]["active"], false);
        let (_, h) = http_json(addr, "GET", "/health", "").await.unwrap();
        assert_eq!(h["watch"], Value::Null);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Watch-инкремент в режиме units — правленый файл
    /// находится по НОВОЙ строке (id {rel}#L{строка}), старые строки
    /// этого файла уходят; файлы без правки не тронуты.
    #[tokio::test]
    async fn watch_units_mode_finds_new_line() {
        let dir = tmp("daemon-w-units");
        mk_docs_project(&dir);
        let addr = spawn_test_daemon(fixture_daemon()).await.unwrap();
        let (code, _) = http_json(
            addr,
            "POST",
            "/build",
            &json!({"root": dir, "corpus": "units"}).to_string(),
        )
        .await
        .unwrap();
        assert_eq!(code, 200);
        let (_, h) = http_json(addr, "GET", "/health", "").await.unwrap();
        assert_eq!(h["namespaces"][0]["name"], "default");
        let (code, v) = http_json(addr, "POST", "/watch", &json!({"root": dir}).to_string())
            .await
            .unwrap();
        assert_eq!(code, 200, "{v}");

        // правка: в beta_mod.py добавляем функцию с уникальным токеном
        std::thread::sleep(std::time::Duration::from_millis(300));
        let path = dir.join("src/beta_mod.py");
        std::fs::write(
            &path,
            concat!(
                "\"\"\"Модуль беты: платежи и гамма.\"\"\"\n",
                "from alpha_mod import alpha_fn\n\n",
                "def gamma_fn(x):\n    return x\n\n",
                "def deliver_payment(user):\n    return 'ok'\n\n",
                "def quill_barrow(rate):\n    return rate * 2\n"
            ),
        )
        .unwrap();
        let line = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .position(|l| l.contains("def quill_barrow"))
            .expect("строка def quill_barrow")
            + 1; // 1-based
        let new_id = format!("src/beta_mod.py#L{line}");

        // ждём инкремент ≤ 8 c
        let dl = std::time::Instant::now() + std::time::Duration::from_secs(8);
        let mut found = false;
        while std::time::Instant::now() < dl {
            let (code, v) = http_json(
                addr,
                "POST",
                "/text_index",
                &json!({"query": "quill_barrow", "k": 5}).to_string(),
            )
            .await
            .unwrap();
            if code == 200
                && v["hits"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|h| h["id"] == new_id)
            {
                found = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        assert!(found, "units-инкремент не нашёл новую строку {new_id}");

        // дельта пересобрала ПРАВЛЕНЫЙ файл целиком: deliver_payment
        // отвечает своей фактической строке в правленом файле
        let pay_line = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .position(|l| l.contains("def deliver_payment"))
            .unwrap()
            + 1;
        let (code, v) = http_json(
            addr,
            "POST",
            "/text_index",
            &json!({"query": "deliver_payment", "k": 10}).to_string(),
        )
        .await
        .unwrap();
        assert_eq!(code, 200);
        assert!(
            v["hits"]
                .as_array()
                .unwrap()
                .iter()
                .any(|h| h["id"] == format!("src/beta_mod.py#L{pay_line}")),
            "deliver_payment не на фактической строке: {v}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

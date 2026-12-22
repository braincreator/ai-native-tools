//! warpbuild — Rust-билдер графа репозитория: файлы → символы → рёбра →
//! сообщества → networkx node-link JSON, совместимый с [`crate::warpsearch`].
//!
//! Параллельный обход (rayon), лёгкая regex-эвристика символов,
//! union-find сообществ. Результат: автономная цепочка
//! «проект → граф → 1-2мс поиск» без python-зависимости.
//!
//! ГРАФ ЗАВИСИТ ОТ ФИЧИ `ast`. Без неё символы даёт построчная
//! keyword-эвристика — она может выдать ложный символ со строки внутри
//! строкового литерала или докомментария. С ней символы — имена
//! tree-sitter-чанков ([`crate::astchunks`]). Один и тот же вход даёт
//! РАЗНЫЙ граф: кому нужны точные символы — включает `ast`.
//!
//! Узлы: file-node (label=имя файла) + symbol-node (def/class/fn/func/
//! struct/interface/type/const...); norm_label = нижний регистр.
//! Рёбра: символ↔свой файл, символ↔символ в файле (кап 16), import-рёбра
//! файл↔файл (from X import / import X / use X / require / #include,
//! резолв по стему). Сообщества: union-find компоненты связности.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rayon::prelude::*;
use serde::Serialize;

use crate::error::{Error, Result};

#[derive(Serialize)]
struct NodeOut {
    id: String,
    label: String,
    file_type: &'static str,
    source_file: String,
    source_location: &'static str,
    community: i64,
    norm_label: String,
}

#[derive(Serialize)]
struct LinkOut {
    source: String,
    target: String,
}

#[derive(Serialize)]
struct GraphOut {
    directed: bool,
    multigraph: bool,
    nodes: Vec<NodeOut>,
    links: Vec<LinkOut>,
}

const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "__pycache__",
    ".venv",
    "venv",
    "graph-out",
    "dist",
    "build",
    ".mypy_cache",
    ".pytest_cache",
    "data",
    "cache",
];
const EXTS: &[&str] = &[
    "py", "js", "ts", "tsx", "jsx", "rs", "go", "java", "kt", "c", "h", "cpp", "hpp", "cs", "rb",
    "php", "sh", "md",
];
const MAX_FILE_BYTES: u64 = 1_000_000;
/// символ↔символ одного файла: кап соседей (файл-гигант не раздувает граф)
// кап не настраивается из кода; тесты его не задействуют
#[allow(dead_code)]
const SAME_FILE_CAP: usize = 16;

#[derive(Debug, Clone, Serialize)]
pub struct BuildOut {
    pub nodes: usize,
    pub edges: usize,
    pub files: usize,
    pub skipped: usize,
    pub ms: u64,
    /// файлов взято из пофайлового кэша без перекачки
    #[serde(default)]
    pub cached_files: usize,
    /// файлов перекачано заново (изменились mtime/размер)
    #[serde(default)]
    pub rebuilt_files: usize,
    /// чистое время сборки графа без HTTP-обвязки (демо-тайминги)
    #[serde(default)]
    pub graph_ms: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct ChunkLite {
    kind: String,
    name: String,
    /// sha256 тела чанка (ключ будущей по-чанковой инкрементальности)
    sha: String,
    /// строка начала (1-based)
    line: usize,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct FileExtract {
    rel: String,
    stem: String,
    ext: String,
    dir: String,
    symbols: Vec<String>,
    imports: Vec<String>,
    /// файл прочитан lossy (не-UTF-8 байты заменены) — считается в meta
    lossy: bool,
    /// AST-чанки py/rs (tree-sitter); у старого кэша — пусто
    /// (serde default), но ключ кэша тот же (путь+mtime+размер), поэтому
    /// при первом rebuild после апгрейда файлы перекачаются сами.
    #[serde(default)]
    chunks: Vec<ChunkLite>,
}

/// FNV-1a по rel-пути: короткий детерминированный суффикс id.
/// Нужен, потому что slug() склеивает `a/b.py` и `a_b.py` в один id
/// (в замеренной фикстуре 96 файлов схлопывались в 80 узлов).
fn rel_hash(s: &str) -> u32 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (h ^ (h >> 32)) as u32
}

/// Публичный slug (для golden-фикстуры: id файл-узлов графа).
pub fn golden_slug(s: &str) -> String {
    slug(s)
}

/// Публичная эвристика символов (для bench-сравнения с AST).
pub fn extract_symbols_public(text: &str) -> Vec<String> {
    extract_symbols(text)
}

fn slug(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_us = false;
    for ch in s.chars() {
        let ok = ch.is_ascii_alphanumeric();
        if ok {
            out.push(ch.to_ascii_lowercase());
            prev_us = false;
        } else if !prev_us {
            out.push('_');
            prev_us = true;
        }
    }
    out.trim_matches('_').to_string()
}

/// Модификаторы перед ключевым словом. Снимаются в цикле в любом порядке:
/// `pub async fn`, `pub(crate) unsafe fn`, `export default class`.
const MODIFIERS: &[&str] = &[
    "pub(crate) ",
    "pub(super) ",
    "pub(in ",
    "pub ",
    "export default ",
    "export ",
    "public ",
    "private ",
    "protected ",
    "static ",
    "final ",
    "abstract ",
    "async ",
    "unsafe ",
    "extern ",
    "readonly ",
    "override ",
];

fn extract_symbols(text: &str) -> Vec<String> {
    // line-based эвристика code-режима: определение сущности
    // в начале строки (перед именем — только модификаторы).
    // `let`/`var` убраны: локальные переменные — не символы (в исходном
    // они давали 44.6% «символов», топ-ярлык `mut` ×29).
    let starts = [
        "def ",
        "class ",
        "fn ",
        "func ",
        "function ",
        "struct ",
        "enum ",
        "trait ",
        "interface ",
        "type ",
        "mod ",
        "impl ",
        "const ",
        "macro_rules! ",
    ];
    let mut out = Vec::new();
    for line in text.lines().take(20000) {
        let t = line.trim_start();
        let mut rest: &str = t;
        // `const fn name` — функция, а не константа: оставляем `fn `.
        if rest.starts_with("const fn ") {
            rest = &rest[6..];
        }
        loop {
            let mut stripped = false;
            for m in MODIFIERS {
                if let Some(r) = rest.strip_prefix(m) {
                    rest = r.trim_start();
                    stripped = true;
                    break;
                }
            }
            if !stripped {
                break;
            }
        }
        let mut hit: Option<&str> = None;
        for s in starts {
            if let Some(tail) = rest.strip_prefix(s) {
                hit = Some(tail);
                break;
            }
        }
        let Some(tail) = hit else { continue };
        let name: String = tail
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        // unwrap: len >= 2 гарантирует непустой итератор — next() не None
        if name.len() >= 2 && !name.chars().next().unwrap().is_ascii_digit() {
            out.push(name);
        }
        if out.len() >= 512 {
            break; // файл-гигант — кап
        }
    }
    out
}

fn extract_imports(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines().take(20000) {
        let t = line.trim();
        let target = if let Some(r) = t.strip_prefix("from ") {
            r.split_whitespace().next().unwrap_or("")
        } else if let Some(r) = t.strip_prefix("import ") {
            r.split([' ', ',']).next().unwrap_or("")
        } else if let Some(r) = t.strip_prefix("use ") {
            r.split(|c: char| !c.is_ascii_alphanumeric() && c != ':')
                .next()
                .unwrap_or("")
        } else if t.starts_with("require(") || t.starts_with("#include") {
            t
        } else {
            continue;
        };
        let stem = target.rsplit(['/', '\\', ':']).next().unwrap_or(target);
        let stem = stem.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_');
        if stem.len() >= 2 {
            out.push(stem.to_ascii_lowercase());
        }
        if out.len() >= 128 {
            break;
        }
    }
    out
}

/// Список код-файлов корня (те же фильтры, что у build_graph) —
/// переиспользуется демоном для текст-корпуса.
pub fn list_code_files(root: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

fn walk(root: &Path, out: &mut Vec<std::path::PathBuf>) {
    let mut seen: HashSet<std::path::PathBuf> = HashSet::new();
    if let Ok(real) = std::fs::canonicalize(root) {
        seen.insert(real);
    }
    walk_inner(root, out, &mut seen);
}

fn walk_inner(
    root: &Path,
    out: &mut Vec<std::path::PathBuf>,
    seen: &mut HashSet<std::path::PathBuf>,
) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) && !name.starts_with('.') {
                // symlink-каталог обходим один раз: иначе `loop → root`
                // даёт бесконечный цикл и дубли символов
                let real = std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
                if !seen.insert(real) {
                    continue;
                }
                walk_inner(&p, out, seen);
            }
        } else if let Some(ext) = p.extension().map(|e| e.to_string_lossy().to_string())
            && EXTS.contains(&ext.as_str())
            && entry
                .metadata()
                .map(|m| m.len() <= MAX_FILE_BYTES)
                .unwrap_or(false)
        {
            out.push(p);
        }
        if out.len() >= 200_000 {
            return; // кап на маразм-репо
        }
    }
}

struct Graph {
    ids: Vec<String>,
    labels: Vec<String>,
    files: Vec<String>,
    kinds: Vec<String>,
    /// index в ids для id-дедупа
    by_id: HashMap<String, u32>,
    edges: Vec<(u32, u32)>,
}

impl Graph {
    fn node(&mut self, id: String, label: String, file: String, kind: &str) -> u32 {
        if let Some(&i) = self.by_id.get(&id) {
            return i;
        }
        let i = self.ids.len() as u32;
        self.by_id.insert(id.clone(), i);
        self.ids.push(id);
        self.labels.push(label);
        self.files.push(file);
        self.kinds.push(kind.to_string());
        i
    }
}

/// ── Пофайловый инкрементальный кэш ────────────────────────────
/// Аналог content_cache захода 1: ключ = sha256(rel-путь + mtime-наносы +
/// размер). Пересчитываются только изменившиеся файлы; записи удалённых
/// файлов вычищаются при сохранении.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct GraphFileCache {
    files: std::collections::BTreeMap<String, (String, FileExtract)>,
}

/// Инвалидация: путь+mtime+размер. None — файл не статится (гонка с rm):
/// экстракция без кэша.
fn stat_key(rel: &str, p: &Path) -> Option<String> {
    let md = std::fs::metadata(p).ok()?;
    let nanos = md
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some(crate::sha256_hex(
        format!("{rel}|{nanos}|{}", md.len()).as_bytes(),
    ))
}

fn extract_file(_root: &Path, p: &Path, rel: String) -> FileExtract {
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let ext = p
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let dir = rel
        .rsplit_once('/')
        .map(|(d, _)| d.to_string())
        .unwrap_or_default();
    // не-UTF-8 файл раньше молча становился пустым (unwrap_or_default);
    // теперь читаем lossy и считаем такие файлы в meta.skipped
    let bytes = std::fs::read(p).unwrap_or_default();
    let (text, lossy) = match String::from_utf8(bytes) {
        Ok(t) => (t, false),
        Err(e) => (String::from_utf8_lossy(e.as_bytes()).to_string(), true),
    };
    // для языков реестра — tree-sitter AST-чанки
    // (вложенные def/методы, сигнатуры, docstring, ша-ключи);
    // граф-символы = имена чанков (без impl-узлов). Fallback на
    // эвристику: язык вне реестра / парсер ничего не собрал.
    // AST-путь — под feature `ast` (tree-sitter); без неё сборка сразу
    // идёт эвристикой (тот же fallback, что при пустом выводе парсера).
    #[cfg(feature = "ast")]
    let (chunks, symbols) = if crate::astchunks::lang_for_ext(&ext).is_some() {
        let ch: Vec<crate::astchunks::AstChunk> = crate::astchunks::extract_chunks(&text, &ext);
        if ch.is_empty() {
            (vec![], extract_symbols(&text))
        } else {
            let syms: Vec<String> = ch
                .iter()
                .filter(|c| c.kind != "impl")
                .map(|c| c.name.clone())
                .take(512)
                .collect();
            let lite: Vec<ChunkLite> = ch
                .into_iter()
                .map(|c| ChunkLite {
                    kind: c.kind.to_string(),
                    name: c.name,
                    sha: c.sha,
                    line: c.start_line,
                })
                .collect();
            (lite, syms)
        }
    } else {
        (vec![], extract_symbols(&text))
    };
    #[cfg(not(feature = "ast"))]
    let (chunks, symbols) = (vec![], extract_symbols(&text));
    FileExtract {
        rel,
        stem,
        ext,
        dir,
        symbols,
        imports: extract_imports(&text),
        lossy,
        chunks,
    }
}

fn save_cache(cache_path: &Path, cache: &GraphFileCache) -> Result<()> {
    if let Some(dir) = cache_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| Error::io(format!("cache dir: {e}")))?;
    }
    let b = serde_json::to_vec(cache).map_err(|e| Error::tool(format!("cache ser: {e}")))?;
    let tmp = cache_path.with_extension("tmp");
    std::fs::write(&tmp, &b).map_err(|e| Error::io(format!("cache write: {e}")))?;
    std::fs::rename(&tmp, cache_path).map_err(|e| Error::io(format!("cache rename: {e}")))
}

/// Собрать граф → node-link JSON (строка) + метрики.
///
/// Граф зависит от фичи `ast` (см. module docs): без неё символы —
/// построчная keyword-эвристика (возможен ложный символ со строки внутри
/// строкового литерала или докомментария), с ней — имена
/// tree-sitter-чанков. Тот же вход даёт другой граф: нужны точные
/// символы — включайте `ast`.
pub fn build_graph(root: &Path) -> Result<(String, BuildOut)> {
    build_graph_with_cache(root, None)
}

/// То же с пофайловым кэшем: при наличии cache_path экстракция
/// каждого файла кэшируется по sha256(путь+mtime+размер), при rebuild
/// перекачиваются только изменённые/новые файлы.
///
/// Граф — тот же, что у [`build_graph`]: зависит от фичи `ast`.
pub fn build_graph_with_cache(
    root: &Path,
    cache_path: Option<&Path>,
) -> Result<(String, BuildOut)> {
    let t0 = std::time::Instant::now();
    if !root.is_dir() {
        return Err(Error::graph(format!("not a directory: {}", root.display())));
    }
    let mut paths = Vec::new();
    walk(root, &mut paths);
    let n_files = paths.len();

    let mut cache: GraphFileCache = cache_path
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();

    // параллельная экстракция: (rel, stat-key, extract, взят_из_кэша)
    let mut rows: Vec<(String, String, FileExtract, bool)> = paths
        .into_par_iter()
        .map(|p| {
            let rel = p
                .strip_prefix(root)
                .map(|r| r.to_string_lossy().to_string())
                .unwrap_or_else(|_| p.to_string_lossy().to_string());
            let key = stat_key(&rel, &p);
            if let (Some(k), Some((ck, ex))) = (key.as_ref(), cache.files.get(&rel))
                && k == ck
            {
                return (rel, k.clone(), ex.clone(), true);
            }
            let ex = extract_file(root, &p, rel.clone());
            let k = key.unwrap_or_else(|| crate::sha256_hex(rel.as_bytes()));
            (rel, k, ex, false)
        })
        .collect();
    // свежие экстракты обновляют кэш (изменённые/новые файлы)
    for (rel, key, ex, hit) in &rows {
        if !*hit {
            cache.files.insert(rel.clone(), (key.clone(), ex.clone()));
        }
    }
    // детерминизм сборки: walk-порядок (readdir) может меняться между
    // запусками — сортируем по rel, тогда full и инкрементальная сборки
    // дают побитно одинаковый граф (roundtrip-тест кэша)
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let cached_files = rows.iter().filter(|(.., hit)| *hit).count();
    // вычистить записи удалённых файлов
    let live: HashSet<&str> = rows.iter().map(|(r, ..)| r.as_str()).collect();
    cache.files.retain(|k, _| live.contains(k.as_str()));
    if let Some(cp) = cache_path {
        save_cache(cp, &cache)?;
    }
    let extracts: Vec<FileExtract> = rows.into_iter().map(|(.., ex, _)| ex).collect();
    let rebuilt_files = extracts.len() - cached_files;

    let mut g = Graph {
        ids: Vec::new(),
        labels: Vec::new(),
        files: Vec::new(),
        kinds: Vec::new(),
        by_id: HashMap::new(),
        edges: Vec::new(),
    };
    let mut file_idx: Vec<u32> = Vec::with_capacity(extracts.len());
    let mut file_nodes: HashMap<String, u32> = HashMap::new();
    let mut stems: HashMap<String, Vec<u32>> = HashMap::new();

    let mut file_ids: Vec<String> = Vec::with_capacity(extracts.len());
    for fx in &extracts {
        // хэш rel-пути в id: slug склеивает `a/b.py` и `a_b.py` в один узел
        let fid = format!("file_{}_{:08x}", slug(&fx.rel), rel_hash(&fx.rel));
        let label = fx.rel.rsplit('/').next().unwrap_or(&fx.rel).to_string();
        let fi = g.node(fid.clone(), label, fx.rel.clone(), "file");
        file_ids.push(fid);
        file_idx.push(fi);
        file_nodes.insert(fx.rel.clone(), fi);
        stems.entry(fx.stem.clone()).or_default().push(fi);
    }
    for (k, fx) in extracts.iter().enumerate() {
        let fi = file_idx[k];
        let mut sym_idx = Vec::with_capacity(fx.symbols.len());
        for name in &fx.symbols {
            let id = format!("{}::{}", file_ids[k], slug(name));
            let si = g.node(id, name.clone(), fx.rel.clone(), "symbol");
            sym_idx.push(si);
            g.edges.push((si, fi)); // символ ↔ файл
        }
        // символ ↔ символ одного файла (цепочка — без O(n²))
        for w in sym_idx.windows(2) {
            g.edges.push((w[0], w[1]));
        }
    }
    // import-рёбра файл↔файл: резолв от каталога источника, а не по
    // первому попавшемуся стему (иначе 61% рёбер вели в чужой top-level)
    let top = |d: &str| d.split('/').next().unwrap_or("").to_string();
    for (k, fx) in extracts.iter().enumerate() {
        let fi = file_idx[k];
        for stem in &fx.imports {
            if stem == &fx.stem {
                continue;
            }
            let Some(targets) = stems.get(stem) else {
                continue;
            };
            let mut cand: Vec<u32> = targets
                .iter()
                .copied()
                .filter(|&t| t != fi && extracts[t as usize].ext == fx.ext)
                .collect();
            cand.sort_by_key(|&t| {
                let tx = &extracts[t as usize];
                (
                    tx.dir != fx.dir,
                    top(&tx.dir) != top(&fx.dir),
                    tx.rel.clone(),
                )
            });
            for t in cand.into_iter().take(4) {
                g.edges.push((fi, t));
            }
        }
    }

    // петли и дубли ссылок: multigraph=false, значит граф должен быть
    // простым (в замеренном графе было 7049 дублей и 1100 петель)
    g.edges.retain(|&(a, b)| a != b);
    g.edges.sort_unstable();
    g.edges.dedup();

    // union-find сообщества
    let n = g.ids.len() as u32;
    let mut parent: Vec<u32> = (0..n).collect();
    fn find(p: &mut [u32], mut x: u32) -> u32 {
        while p[x as usize] != x {
            p[x as usize] = p[p[x as usize] as usize];
            x = p[x as usize];
        }
        x
    }
    for &(a, b) in &g.edges {
        let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
        if ra != rb {
            parent[rb as usize] = ra;
        }
    }
    // ids нужны для link-ссылок после into_iter узлов — держим Arc-строки
    let g_ids_ref: Vec<std::sync::Arc<String>> = g
        .ids
        .iter()
        .map(|i| std::sync::Arc::new(i.clone()))
        .collect();
    let mut comp_ids: HashMap<u32, i64> = HashMap::new();
    let communities: Vec<i64> = (0..n)
        .map(|i| {
            let r = find(&mut parent, i);
            let next = comp_ids.len() as i64;
            *comp_ids.entry(r).or_insert(next)
        })
        .collect();

    let nodes: Vec<NodeOut> = g
        .ids
        .into_iter()
        .zip(
            g.labels
                .into_iter()
                .zip(g.files.into_iter().zip(communities)),
        )
        .map(|(id, (label, (file, comm)))| {
            let norm_label = label.to_lowercase();
            NodeOut {
                id,
                label,
                file_type: "code",
                source_file: file,
                source_location: "L1",
                community: comm,
                norm_label,
            }
        })
        .collect();
    let links: Vec<LinkOut> = g
        .edges
        .iter()
        .map(|&(a, b)| LinkOut {
            source: g_ids_ref[a as usize].to_string(),
            target: g_ids_ref[b as usize].to_string(),
        })
        .collect();
    let out = BuildOut {
        nodes: nodes.len(),
        edges: links.len(),
        files: n_files,
        skipped: extracts.iter().filter(|f| f.lossy).count(),
        ms: t0.elapsed().as_millis() as u64,
        cached_files,
        rebuilt_files,
        graph_ms: t0.elapsed().as_millis() as u64,
    };
    // рёбра семантически направленные (символ → файл, файл → импорт):
    // directed=true, но без дублей и петель (multigraph=false)
    let graph = GraphOut {
        directed: true,
        multigraph: false,
        nodes,
        links,
    };
    Ok((
        serde_json::to_string(&graph).map_err(|e| Error::tool(format!("serialize: {e}")))?,
        out,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_project(d: &Path) {
        std::fs::create_dir_all(d.join("pkg")).unwrap();
        std::fs::write(
            d.join("pkg/alpha_mod.py"),
            concat!(
                "import beta_mod\n\ndef alpha_fn():\n    pass\n\n",
                "class BetaCls:\n    pass\n"
            ),
        )
        .unwrap();
        std::fs::write(
            d.join("pkg/beta_mod.py"),
            concat!(
                "from alpha_mod import alpha_fn\n\ndef gamma_fn(x):\n",
                "    return x\n"
            ),
        )
        .unwrap();
        std::fs::write(d.join("skip.txt"), "мимо").unwrap();
        std::fs::create_dir_all(d.join("node_modules")).unwrap();
        std::fs::write(d.join("node_modules/junk.js"), "function junk(){}").unwrap();
    }

    #[test]
    fn build_symbols_files_imports_communities() {
        let dir = std::env::temp_dir().join(format!(
            "warpbuild-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        mk_project(&dir);
        let (json_str, meta) = build_graph(&dir).unwrap();
        assert_eq!(meta.files, 2); // junk/skip не вошли
        assert!(meta.nodes >= 5); // 2 файла + ≥3 символа
        let g: serde_json::Value = serde_json::from_str(&json_str).unwrap();
        let ids: Vec<&str> = g["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["id"].as_str().unwrap())
            .collect();
        assert!(ids.iter().any(|i| i.ends_with("alpha_fn")));
        assert!(ids.iter().any(|i| i.ends_with("betacls")));
        assert!(ids.iter().any(|i| i.ends_with("gamma_fn")));
        assert!(ids.iter().any(|i| i.starts_with("file_")));
        // import связал файлы → одно сообщество
        let comms: Vec<i64> = g["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["community"].as_i64().unwrap())
            .collect();
        assert!(comms.iter().all(|c| *c == comms[0]));
        // warpsearch ест результат
        let mut ws = crate::warpsearch::WarpSearch::load(&json_str).unwrap();
        let hits = ws.query("alpha_fn", 2, 20);
        assert!(hits.iter().any(|h| h.id.ends_with("alpha_fn")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_root_errors() {
        assert!(build_graph(Path::new("/нет/такого/пути")).is_err());
    }

    /// Инкрементальная пересборка (изменён 1 файл из 50) даёт
    /// побитно тот же граф, что полная сборка; из кэша взяты 49 файлов.
    #[test]
    fn incremental_roundtrip_one_file() {
        let dir = std::env::temp_dir().join(format!(
            "warpbuild-inc1-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let cache = dir.join(".brain-rt/graph_cache.json");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        for i in 0..49 {
            std::fs::write(
                dir.join(format!("src/m{i}.py")),
                format!("def fn_{i}():\n    pass\n"),
            )
            .unwrap();
        }
        let (_, full_meta) = build_graph(&dir).unwrap();
        assert_eq!(full_meta.files, 49);

        let (j1, m1) = build_graph_with_cache(&dir, Some(&cache)).unwrap();
        assert_eq!(m1.cached_files, 0); // первый прогон — всё заново
        assert_eq!(m1.rebuilt_files, 49);
        // тёплый rebuild без изменений: всё из кэша
        let (j2, m2) = build_graph_with_cache(&dir, Some(&cache)).unwrap();
        assert_eq!(m2.cached_files, 49);
        assert_eq!(m2.rebuilt_files, 0);
        assert_eq!(j1, j2, "тёплый rebuild изменил граф");

        // изменить 1 файл → пересборка только его
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(dir.join("src/m7.py"), "class Renamed:\n    pass\n").unwrap();
        let (j3, m3) = build_graph_with_cache(&dir, Some(&cache)).unwrap();
        assert_eq!(m3.cached_files, 48);
        assert_eq!(m3.rebuilt_files, 1);
        // полная сборка того же дерева обязана совпасть побитно
        let (full2, _) = build_graph(&dir).unwrap();
        assert_eq!(j3, full2, "инкремент != полной сборке");
        assert_ne!(j3, j1, "изменение файла не отразилось");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Изменение 5 файлов из 50 — 45 из кэша; удаление файла
    /// вычищает его узлы и запись кэша.
    #[test]
    fn incremental_five_changed_and_deleted() {
        let dir = std::env::temp_dir().join(format!(
            "warpbuild-inc5-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let cache = dir.join(".brain-rt/graph_cache.json");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        for i in 0..50 {
            std::fs::write(dir.join(format!("src/n{i}.rs")), format!("struct S{i};\n")).unwrap();
        }
        let _ = build_graph_with_cache(&dir, Some(&cache)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        for i in 0..5 {
            std::fs::write(
                dir.join(format!("src/n{i}.rs")),
                format!("enum E{i} {{ A }}\n"),
            )
            .unwrap();
        }
        let (j5, m5) = build_graph_with_cache(&dir, Some(&cache)).unwrap();
        assert_eq!(m5.cached_files, 45);
        assert_eq!(m5.rebuilt_files, 5);
        let (full5, _) = build_graph(&dir).unwrap();
        assert_eq!(j5, full5);

        std::fs::remove_file(dir.join("src/n0.rs")).unwrap();
        let (jd, md) = build_graph_with_cache(&dir, Some(&cache)).unwrap();
        assert_eq!(md.files, 49);
        // оставшиеся 49 файлов не менялись → все из кэша, rebuilt=0
        assert_eq!(md.cached_files, 49);
        assert_eq!(md.rebuilt_files, 0);
        let (fulld, _) = build_graph(&dir).unwrap();
        assert_eq!(jd, fulld, "удаление файла разошлось с полной сборкой");
        let cached: GraphFileCache =
            serde_json::from_str(&std::fs::read_to_string(&cache).unwrap()).unwrap();
        assert!(
            !cached.files.contains_key("src/n0.rs"),
            "мёртвая запись кэша"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

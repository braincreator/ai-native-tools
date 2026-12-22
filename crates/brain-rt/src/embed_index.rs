//! embed_index — семантический индекс графа: CHUNKED DOC-SAMPLING.
//! Эмбедding файла по head-1200 символам НЕ представляет большие файлы
//! (русские комментарии бывают глубже головы), поэтому здесь
//! файл → N перекрывающихся чанков ~512 токенов (окно со страйдом
//! ~128 токенов; в символах: 1600/400 — аппроксимация ~3.1 симв/ток
//! на смешанном RU/коде, токенайзер в Rust не дублируем — честно
//! документируем), каждый чанк embed'ится отдельно, скор файла против
//! запроса = MAX-cos по чанкам (альтернатива top2-mean — режим
//! BRAIN_RT_SEM_AGG=top2, выбор зафиксирован eval-замером).
//!
//! Бюджет индекса: файлы >64 КБ — кап числа чанков (16, равномерно по
//! файлу + первый/последний; потеря покрытия задокументирована в
//! stats.coverage_loss), плюс общий бюджет построения (18 мин на файлы):
//! при промахе остальные файлы ЧЕСТНО пропускаются (stats.skipped_files),
//! substring-режим не затронут. Кеш на диске по ключу <граф-digest>_
//! <sha256 модели> (формат v2), НЕ-gitignored: <root>/.brain-rt/embed_cache
//! (дот-каталог исключён из walk → digest стабилен).
//!
//! Приор точного матча: косинус НИКОГДА не правит путь с substring-сидами.
//! Нет весов → substring-режим бит-в-бит (feature-detect).
//!
//! Формат кеша (детерминированный, little-endian):
//!   "GEI2" | u32 dim | u32 key_len | key |
//!   узлы: u32 N | ids u32×N | files (u32 len + utf8)×N | vecs f32×N×dim |
//!   файлы: u32 F | (u32 len + utf8 | u32 nchunks | vecs f32×nchunks×dim)×F |
//!   статистика: u64 total_chunks | u32 capped_files | u32 skipped_files.

use crate::error::{Error, Result};
use std::collections::HashMap;
use std::path::Path;

use rayon::prelude::*;

use crate::encoder::TextEncoder;
use crate::warpsearch::WarpSearch;

/// Магия формата кеша (версия 2 — чанки; формат v1 не совместим).
const MAGIC: &[u8; 4] = b"GEI2";

/// ─── CHUNKED DOC-SAMPLING ──────────────────────────────────────────────
/// Окно ~512 токенов в символах (gemma ≈3.1 симв/ток на RU/коде).
pub const CHUNK_CHARS: usize = 1600;
/// Страйд ~128 токенов в символах (перекрытие 75%).
pub const STRIDE_CHARS: usize = 400;
/// Большой файл (байт) — активируется кап чанков.
pub const BIG_FILE_BYTES: u64 = 65_536;
/// Кап числа чанков большого файла: равномерно по файлу + первый/последний.
pub const BIG_FILE_CHUNK_CAP: usize = 16;
/// Общий бюджет построения файловой части (сек; C4: индекс ≤20 мин).
pub const FILE_BUILD_BUDGET_SECS: u64 = 1080;
/// Бюджет узловой части: прагматичный пропуск при промахе.
pub const NODE_BUILD_BUDGET_SECS: u64 = 120;

/// План чанков файла: Vec<(start_char, end_char)> по символам.
/// Малый файл — 1 чанк; иначе окна [0, CHUNK), [S, S+CHUNK), … плюс окно,
/// прижатое к хвосту; большой файл (>64 КБ) — равномерная выборка ≤16 окон
/// (первый/последний включены).
pub fn chunk_plan(char_len: usize, byte_len: u64) -> Vec<(usize, usize)> {
    if char_len == 0 {
        return vec![(0, 0)]; // пустой документ
    }
    if char_len <= CHUNK_CHARS {
        return vec![(0, char_len)];
    }
    let mut starts: Vec<usize> = Vec::new();
    let mut s = 0usize;
    while s + CHUNK_CHARS < char_len {
        starts.push(s);
        s += STRIDE_CHARS;
    }
    // финальное окно, прижатое к хвосту (дедуп с последним стартом)
    let tail = char_len - CHUNK_CHARS;
    if starts.last() != Some(&tail) {
        starts.push(tail);
    }
    if byte_len > BIG_FILE_BYTES && starts.len() > BIG_FILE_CHUNK_CAP {
        let cap = BIG_FILE_CHUNK_CAP;
        let mut sel: Vec<usize> = Vec::with_capacity(cap);
        for i in 0..cap {
            // равномерно по индексам; крайние i=0 и i=cap-1 дают
            // точные первый/последний старты
            let idx = (i * (starts.len() - 1)) / (cap - 1);
            if !sel.contains(&idx) {
                sel.push(idx);
            }
        }
        sel.sort_unstable();
        sel.dedup();
        sel.into_iter()
            .map(|i| (starts[i], starts[i] + CHUNK_CHARS))
            .collect()
    } else {
        starts
            .into_iter()
            .map(|s| (s, (s + CHUNK_CHARS).min(char_len)))
            .collect()
    }
}

/// Агрегация чанков файла против запроса.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChunkAgg {
    Max,
    Top2Mean,
}

impl ChunkAgg {
    /// BRAIN_RT_SEM_AGG=top2 → Top2Mean, иначе Max (дефолт).
    pub fn from_env() -> Self {
        if std::env::var("BRAIN_RT_SEM_AGG").ok().as_deref() == Some("top2") {
            ChunkAgg::Top2Mean
        } else {
            ChunkAgg::Max
        }
    }

    // внутренний API, тестами не задействован
    #[allow(dead_code)]
    fn combine(&self, mut cosines: Vec<f32>) -> f32 {
        match cosines.len() {
            0 => 0.0,
            1 => cosines[0],
            _ => {
                cosines.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
                match self {
                    ChunkAgg::Max => cosines[0],
                    ChunkAgg::Top2Mean => (cosines[0] + cosines[1]) / 2.0,
                }
            }
        }
    }
}

/// Статистика покрытия (для честной документации потери).
#[derive(Default, Clone, Debug)]
pub struct ChunkStats {
    pub total_chunks: usize,
    /// файлы, у которых окон было больше капа (усечены до 16)
    pub capped_files: usize,
    /// файлы, пропущенные по бюджету построения (0 чанков)
    pub skipped_files: usize,
    /// суммарная доля непокрытых символов по усечённым файлам (0..1)
    pub coverage_loss: f64,
}

pub struct EmbedIndex {
    pub key: String,
    pub dim: usize,
    /// индекс → узел графа (порядок вставки WarpSearch, стабилен);
    /// пуст при pragmatic-режиме (проекция построения выше бюджета)
    pub nodes: Vec<u32>,
    /// файл узла (source_file) — маппинг косинуса узла на файл
    pub node_files: Vec<String>,
    pub node_vecs: Vec<f32>,
    /// уникальные source_file (как ws.content_files(), отсортированы)
    pub files: Vec<String>,
    /// чанковые векторы всех файлов, конкатенированы (файлы подряд)
    pub chunk_vecs: Vec<f32>,
    /// число чанков на файл (files[i] ↔ chunk_counts[i])
    pub chunk_counts: Vec<u32>,
    pub stats: ChunkStats,
}

/// Тексты → плоский [N×dim] f32, батчами по 256 (L2 в embed.rs).
// резервный путь без бюджета батчей; не задействован тестами
#[allow(dead_code)]
fn encode_flat(te: &impl TextEncoder, docs: &[String], dim: usize) -> Result<Vec<f32>> {
    let mut out = Vec::with_capacity(docs.len() * dim);
    for chunk in docs.chunks(256) {
        let refs: Vec<&str> = chunk.iter().map(|s| s.as_str()).collect();
        for v in te.encode(&refs)? {
            if v.len() != dim {
                return Err(Error::tool(format!(
                    "the encoder returned dim {} != {}",
                    v.len(),
                    dim
                )));
            }
            out.extend_from_slice(&v);
        }
    }
    Ok(out)
}

/// Как encode_flat, но с ранней остановкой по бюджету: после каждого
/// батча проекция остатка по фактической скорости. Возврат
/// (векторы готовых доков, exceeded) — хвост пропускается честно.
fn encode_flat_budgeted(
    te: &impl TextEncoder,
    docs: &[String],
    dim: usize,
    budget_secs: u64,
) -> (Result<Vec<f32>>, bool) {
    let mut out = Vec::with_capacity(docs.len() * dim);
    let t0 = std::time::Instant::now();
    let mut done = 0usize;
    for chunk in docs.chunks(256) {
        let refs: Vec<&str> = chunk.iter().map(|s| s.as_str()).collect();
        match te.encode(&refs) {
            Ok(vs) => {
                for v in vs {
                    if v.len() != dim {
                        return (
                            Err(Error::tool(format!(
                                "the encoder returned dim {} != {}",
                                v.len(),
                                dim
                            ))),
                            false,
                        );
                    }
                    out.extend_from_slice(&v);
                }
            }
            Err(e) => return (Err(e), false),
        }
        done += chunk.len();
        let per_doc = t0.elapsed().as_secs_f64() / done.max(1) as f64;
        let projected = per_doc * docs.len() as f64;
        if projected > budget_secs as f64 {
            return (Ok(out), true); // pragmatic: хвост пропущен
        }
    }
    (Ok(out), false)
}

/// Топ-K по косинусу по плоскому [N×dim] (rayon-скан); ties — idx asc.
fn top_k_cos(vecs: &[f32], dim: usize, q: &[f32], k: usize) -> Vec<(usize, f32)> {
    let n = vecs.len() / dim;
    if n == 0 || q.len() != dim || k == 0 {
        return vec![];
    }
    let mut scores: Vec<(usize, f32)> = vecs
        .par_chunks(dim)
        .enumerate()
        .map(|(i, v)| (i, v.iter().zip(q).map(|(a, b)| a * b).sum::<f32>()))
        .collect();
    if scores.len() > k {
        // a degenerate row (zero norm) would make a cosine NaN; the sort
        // then falls back to Equal instead of panicking (ties keep idx asc)
        scores.select_nth_unstable_by(k - 1, |a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
        });
        scores.truncate(k);
    }
    scores.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.cmp(&b.0))
    });
    scores
}

impl EmbedIndex {
    /// Построить индекс: узлы (label\nid\nфайл) + ЧАНКИ файлов.
    /// root — корень репозитория: source_file в графе ОТНОСИТЕЛЕН и
    /// резолвится от root (вариант «читать файлы
    /// по CWD — sem-облако молча деградировало в файлы каталога запуска).
    // `#[allow(clippy::erasing_op)]`: `0 * encoded_total` ниже помечает
    // счётчик, мутируемый в замыкании flush, как прочитанный; убрать
    // множитель нельзя — переменная станет мёртвой и пришлось бы
    // переименовывать её (изменение импортированного кода).
    // `unused_assignments`: начальный `= 0` того же счётчика всегда
    // перезаписывается до первого чтения, но убрать его нельзя (в release
    // debug_assert исчезает и чтения нет вовсе).
    // `type_complexity`: тип `planned` — сигнатура плана чанков verbatim;
    // сигнатура без type-alias — читаемее; clippy::type_complexity.
    #[allow(clippy::erasing_op, unused_assignments, clippy::type_complexity)]
    pub fn build(root: &Path, ws: &WarpSearch, te: &impl TextEncoder, key: String) -> Result<Self> {
        let dim = te.dim();
        // узлы: с гардой бюджета
        let node_docs: Vec<String> = (0..ws.len())
            .map(|i| format!("{}\n{}\n{}", ws.label_of(i), ws.id_of(i), ws.file_of(i)))
            .collect();
        let node_files: Vec<String> = (0..ws.len()).map(|i| ws.file_of(i).to_string()).collect();
        let (node_res, node_exceeded) =
            encode_flat_budgeted(te, &node_docs, dim, NODE_BUILD_BUDGET_SECS);
        let node_vecs = node_res?;
        let (nodes, node_files, node_vecs) = if node_exceeded {
            (Vec::new(), Vec::new(), Vec::new())
        } else {
            ((0..ws.len() as u32).collect(), node_files, node_vecs)
        };

        // файлы: chunked doc-sampling с АДАПТИВНЫМ бюджетом:
        // планы всех файлов строятся дёшево (без encode); кодирование
        // идёт батчами, и когда проекция по фактической скорости (машина
        // может быть под нагрузкой — замер: load 84 на 16 CPU даёт
        // ~3 док/с против ~30 на тихой) не помещается в бюджет, планы
        // ОСТАВШИХСЯ файлов равномерно сжимаются (первый/последний чанк
        // сохраняются) — вместо скипа целых файлов; если не влезает и
        // 1 чанк/файл, хвостовые файлы честно пропускаются.
        let files = ws.content_files();
        let mut stats = ChunkStats::default();
        let mut chunk_counts: Vec<u32> = vec![0; files.len()];
        let mut uncovered: f64 = 0.0;
        let mut total_chars: f64 = 0.0;
        // (file_idx, plan, chars) — чтение и планирование без encode
        let mut planned: Vec<(usize, Vec<(usize, usize)>, Vec<char>)> =
            Vec::with_capacity(files.len());
        for (i, f) in files.iter().enumerate() {
            let full = root.join(f);
            let (text, byte_len) = match std::fs::read(&full) {
                Ok(b) => (String::from_utf8_lossy(&b).into_owned(), b.len() as u64),
                Err(_) => {
                    // missing-файл: документ «только путь» (путь семантичен)
                    chunk_counts[i] = u32::MAX; // маркер: 1 path-only док
                    continue;
                }
            };
            let chars: Vec<char> = text.chars().collect();
            let plan = chunk_plan(chars.len(), byte_len);
            if byte_len > BIG_FILE_BYTES && raw_window_count(chars.len()) > BIG_FILE_CHUNK_CAP {
                stats.capped_files += 1;
                uncovered += chars.len() as f64 - covered_unique(&plan);
                total_chars += chars.len() as f64;
            }
            planned.push((i, plan, chars));
        }
        if total_chars > 0.0 {
            stats.coverage_loss = uncovered / total_chars;
        }

        // адаптивное кодирование: накопление доков → батч 256 → flush
        let t0 = std::time::Instant::now();
        let mut chunk_vecs: Vec<f32> = Vec::new();
        let mut pending: Vec<String> = Vec::with_capacity(256);
        let mut encoded_docs: usize = 0;
        let mut encoded_total = 0usize;
        let flush = |pending: &mut Vec<String>,
                     out: &mut Vec<f32>,
                     encoded_docs: &mut usize|
         -> Result<()> {
            if pending.is_empty() {
                return Ok(());
            }
            let refs: Vec<&str> = pending.iter().map(|s| s.as_str()).collect();
            for v in te.encode(&refs)? {
                if v.len() != dim {
                    return Err(Error::tool(format!(
                        "the encoder returned dim {} != {}",
                        v.len(),
                        dim
                    )));
                }
                out.extend_from_slice(&v);
            }
            *encoded_docs += pending.len();
            pending.clear();
            Ok(())
        };
        for (pos, (i, plan, chars)) in planned.iter().enumerate() {
            let elapsed = t0.elapsed().as_secs_f64();
            if elapsed > FILE_BUILD_BUDGET_SECS as f64 {
                // честный SKIPPED: хвостовые файлы без единого чанка
                stats.skipped_files = planned.len() - pos;
                break;
            }
            // сколько доков ещё успеваем по фактической скорости
            let rate = if encoded_docs > 0 {
                encoded_docs as f64 / elapsed.max(1e-9)
            } else {
                0.0
            };
            let allowance = (FILE_BUILD_BUDGET_SECS as f64 - elapsed).max(0.0) * rate;
            let remaining_files = planned.len() - pos;
            let cap = if encoded_docs == 0 || remaining_files == 0 {
                plan.len() // до первого замера — полный план
            } else {
                ((allowance / remaining_files as f64).ceil()) as usize
            };
            let take = plan.len().min(cap.max(1));
            let sel = subsample(plan.len(), take);
            for &pi in &sel {
                let (s, e) = plan[pi];
                let body: String = chars[s..e].iter().collect();
                // путь в каждом чанке: filename-сигнал (voice.rs, proxy)
                // работает на всех глубинах файла, не только в голове
                pending.push(format!("{}\n{}", files[*i], body));
                if pending.len() >= 256 {
                    flush(&mut pending, &mut chunk_vecs, &mut encoded_docs)?;
                }
            }
            chunk_counts[*i] = sel.len() as u32;
        }
        flush(&mut pending, &mut chunk_vecs, &mut encoded_docs)?;
        encoded_total = encoded_docs;
        // path-only доки для missing-файлов (отдельным маленьким батчем)
        let miss_docs: Vec<String> = (0..files.len())
            .filter(|&i| chunk_counts[i] == u32::MAX)
            .map(|i| files[i].clone())
            .collect();
        for ch in miss_docs.chunks(256) {
            let refs: Vec<&str> = ch.iter().map(|s| s.as_str()).collect();
            for v in te.encode(&refs)? {
                chunk_vecs.extend_from_slice(&v);
            }
        }
        for c in &mut chunk_counts {
            if *c == u32::MAX {
                *c = 1;
            }
        }
        stats.total_chunks = chunk_counts.iter().map(|&c| c as usize).sum::<usize>();
        debug_assert_eq!(
            stats.total_chunks,
            chunk_vecs.len() / dim + 0 * encoded_total
        );

        Ok(Self {
            key,
            dim,
            nodes,
            node_files,
            node_vecs,
            files,
            chunk_vecs,
            chunk_counts,
            stats,
        })
    }

    /// Кеш на диск: <dir>/<key>.bin, атомарно (tmp + rename).
    pub fn save(&self, cache_dir: &Path) -> Result<std::path::PathBuf> {
        std::fs::create_dir_all(cache_dir).map_err(|e| Error::io(format!("cache dir: {e}")))?;
        let p = cache_dir.join(format!("{}.bin", self.key));
        let mut b: Vec<u8> = Vec::with_capacity(
            16 + self.key.len()
                + self.nodes.len() * 8
                + self.chunk_vecs.len() * 4
                + self.files.len() * 16,
        );
        b.extend_from_slice(MAGIC);
        b.extend_from_slice(&(self.dim as u32).to_le_bytes());
        b.extend_from_slice(&(self.key.len() as u32).to_le_bytes());
        b.extend_from_slice(self.key.as_bytes());
        // узлы
        b.extend_from_slice(&(self.nodes.len() as u32).to_le_bytes());
        for &nd in &self.nodes {
            b.extend_from_slice(&nd.to_le_bytes());
        }
        for f in &self.node_files {
            b.extend_from_slice(&(f.len() as u32).to_le_bytes());
            b.extend_from_slice(f.as_bytes());
        }
        for v in &self.node_vecs {
            b.extend_from_slice(&v.to_le_bytes());
        }
        // файлы: чанковая секция формата v2
        let mut off = 0usize;
        b.extend_from_slice(&(self.files.len() as u32).to_le_bytes());
        for (f, &c) in self.files.iter().zip(&self.chunk_counts) {
            b.extend_from_slice(&(f.len() as u32).to_le_bytes());
            b.extend_from_slice(f.as_bytes());
            b.extend_from_slice(&c.to_le_bytes());
            let n = c as usize * self.dim;
            b.extend_from_slice(
                &self.chunk_vecs[off..off + n]
                    .iter()
                    .flat_map(|v| v.to_le_bytes())
                    .collect::<Vec<u8>>(),
            );
            off += n;
        }
        // статистика
        b.extend_from_slice(&(self.stats.total_chunks as u64).to_le_bytes());
        b.extend_from_slice(&(self.stats.capped_files as u32).to_le_bytes());
        b.extend_from_slice(&(self.stats.skipped_files as u32).to_le_bytes());
        let tmp = p.with_extension("tmp");
        std::fs::write(&tmp, &b).map_err(|e| Error::io(format!("cache write: {e}")))?;
        std::fs::rename(&tmp, &p).map_err(|e| Error::io(format!("cache rename: {e}")))?;
        Ok(p)
    }

    /// Кеш с диска; магия/ключ/размерность не совпали → Err (пересчёт).
    /// Ошибка = `TOOL_CACHE`: кэш — свой артефакт крейта.
    pub fn load(cache_dir: &Path, key: &str) -> Result<Self> {
        let p = cache_dir.join(format!("{key}.bin"));
        let b = std::fs::read(&p).map_err(|e| Error::cache(format!("cache read: {e}")))?;
        let mut r = 0usize;
        fn need(r: usize, n: usize, len: usize) -> Result<()> {
            if r + n > len {
                Err(Error::cache("the cache is truncated"))
            } else {
                Ok(())
            }
        }
        let u32le = |b: &[u8], r: &mut usize| -> Result<u32> {
            need(*r, 4, b.len())?;
            let v = u32::from_le_bytes([b[*r], b[*r + 1], b[*r + 2], b[*r + 3]]);
            *r += 4;
            Ok(v)
        };
        let f32le = |b: &[u8], r: &mut usize| -> Result<f32> {
            need(*r, 4, b.len())?;
            let v = f32::from_le_bytes([b[*r], b[*r + 1], b[*r + 2], b[*r + 3]]);
            *r += 4;
            Ok(v)
        };
        need(r, 4, b.len())?;
        if &b[r..r + 4] != MAGIC {
            return Err(Error::cache("cache magic"));
        }
        r += 4;
        let dim = u32le(&b, &mut r)? as usize;
        let klen = u32le(&b, &mut r)? as usize;
        need(r, klen, b.len())?;
        let k = String::from_utf8_lossy(&b[r..r + klen]).to_string();
        r += klen;
        if k != key {
            return Err(Error::cache("cache key mismatch"));
        }
        let n = u32le(&b, &mut r)? as usize;
        need(r, n * 4, b.len())?;
        let mut nodes = Vec::with_capacity(n);
        for _ in 0..n {
            nodes.push(u32le(&b, &mut r)?);
        }
        let mut node_files = Vec::with_capacity(n);
        for _ in 0..n {
            let l = u32le(&b, &mut r)? as usize;
            need(r, l, b.len())?;
            node_files.push(String::from_utf8_lossy(&b[r..r + l]).to_string());
            r += l;
        }
        need(r, n * dim * 4, b.len())?;
        let mut node_vecs = Vec::with_capacity(n * dim);
        for _ in 0..n * dim {
            node_vecs.push(f32le(&b, &mut r)?);
        }
        let f = u32le(&b, &mut r)? as usize;
        let mut files = Vec::with_capacity(f);
        let mut chunk_counts = Vec::with_capacity(f);
        let mut chunk_vecs = Vec::new();
        for _ in 0..f {
            let l = u32le(&b, &mut r)? as usize;
            need(r, l, b.len())?;
            files.push(String::from_utf8_lossy(&b[r..r + l]).to_string());
            r += l;
            let c = u32le(&b, &mut r)? as usize;
            need(r, c * dim * 4, b.len())?;
            chunk_counts.push(c as u32);
            for _ in 0..c * dim {
                chunk_vecs.push(f32le(&b, &mut r)?);
            }
        }
        let total_chunks = {
            need(r, 8, b.len())?;
            let v = u64::from_le_bytes([
                b[r],
                b[r + 1],
                b[r + 2],
                b[r + 3],
                b[r + 4],
                b[r + 5],
                b[r + 6],
                b[r + 7],
            ]);
            r += 8;
            v as usize
        };
        let capped_files = u32le(&b, &mut r)? as usize;
        let skipped_files = u32le(&b, &mut r)? as usize;
        Ok(Self {
            key: k,
            dim,
            nodes,
            node_files,
            node_vecs,
            files,
            chunk_vecs,
            chunk_counts,
            stats: ChunkStats {
                total_chunks,
                capped_files,
                skipped_files,
                coverage_loss: 0.0,
            },
        })
    }

    /// Pragmatic-режим (узловая часть пропущена по бюджету построения).
    pub fn pragmatic(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Топ-K файлов по косинусу запроса: скор файла = агрегация
    /// (max / top2-mean по BRAIN_RT_SEM_AGG) косинусов его чанков,
    /// затем max с узловой частью (узловые ярлыки-иденты). Возврат по
    /// убыванию cos, ties — file asc. Дубликаты узлов схлопываются по max.
    pub fn semantic_files(&self, q: &[f32], k: usize) -> Vec<(String, f64)> {
        self.semantic_files_agg(q, k, ChunkAgg::from_env())
    }

    /// Явная агрегация (diag5: обе сразу для офлайн-подбора правила).
    pub fn semantic_files_agg(&self, q: &[f32], k: usize, agg: ChunkAgg) -> Vec<(String, f64)> {
        if q.len() != self.dim {
            return vec![];
        }
        // префикс-смещения чанков по файлам
        let mut offsets: Vec<usize> = Vec::with_capacity(self.files.len() + 1);
        let mut o = 0usize;
        for &c in &self.chunk_counts {
            offsets.push(o);
            o += c as usize;
        }
        offsets.push(o);
        let dim = self.dim;
        let per_file: Vec<f64> = (0..self.files.len())
            .into_par_iter()
            .map(|i| {
                let s = offsets[i];
                let e = offsets[i + 1];
                if e <= s {
                    return 0.0;
                }
                let mut cosines: Vec<f32> = self.chunk_vecs[s * dim..e * dim]
                    .par_chunks(dim)
                    .map(|v| v.iter().zip(q).map(|(a, b)| a * b).sum::<f32>())
                    .collect();
                // векторы L2-нормированы: скалярное = косинус
                let c = match agg {
                    ChunkAgg::Max => {
                        cosines
                            .sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
                        cosines[0]
                    }
                    ChunkAgg::Top2Mean => {
                        cosines
                            .sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
                        if cosines.len() >= 2 {
                            (cosines[0] + cosines[1]) / 2.0
                        } else {
                            cosines[0]
                        }
                    }
                };
                c as f64
            })
            .collect();
        // узловая часть: max по узлам файла
        let mut best: HashMap<&str, f64> = HashMap::new();
        for (i, c) in top_k_cos(&self.node_vecs, dim, q, 64) {
            let fi = self.nodes[i] as usize;
            if let Some(f) = self.node_files.get(fi) {
                let e = best.entry(f.as_str()).or_insert(0.0);
                if c as f64 > *e {
                    *e = c as f64;
                }
            }
        }
        for (i, f) in self.files.iter().enumerate() {
            if per_file[i] <= 0.0 {
                continue;
            }
            let e = best.entry(f.as_str()).or_insert(0.0);
            if per_file[i] > *e {
                *e = per_file[i];
            }
        }
        let mut out: Vec<(String, f64)> = best
            .into_iter()
            .filter(|(_, c)| *c > 0.0)
            .map(|(f, c)| (f.to_string(), c))
            .collect();
        // token counts are finite; a NaN would sort as Equal, not panic
        out.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
        });
        out.truncate(k.max(1));
        out
    }
}

/// Равномерная выборка `take` индексов из 0..len (крайние включены).
fn subsample(len: usize, take: usize) -> Vec<usize> {
    if take >= len {
        return (0..len).collect();
    }
    if take <= 1 {
        return vec![0];
    }
    let mut sel: Vec<usize> = (0..take).map(|i| i * (len - 1) / (take - 1)).collect();
    sel.sort_unstable();
    sel.dedup();
    sel
}

/// Число «сырых» окон без капы (для учёта потери покрытия).
fn raw_window_count(char_len: usize) -> usize {
    if char_len <= CHUNK_CHARS {
        return 1;
    }
    let mut count = 0usize;
    let mut s = 0usize;
    while s + CHUNK_CHARS < char_len {
        count += 1;
        s += STRIDE_CHARS;
    }
    count + 1 // + хвостовое окно
}

/// Уникальные покрытые символы плана (окна могут перекрываться).
fn covered_unique(plan: &[(usize, usize)]) -> f64 {
    let mut ivs: Vec<(usize, usize)> = plan.to_vec();
    ivs.sort_unstable();
    let mut covered = 0.0f64;
    let mut cur: Option<(usize, usize)> = None;
    for &(s, e) in &ivs {
        match cur {
            None => cur = Some((s, e)),
            Some((cs, ce)) => {
                if s <= ce {
                    cur = Some((cs, ce.max(e)));
                } else {
                    covered += (ce - cs) as f64;
                    cur = Some((s, e));
                }
            }
        }
    }
    if let Some((cs, ce)) = cur {
        covered += (ce - cs) as f64;
    }
    covered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_plan_small_single() {
        assert_eq!(chunk_plan(0, 0), vec![(0, 0)]);
        assert_eq!(chunk_plan(100, 100), vec![(0, 100)]);
        assert_eq!(
            chunk_plan(CHUNK_CHARS, CHUNK_CHARS as u64 + 1),
            vec![(0, CHUNK_CHARS)]
        );
    }

    #[test]
    fn chunk_plan_windows_stride_overlap() {
        // 2×CHUNK: окна с шагом STRIDE + хвостовое окно до конца
        let len = CHUNK_CHARS * 2;
        let plan = chunk_plan(len, len as u64);
        assert!(plan.len() >= 2);
        assert_eq!(plan[0], (0, CHUNK_CHARS));
        assert_eq!(plan.last().unwrap().1, len);
        for w in plan.windows(2) {
            assert!(w[1].0 - w[0].0 <= STRIDE_CHARS);
            assert!(w[1].0 > w[0].0);
        }
    }

    #[test]
    fn chunk_plan_big_file_capped_evenly() {
        let len = 400_000; // ~400K символов
        let plan = chunk_plan(len, 1_000_000); // >64 КБ → капа
        assert!(
            plan.len() <= BIG_FILE_CHUNK_CAP,
            "кап 16 соблюдён, фактических {}",
            plan.len()
        );
        assert_eq!(plan.first().unwrap().0, 0, "первое окно с нуля");
        assert_eq!(plan.last().unwrap().1, len, "последнее окно до хвоста");
        for w in plan.windows(2) {
            assert!(w[0].0 < w[1].0);
        }
        // честная потеря: покрыта малая доля гиганта
        let cov = covered_unique(&plan);
        assert!(
            cov < len as f64 * 0.5,
            "потеря покрытия задокументирована: покрыто {:.0} из {}",
            cov,
            len
        );
    }

    #[test]
    fn chunk_agg_combine() {
        assert_eq!(ChunkAgg::Max.combine(vec![0.1, 0.9, 0.5]), 0.9);
        assert_eq!(ChunkAgg::Top2Mean.combine(vec![0.1, 0.9, 0.5]), 0.7);
        assert_eq!(ChunkAgg::Top2Mean.combine(vec![0.4]), 0.4);
        assert_eq!(ChunkAgg::Max.combine(vec![]), 0.0);
    }

    #[test]
    fn covered_union_no_double_count() {
        let cov = covered_unique(&[(0, 100), (50, 150), (200, 300)]);
        assert_eq!(cov as usize, 250);
    }

    #[test]
    fn raw_window_count_matches_plan_uncapped() {
        let len = CHUNK_CHARS * 4;
        assert_eq!(raw_window_count(len), chunk_plan(len, 1).len());
    }

    /// Интеграционные (fixture-веса): build/save/load
    /// roundtrip и семантика max-по-чанкам. Веса-фикстуры крошечные
    /// (32-dim), поэтому проверяется механика, не качество gemma.
    /// Требуют настоящий энкодер → только под feature `onnx`.
    #[cfg(feature = "onnx")]
    #[test]
    fn build_save_load_roundtrip_chunks() {
        use crate::embed::TextEmbed;
        use crate::warpsearch::WarpSearch;

        let dir = fixture_weights();
        let te = TextEmbed::load(&dir).unwrap();
        let root = fixture_repo();
        // два файла: короткий и длинный (несколько чанков)
        let ws = WarpSearch::load(&fixture_graph(&root)).unwrap();
        let idx = EmbedIndex::build(&root, &ws, &te, "k5_test".into()).unwrap();
        assert_eq!(idx.dim, 32);
        assert!(idx.files.len() >= 2);
        assert!(
            idx.chunk_counts.iter().any(|&c| c > 1),
            "длинный файл даёт >1 чанка"
        );
        assert_eq!(
            idx.chunk_counts.iter().sum::<u32>() as usize,
            idx.chunk_vecs.len() / idx.dim
        );

        // roundtrip на диск: байтовое равенство нагрузки
        let cd = std::env::temp_dir().join(format!(
            "gei5-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        idx.save(&cd).unwrap();
        let idx2 = EmbedIndex::load(&cd, "k5_test").unwrap();
        assert_eq!(idx2.chunk_vecs, idx.chunk_vecs);
        assert_eq!(idx2.chunk_counts, idx.chunk_counts);
        assert_eq!(idx2.files, idx.files);
        assert_eq!(idx2.node_vecs, idx.node_vecs);
        assert_eq!(idx2.stats.total_chunks, idx.stats.total_chunks);

        // семантика: max по чанкам ≥ косинуса любого отдельного чанка —
        // тривиально; проверяем сам факт возврата и сортировку
        let q = te.encode(&["omega_fn\nomega_fn\nsrc/beta.rs"]).unwrap();
        let top = idx.semantic_files(&q[0], 2);
        assert!(!top.is_empty());
        assert!(top[0].1 + 1e-6 >= top.last().unwrap().1);

        // кеш старого формата отвергается: смена магии = пересчёт
        std::fs::write(cd.join("old.bin"), b"GEI1\x20\x00\x00\x00").unwrap();
        assert!(EmbedIndex::load(&cd, "old").is_err());
        let _ = std::fs::remove_dir_all(&cd);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Собрать weights-dir из фиксген-артефактов (как embed.rs tests).
    #[cfg(feature = "onnx")]
    fn fixture_weights() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gei5-weights-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let onnx =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/embed_tiny.onnx");
        std::fs::copy(&onnx, dir.join("model.onnx")).unwrap();
        std::fs::copy(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/embed_tiny_tokenizer.json"),
            dir.join("tokenizer.json"),
        )
        .unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{"schema":"brain-rt/1","version":1,
                "models":{{"text_embed":{{"kind":"onnx",
                "file":"model.onnx","sha256":"{}"}}}}}}"#,
                crate::sha256_hex(&std::fs::read(&onnx).unwrap())
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("embed_meta.json"),
            format!(
                r#"{{"model":"tiny-fixture","dim":32,"kind":"tiny",
                "prefixes":false,"pooling":"mean","sha256_model":"{}"}}"#,
                "abc123"
            ),
        )
        .unwrap();
        dir
    }

    /// Фикс-репо: alpha.rs короткий, beta.rs длинный (3+ чанка).
    #[cfg(feature = "onnx")]
    fn fixture_repo() -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "gei5-repo-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("src/alpha.rs"),
            "fn zeta_impl() {}\nfn zeta_call() {}\n",
        )
        .unwrap();
        let long: String = "/// омега-документ длинного файла\n".repeat(400);
        std::fs::write(
            root.join("src/beta.rs"),
            format!("fn omega_fn() {{}}\n{long}"),
        )
        .unwrap();
        root
    }

    #[cfg(feature = "onnx")]
    fn fixture_graph(root: &std::path::Path) -> String {
        let n: Vec<serde_json::Value> = [
            ("zeta_impl", "src/alpha.rs"),
            ("zeta_call", "src/alpha.rs"),
            ("omega_fn", "src/beta.rs"),
        ]
        .iter()
        .map(|(id, f)| {
            serde_json::json!({
                "id": id, "label": id,
                "source_file": format!("{}/{}", root.display(), f),
                "community": 1,
            })
        })
        .collect();
        serde_json::json!({"nodes": n, "links": []}).to_string()
    }

    #[test]
    fn broken_cache_rejected() {
        let cd = std::env::temp_dir().join(format!("gei5-bad-{}", std::process::id()));
        std::fs::create_dir_all(&cd).unwrap();
        std::fs::write(cd.join("k9.bin"), b"GARBAGE").unwrap();
        assert!(EmbedIndex::load(&cd, "k9").is_err());
        // усечённый валидный заголовок GEI2
        std::fs::write(cd.join("k9.bin"), b"GEI2\x20\x00\x00\x00").unwrap();
        assert!(EmbedIndex::load(&cd, "k9").is_err());
        let _ = std::fs::remove_dir_all(&cd);
    }
}

//! text_index — семантический
//! индекс ПРОИЗВОЛЬНЫХ ТЕКСТОВ + гибрид BM25 + RRF.
//!
//! Здесь корпус задаёт caller: список (id, текст, метаданные) — например
//! реестр тулз проекта, память сессии, доки. Ярлыки не привязаны к графу
//! .py-файлов, поэтому запросы «по назначению» работают по произвольным
//! корпусам.
//!
//! Чанкование — переиспользование chunk_plan (embed_index.rs): окна
//! ~1600 символов со страйдом 400; каждый чанк embed'ится отдельно.
//!
//! Лексическая рука — настоящий BM25 (k1=1.2, b=0.75) ПО
//! ЧАНКАМ (не триграммы content.rs: чанки коротки и токенизируемы,
//! точные имена должны выигрывать ранг, а не «cov»): токен = нижний
//! регистр, [0-9a-zа-яё_] (как is_token_char content.rs), ≥2 символов.
//! Скор чанка → скор текста = MAX по чанкам.
//!
//! Слияние — Reciprocal Rank Fusion, k=60: score = Σ 1/(60 + rank_i),
//! rank с 1. Детерминизм: ties — по возрастанию id текста.
//!
//! Формат кеша GTI1 (атомарно tmp+rename, НЕ графовый кэш embed_index):
//!   "GTI1" | u32 dim | u32 key_len | key | u32 N_texts |
//!   (id, meta: u32 len + utf8 ×2 | u32 nchunks |
//!    чанки: (u32 body_len | body | vec f32×dim)×nchunks)×N_texts
//! Тела чанков хранятся для BM25 (низкий регистр уже на построении).

use std::collections::HashMap;
use std::path::Path;

use rayon::prelude::*;

use crate::embed_index::chunk_plan;
use crate::encoder::TextEncoder;
use crate::error::{Error, Result};

/// Магия формата кеша текстового индекса.
const MAGIC: &[u8; 4] = b"GTI1";

/// BM25-константы (канонические).
const BM25_K1: f32 = 1.2;
const BM25_B: f32 = 0.75;
/// Константа RRF.
pub const RRF_K: f64 = 60.0;
/// Глубина каждого ранжированного списка перед слиянием.
const FUSE_DEPTH: usize = 64;

/// Документ корпуса: (id, текст, метаданные).
#[derive(Clone, Debug)]
pub struct TextDoc {
    pub id: String,
    pub text: String,
    pub meta: String,
}

/// Чанк: тело (lowercase) + эмбеддинг.
#[derive(Clone, Debug)]
pub struct TextChunk {
    pub body: String,
    pub vec: Vec<f32>,
}

/// Единица индекса: текст = ≤N чанков.
#[derive(Clone, Debug)]
pub struct IndexedText {
    pub id: String,
    pub meta: String,
    pub chunks: Vec<TextChunk>,
}

/// Токенизация (BM25 и запросы): нижний регистр, [0-9a-zа-яё_], ≥2 симв.
pub fn tokenize(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in lower.chars() {
        if c.is_ascii_lowercase()
            || c.is_ascii_digit()
            || c == '_'
            || ('а'..='я').contains(&c)
            || c == 'ё'
        {
            cur.push(c);
        } else if !cur.is_empty() {
            if cur.chars().count() >= 2 {
                out.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        }
    }
    if cur.chars().count() >= 2 {
        out.push(cur);
    }
    out
}

/// Батч-кодирование текстов (переиспользование паттерна encode_flat).
fn encode_flat(te: &impl TextEncoder, docs: &[String], dim: usize) -> Result<Vec<f32>> {
    let mut out = Vec::with_capacity(docs.len() * dim);
    for chunk in docs.chunks(256) {
        let refs: Vec<&str> = chunk.iter().map(|s| s.as_str()).collect();
        for v in te.encode(&refs)? {
            if v.len() != dim {
                return Err(Error::tool(format!(
                    "the encoder returned dim {} != {} (did the encoder change under a live index?)",
                    v.len(),
                    dim
                )));
            }
            out.extend_from_slice(&v);
        }
    }
    Ok(out)
}

pub struct SemanticTextIndex {
    pub key: String,
    pub dim: usize,
    pub texts: Vec<IndexedText>,
}

/// Результат запроса: (id, score).
pub type TextHit = (String, f64);

impl SemanticTextIndex {
    /// Новый пустой индекс (dim от энкодера).
    pub fn new(te: &impl TextEncoder, key: String) -> Self {
        SemanticTextIndex {
            key,
            dim: te.dim(),
            texts: Vec::new(),
        }
    }

    /// Чанкование текста: окна chunk_plan по символам (строки юникодные).
    fn chunk_bodies(text: &str) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        let byte_len = text.len() as u64;
        chunk_plan(chars.len(), byte_len)
            .into_iter()
            .map(|(s, e)| chars[s..e].iter().collect())
            .collect()
    }

    /// add_texts: добавить документы (id дубликат — заменяет предыдущий,
    /// «last wins»); чанкование + эмбеддинги одним батч-прогоном.
    pub fn add_texts(&mut self, te: &impl TextEncoder, docs: &[TextDoc]) -> Result<usize> {
        if docs.is_empty() {
            return Ok(0);
        }
        let dim = self.dim;
        // 1) планы тел всех текстов дёшево, затем плоский список чанков
        let per_doc: Vec<Vec<String>> = docs.iter().map(|d| Self::chunk_bodies(&d.text)).collect();
        let flat: Vec<String> = per_doc.iter().flatten().cloned().collect();
        // 2) эмбеддинги одним прогоном батчей (дешевле, чем per-text)
        let vecs = encode_flat(te, &flat, dim)?;
        // 3) сборка
        let mut vi = 0usize;
        let mut added = 0usize;
        for (d, bodies) in docs.iter().zip(&per_doc) {
            let chunks: Vec<TextChunk> = bodies
                .iter()
                .map(|b| {
                    let v = vecs[vi * dim..(vi + 1) * dim].to_vec();
                    vi += 1;
                    TextChunk {
                        body: b.to_lowercase(),
                        vec: v,
                    }
                })
                .collect();
            let rec = IndexedText {
                id: d.id.clone(),
                meta: d.meta.clone(),
                chunks,
            };
            self.replace_or_push(rec);
            added += 1;
        }
        Ok(added)
    }

    /// replace_corpus: стереть корпус и залить новый (id-мир).
    pub fn replace_corpus(&mut self, te: &impl TextEncoder, docs: &[TextDoc]) -> Result<usize> {
        self.texts.clear();
        self.add_texts(te, docs)
    }

    /// Дельта-синхронизация корпуса (watch): привести индекс к
    /// docs ТОЧНО. Тексты с отсутствующими во fresh корпусе id удаляются
    /// (удалённые файлы, исчезнувшие docstring'и, units-строки после
    /// правки); новые/изменившиеся перекодируются (сравнение по чанкам-
    /// телам), неизменённые не перекодируются вовсе. Возвращает
    /// (удалено, перекодировано). После вызова индекс эквивалентен
    /// replace_corpus(docs) — но с перекодированием только дельты.
    pub fn sync_corpus(
        &mut self,
        te: &impl TextEncoder,
        docs: &[TextDoc],
    ) -> Result<(usize, usize)> {
        let live: std::collections::HashSet<&str> = docs.iter().map(|d| d.id.as_str()).collect();
        let before = self.texts.len();
        self.texts.retain(|t| live.contains(t.id.as_str()));
        let removed = before - self.texts.len();
        // какие id уже лежат с теми же телами чанков (текст не менялся).
        // Позиция текста — из одного обхода индекса: линейный поиск на каждый
        // документ давал O(N²) на каждой пачке событий вотчера (десятки тысяч
        // единиц корпуса → секунды на правку одного файла)
        let pos: std::collections::HashMap<&str, usize> = self
            .texts
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id.as_str(), i))
            .collect();
        let mut readd: Vec<TextDoc> = Vec::new();
        for d in docs {
            let unchanged = pos.get(d.id.as_str()).is_some_and(|&i| {
                let t = &self.texts[i];
                let bodies = Self::chunk_bodies(&d.text);
                t.chunks.len() == bodies.len()
                    && t.chunks
                        .iter()
                        .zip(&bodies)
                        .all(|(c, b)| c.body == b.to_lowercase())
            });
            if !unchanged {
                readd.push(d.clone());
            }
        }
        let reencoded = readd.len();
        self.add_texts(te, &readd)?;
        Ok((removed, reencoded))
    }

    /// Число проиндексированных текстов корпуса.
    // `is_empty` сознательно не добавляем; clippy::len_without_is_empty.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.texts.len()
    }

    fn replace_or_push(&mut self, rec: IndexedText) {
        if let Some(slot) = self.texts.iter_mut().find(|t| t.id == rec.id) {
            *slot = rec;
        } else {
            self.texts.push(rec);
        }
    }

    /// Семантический запрос: косинус к чанкам, MAX-агрегация по тексту;
    /// топ-K по убыванию, ties — id asc.
    pub fn query_texts(&self, te: &impl TextEncoder, q: &str, k: usize) -> Result<Vec<TextHit>> {
        let v = te
            .encode(&[q])?
            .pop()
            .ok_or_else(|| Error::tool("encode: an empty vector"))?;
        Ok(self.semantic_rank(&v, k))
    }

    fn semantic_rank(&self, q: &[f32], k: usize) -> Vec<TextHit> {
        let _dim = self.dim;
        let mut scores: Vec<(usize, f64)> = self
            .texts
            .par_iter()
            .enumerate()
            .map(|(ti, t)| {
                let best = t
                    .chunks
                    .iter()
                    .map(|c| c.vec.iter().zip(q).map(|(a, b)| a * b).sum::<f32>() as f64)
                    .fold(0.0f64, f64::max);
                (ti, best)
            })
            .collect();
        Self::top(&mut scores, k)
            .into_iter()
            .map(|s| (self.texts[s.0].id.clone(), s.1))
            .collect()
    }

    /// BM25 по чанкам: df/IDF по ЧАНКАМ корпуса (чанк = «документ»
    /// BM25), скор текста = MAX по его чанкам.
    pub fn bm25_rank(&self, q: &str, k: usize) -> Vec<TextHit> {
        let q_tokens = tokenize(q);
        if q_tokens.is_empty() {
            return vec![];
        }
        // статистика корпуса по чанкам
        let mut n_chunks = 0usize;
        let mut total_len = 0usize;
        let mut tf: Vec<HashMap<String, u32>> = Vec::new(); // per chunk
        let mut chunk_owner: Vec<usize> = Vec::new();
        for (ti, t) in self.texts.iter().enumerate() {
            for c in &t.chunks {
                let toks = tokenize(&c.body);
                let mut counts: HashMap<String, u32> = HashMap::new();
                for tok in toks {
                    *counts.entry(tok).or_insert(0) += 1;
                }
                total_len += counts.values().map(|&v| v as usize).sum::<usize>();
                tf.push(counts);
                chunk_owner.push(ti);
                n_chunks += 1;
            }
        }
        if n_chunks == 0 {
            return vec![];
        }
        let avgdl = total_len as f32 / n_chunks as f32;
        // df: чанк содержит токен
        let mut df: HashMap<String, u32> = HashMap::new();
        for counts in &tf {
            for tok in counts.keys() {
                *df.entry(tok.clone()).or_insert(0) += 1;
            }
        }
        let df_ref = &df;
        let owner_ref = &chunk_owner;
        let tf_ref = &tf;
        let mut scores: HashMap<usize, f64> = HashMap::new();
        for (ci, counts) in tf_ref.iter().enumerate() {
            let dl: usize = counts.values().map(|&v| v as usize).sum();
            let mut score = 0.0f32;
            for qt in &q_tokens {
                let Some(&f) = counts.get(qt.as_str()) else {
                    continue;
                };
                let d = *df_ref.get(qt.as_str()).unwrap_or(&0) as f32;
                let idf = ((n_chunks as f32 - d + 0.5) / (d + 0.5)).max(1e-6).ln();
                score += idf * (f as f32 * (BM25_K1 + 1.0))
                    / (f as f32 + BM25_K1 * (1.0 - BM25_B + BM25_B * dl as f32 / avgdl));
            }
            if score > 0.0 {
                let ti = owner_ref[ci];
                let e = scores.entry(ti).or_insert(0.0);
                if score as f64 > *e {
                    *e = score as f64;
                }
            }
        }
        let mut rows: Vec<(usize, f64)> = scores.into_iter().collect();
        Self::top(&mut rows, k)
            .into_iter()
            .map(|s| (self.texts[s.0].id.clone(), s.1))
            .collect()
    }

    /// Гибрид: RRF-слияние семантики и BM25 (k=60). mode:
    /// "text" → BM25-одиночка, "semantic" → семантика-одиночка,
    /// "hybrid" (дефолт) → RRF.
    pub fn query_hybrid(
        &self,
        te: &impl TextEncoder,
        q: &str,
        k: usize,
        mode: &str,
    ) -> Result<Vec<TextHit>> {
        match mode {
            "text" => Ok(self.bm25_rank(q, k)),
            "semantic" => self.query_texts(te, q, k),
            _ => {
                let v = te
                    .encode(&[q])?
                    .pop()
                    .ok_or_else(|| Error::tool("encode: an empty vector"))?;
                let sem = self.semantic_rank(&v, FUSE_DEPTH);
                let lex = self.bm25_rank(q, FUSE_DEPTH);
                Ok(rrf(&[sem, lex], k))
            }
        }
    }

    /// Sort (score descending, idx ascending) + truncate; ties are
    /// deterministic. Scores are finite (sqrt/dot over finite f32; the
    /// encoder rejects a zero-norm row when the vector is stored), and a
    /// NaN would sort as Equal instead of panicking.
    fn top(rows: &mut Vec<(usize, f64)>, k: usize) -> Vec<(usize, f64)> {
        rows.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
        });
        rows.truncate(k.max(1));
        rows.clone()
    }

    // ── Персистентность (GTI1, атомарно) ────────────────────────────────

    pub fn save(&self, cache_dir: &Path) -> Result<std::path::PathBuf> {
        std::fs::create_dir_all(cache_dir).map_err(|e| Error::io(format!("cache dir: {e}")))?;
        let p = cache_dir.join(format!("{}.bin", self.key));
        let mut b: Vec<u8> = Vec::with_capacity(16 + self.key.len() + self.texts.len() * 64);
        b.extend_from_slice(MAGIC);
        b.extend_from_slice(&(self.dim as u32).to_le_bytes());
        b.extend_from_slice(&(self.key.len() as u32).to_le_bytes());
        b.extend_from_slice(self.key.as_bytes());
        b.extend_from_slice(&(self.texts.len() as u32).to_le_bytes());
        for t in &self.texts {
            for s in [&t.id, &t.meta] {
                b.extend_from_slice(&(s.len() as u32).to_le_bytes());
                b.extend_from_slice(s.as_bytes());
            }
            b.extend_from_slice(&(t.chunks.len() as u32).to_le_bytes());
            for c in &t.chunks {
                b.extend_from_slice(&(c.body.len() as u32).to_le_bytes());
                b.extend_from_slice(c.body.as_bytes());
                for v in &c.vec {
                    b.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
        let tmp = p.with_extension("tmp");
        std::fs::write(&tmp, &b).map_err(|e| Error::io(format!("cache write: {e}")))?;
        std::fs::rename(&tmp, &p).map_err(|e| Error::io(format!("cache rename: {e}")))?;
        Ok(p)
    }

    /// Загрузить кэш по ключу. Ошибка = `TOOL_CACHE` (кэш — свой артефакт
    /// крейта; вызывающий пересобирает индекс).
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
        let mut texts = Vec::with_capacity(n);
        for _ in 0..n {
            let idl = u32le(&b, &mut r)? as usize;
            need(r, idl, b.len())?;
            let id = String::from_utf8_lossy(&b[r..r + idl]).to_string();
            r += idl;
            let mtl = u32le(&b, &mut r)? as usize;
            need(r, mtl, b.len())?;
            let meta = String::from_utf8_lossy(&b[r..r + mtl]).to_string();
            r += mtl;
            let nc = u32le(&b, &mut r)? as usize;
            let mut chunks = Vec::with_capacity(nc);
            for _ in 0..nc {
                let bl = u32le(&b, &mut r)? as usize;
                need(r, bl, b.len())?;
                let body = String::from_utf8_lossy(&b[r..r + bl]).to_string();
                r += bl;
                need(r, dim * 4, b.len())?;
                let mut vec = Vec::with_capacity(dim);
                for _ in 0..dim {
                    vec.push(f32le(&b, &mut r)?);
                }
                chunks.push(TextChunk { body, vec });
            }
            texts.push(IndexedText { id, meta, chunks });
        }
        Ok(SemanticTextIndex { key: k, dim, texts })
    }
}

/// Reciprocal Rank Fusion (k=60): score(id) = Σ 1/(60 + rank),
/// rank с 1; ties — id asc; затем score ↓, truncate k.
pub fn rrf(lists: &[Vec<TextHit>], k: usize) -> Vec<TextHit> {
    let mut fused: HashMap<String, f64> = HashMap::new();
    for list in lists {
        for (i, (id, _)) in list.iter().enumerate() {
            *fused.entry(id.clone()).or_insert(0.0) += 1.0 / (RRF_K + (i + 1) as f64);
        }
    }
    let mut rows: Vec<TextHit> = fused.into_iter().collect();
    // RRF scores are sums of 1/(60+rank) — finite; a NaN sorts as Equal
    rows.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.cmp(&b.0))
    });
    rows.truncate(k.max(1));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    // Фикстурные тесты ниже гоняют настоящий энкодер (tiny-ONNX) —
    // компилируются только под feature `onnx`.
    #[cfg(feature = "onnx")]
    use crate::embed::TextEmbed;

    /// Веса-фикстура (32-dim tiny ONNX) — как embed_index tests.
    #[cfg(feature = "onnx")]
    fn fixture_weights() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gti1-weights-{}-{}",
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

    /// Корпус: 20 текстов — тулзы с точными именами и русскими
    /// назначениями (шум для df).
    #[cfg(feature = "onnx")]
    fn corpus() -> Vec<TextDoc> {
        let mut v: Vec<TextDoc> = Vec::new();
        let tools = [
            (
                "toolreg",
                "реестр назначений тулз: кэш таблицы назначений, поиск тулзы по названию и назначению",
            ),
            (
                "latency_probe",
                "измерь миллисекунды на кадр: латентность пайплайна, тайминги мс/кадр",
            ),
            (
                "frame_diff",
                "сравни два кадра: попиксельная разница изображений",
            ),
            (
                "red_test_fix",
                "почини красный тест: локализуй падающий тест и предложи правку",
            ),
            (
                "sem_dedup",
                "семантический дедуп дублей заметок векторы близость",
            ),
        ];
        for (name, purpose) in tools {
            v.push(TextDoc {
                id: name.to_string(),
                text: format!("инструмент {name}: {purpose}. запускается как python {name}.py"),
                meta: format!("{{\"tool\":\"{name}\"}}"),
            });
        }
        for i in 0..15 {
            v.push(TextDoc {
                id: format!("noise_{i:02}"),
                text: format!(
                    "заметка #{i}: прочая рутина и шум корпуса, без relation к тулзам, filler {}",
                    i * 7
                ),
                meta: "{}".into(),
            });
        }
        v
    }

    #[cfg(feature = "onnx")]
    #[test]
    fn add_texts_roundtrip_save_load() {
        let wdir = fixture_weights();
        let te = TextEmbed::load(&wdir).unwrap();
        let docs = corpus();
        let mut idx = SemanticTextIndex::new(&te, "gti_k1".into());
        assert_eq!(idx.add_texts(&te, &docs).unwrap(), docs.len());
        assert_eq!(idx.texts.len(), docs.len());
        // id-дубликат заменяет (last wins), а не дублируется
        let one = vec![TextDoc {
            id: docs[0].id.clone(),
            text: "заменённый текст".into(),
            meta: "{}".into(),
        }];
        idx.add_texts(&te, &one).unwrap();
        assert_eq!(idx.texts.len(), docs.len());

        let cd = std::env::temp_dir().join(format!(
            "gti1-cache-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        idx.save(&cd).unwrap();
        let idx2 = SemanticTextIndex::load(&cd, "gti_k1").unwrap();
        assert_eq!(idx2.dim, idx.dim);
        assert_eq!(idx2.texts.len(), idx.texts.len());
        for (a, b) in idx.texts.iter().zip(&idx2.texts) {
            assert_eq!(a.id, b.id);
            assert_eq!(a.meta, b.meta);
            assert_eq!(a.chunks.len(), b.chunks.len());
            for (ca, cb) in a.chunks.iter().zip(&b.chunks) {
                assert_eq!(ca.body, cb.body);
                assert_eq!(ca.vec, cb.vec);
            }
        }
        // битый кэш → Err (честный пересчёт)
        std::fs::write(cd.join("bad.bin"), b"GARBAGE").unwrap();
        assert!(SemanticTextIndex::load(&cd, "bad").is_err());
        let _ = std::fs::remove_dir_all(&cd);
        let _ = std::fs::remove_dir_all(&wdir);
    }

    #[cfg(feature = "onnx")]
    #[test]
    fn exact_name_found_by_text_mode() {
        let wdir = fixture_weights();
        let te = TextEmbed::load(&wdir).unwrap();
        let docs = corpus();
        let mut idx = SemanticTextIndex::new(&te, "k".into());
        idx.add_texts(&te, &docs).unwrap();
        for name in ["toolreg", "latency_probe", "frame_diff"] {
            let hits = idx.bm25_rank(name, 5);
            assert!(!hits.is_empty(), "BM25 пуст для {name}");
            assert_eq!(
                hits[0].0, name,
                "точное имя должно быть top-1 текстового режима"
            );
        }
        // доказуемый промах: токен нигде нет
        assert!(
            idx.bm25_rank("абсолютно_чужой_термин_qq", 5).is_empty()
                || idx.bm25_rank("абсолютно_чужой_термин_qq", 5)[0].1 <= 0.0
        );
        let _ = std::fs::remove_dir_all(&wdir);
    }

    #[cfg(feature = "onnx")]
    #[test]
    fn semantic_mode_returns_ranked_results() {
        let wdir = fixture_weights();
        let te = TextEmbed::load(&wdir).unwrap();
        let docs = corpus();
        let mut idx = SemanticTextIndex::new(&te, "k".into());
        idx.add_texts(&te, &docs).unwrap();
        let hits = idx.query_texts(&te, "измерь мс/кадр", 5).unwrap();
        assert_eq!(hits.len(), 5);
        // сортировка по убыванию скорa
        assert!(hits[0].1 >= hits.last().unwrap().1);
        let _ = std::fs::remove_dir_all(&wdir);
    }

    #[cfg(feature = "onnx")]
    #[test]
    fn hybrid_rrf_fuses_both_arms() {
        let wdir = fixture_weights();
        let te = TextEmbed::load(&wdir).unwrap();
        let docs = corpus();
        let mut idx = SemanticTextIndex::new(&te, "k".into());
        idx.add_texts(&te, &docs).unwrap();
        // по точному имени гибрид обязан держать тулзу в топе (BM25-рука)
        let hy = idx.query_hybrid(&te, "toolreg", 5, "hybrid").unwrap();
        assert!(
            hy.iter().any(|(id, _)| id == "toolreg"),
            "гибрид потерял точное имя: {hy:?}"
        );
        // детерминизм: два прогона бит-в-бит
        let hy2 = idx.query_hybrid(&te, "toolreg", 5, "hybrid").unwrap();
        assert_eq!(hy, hy2);
        // rrf-юнит: два списка, общий id наверху обоих — двойной буст
        let fused = rrf(
            &[
                vec![("a".into(), 1.0), ("b".into(), 0.9)],
                vec![("a".into(), 1.0), ("c".into(), 0.8)],
            ],
            3,
        );
        assert_eq!(fused[0].0, "a");
        assert!(fused[0].1 > fused[1].1);
        let _ = std::fs::remove_dir_all(&wdir);
    }

    #[test]
    fn tokenize_rules() {
        assert_eq!(
            tokenize("Почини КРАСНЫЙ тест!"),
            vec![
                "почини".to_string(),
                "красный".to_string(),
                "тест".to_string()
            ]
        );
        // короткие (1 символ) токены отбрасываются
        assert_eq!(tokenize("a b cd"), vec!["cd".to_string()]);
        assert_eq!(tokenize("ms_per_frame"), vec!["ms_per_frame".to_string()]);
    }
}

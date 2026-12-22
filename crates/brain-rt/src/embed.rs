//! embed — TextEmbed: локальный текст-энкодер на ONNX без Python.
//!
//! Текст-энкодер (например transformers+torch на 1-4GB на процесс)
//! экспортируется в ONNX один раз (mean-pooling + L2-нормализация ВНУТРИ
//! графа, opset 17) — этот модуль считает эмбеддинги локально:
//! ort-инференс + HF-токенизатор (крейт tokenizers, tokenizer.json).
//!
//! КАТАЛОГ ВЕСОВ (его кладёт оператор, экспортёр генерирует 1:1):
//!   <weights-dir>/
//!     manifest.json     — WeightStore (schema brain-rt/1; старый
//!                         legacy-префикс growo/brain/ тоже принимается —
//!                         см. latent.rs), kind=onnx, sha256;
//!     model.onnx        — [B,S] i64 ×2 → [B,D] f32 (L2 уже в графе);
//!     tokenizer.json    — копия снапшота HF;
//!     embed_meta.json   — сайдкар {model, dim, kind, prefixes, pooling,
//!                         sha256_*}, читаем здесь.
//!
//! ОШИБКИ = Err (нет весов/токенизатора/битый sha256) — вызывающий
//! трактует как «энкодера нет» и деградирует на лексический режим.
//!
//! Префиксы e5: embed_meta.prefixes=true → на каждый текст навешивается
//! query-префикс «query: » (канон e5); gemma-2 — prefixes=false.

use std::path::Path;

use serde::Deserialize;
use tokenizers::tokenizer::{PaddingParams, PaddingStrategy, Tokenizer, TruncationParams};

use crate::error::{Error, Result};
use crate::latent::WeightStore;

/// Ключ модели в manifest.json WeightStore (контракт экспортёра весов).
pub const MANIFEST_MODEL_KEY: &str = "text_embed";

/// Дешёвый feature-detect весов (без ort-сессии): все четыре артефакта
/// на месте. Ошибки формата/целостности — не здесь (load их отловит при
/// реальной загрузке; вызывающий деградирует на substring-режим).
pub fn weights_present(weights_dir: &Path) -> bool {
    weights_dir.join("model.onnx").is_file()
        && weights_dir.join("tokenizer.json").is_file()
        && weights_dir.join("embed_meta.json").is_file()
        && weights_dir.join("manifest.json").is_file()
}
/// Дефолт усечения текста (токены): 128 резало длинные документы до
/// огрызка, поэтому дефолт поднят до 512 (RSS/латентность CPU-инференса
/// растут линейно по seq; 512 — рабочий компромисс). Экспортёр может
/// переопределить полем `max_len` в embed_meta.json (0/отсутствие =
/// этот дефолт).
pub const MAX_LEN: usize = 512;
/// Батч орт-прогона: [64, ≤MAX_LEN] — бережём RSS ствола 262k-vocab.
pub const BATCH: usize = 64;
/// e5-канон: query-префикс на каждый текст (passage — сторона документов).
pub const E5_QUERY_PREFIX: &str = "query: ";

/// Сайдкар embed_meta.json (поля экспортёра весов; читаем минимум).
#[derive(Debug, Deserialize)]
struct EmbedMeta {
    dim: usize,
    #[serde(default)]
    prefixes: bool,
    /// поле принимается ради совместимости embed_meta.json, но не читается.
    #[allow(dead_code)]
    #[serde(default)]
    model: String,
    /// Усечение экспортёра: 0/нет → дефолт MAX_LEN.
    #[serde(default)]
    max_len: usize,
    /// sha256 модели (ключ кеша embed-индекса; экспортёр весов).
    #[serde(default)]
    sha256_model: String,
    /// Фикс. оси статического экспорта: под cargo feature `coreml`
    /// рантайм грузит такую модель (усечение/паддинг всегда до seq,
    /// батч нарезкой/добивкой до batch). Без фичи — игнорируется
    /// (дефолтный путь бит-в-бит). None — динамический граф.
    #[serde(default)]
    static_shapes: Option<StaticShapes>,
}

/// static_shapes из embed_meta.json (экспортёр: --static-shapes B S).
#[derive(Debug, Deserialize)]
struct StaticShapes {
    /// None — ось batch динамическая (вариант H2).
    batch: Option<usize>,
    seq: usize,
}

pub struct TextEmbed {
    /// ort rc.9: Session::run требует &mut — контракт encode(&self)
    /// (задание волны) держим через interior mutability; бонус —
    /// потокобезопасность для python-слота.
    session: std::sync::Mutex<ort::session::Session>,
    tokenizer: Tokenizer,
    dim: usize,
    prefixes: bool,
    max_len: usize,
    model_sha: String,
    /// Статические оси (batch, seq); None у динамического графа.
    static_shapes: Option<StaticShapes>,
    /// Фактический execution provider ("cpu" | "coreml").
    ep: &'static str,
}

impl TextEmbed {
    /// Загрузить энкодер из каталога весов WeightStore.
    ///
    /// Конвейер: manifest.json → sha256-integrity (latent.rs, бесплатно)
    /// → ort-сессия через ОБЩИЙ синглтон Environment (inference.rs: ort
    /// допускает одну на процесс — вторую НЕ создавать) → tokenizer.json
    /// (усечение max_len сайдкара/дефолт 512; паддинг BatchLongest на
    /// лету) → сайдкар
    /// embed_meta.json (dim, prefixes).
    pub fn load(weights_dir: &Path) -> Result<Self> {
        let store = WeightStore::load(weights_dir)?;
        let model_path = store.model_path(MANIFEST_MODEL_KEY)?;
        if !store.weights_ready(MANIFEST_MODEL_KEY) {
            return Err(Error::weights_missing(format!(
                "the model {MANIFEST_MODEL_KEY:?} is not kind=onnx"
            )));
        }
        // EP: дефолт — CPU (см. ловушку ниже). BRAIN_RT_EP=coreml — под
        // cargo feature `coreml` честная попытка CoreML EP; при отказе —
        // автооткат на CPU (факт отката виден через ep()).
        let want_coreml = matches!(std::env::var("BRAIN_RT_EP").as_deref(), Ok("coreml"));
        #[cfg(not(feature = "coreml"))]
        let _ = want_coreml;
        // mut нужен только под feature `coreml` (ветка ниже переприсваивает);
        // без фичи lint подавлен точечно.
        #[cfg_attr(not(feature = "coreml"), allow(unused_mut))]
        let mut chosen: Option<ort::session::Session> = None;
        #[cfg_attr(not(feature = "coreml"), allow(unused_mut))]
        let mut ep: &'static str = "cpu";
        #[cfg_attr(not(feature = "coreml"), allow(unused_mut))]
        let mut coreml_err = String::new();

        #[cfg(feature = "coreml")]
        if want_coreml {
            let r = ort::session::Session::builder(crate::inference::env()?).and_then(|b| {
                b.with_no_environment_execution_providers()?
                    .with_execution_providers([
                        ort::ep::CoreML::default().with_subgraphs(true).build(),
                        ort::ep::CPU::default().build(),
                    ])?
                    .commit_from_file(&model_path)
            });
            match r {
                Ok(s) => {
                    chosen = Some(s);
                    ep = "coreml";
                }
                Err(e) => coreml_err = format!("{e}"),
            }
        }
        let session = match chosen {
            Some(s) => s,
            None => ort::session::Session::builder(crate::inference::env()?)
                .and_then(|b| {
                    // macOS-ловушка (живой прогон): ort api-22 по
                    // дефолту ставит EP-selection MaxEfficiency и движок
                    // сам цепляет CoreML, который валится на dynamic
                    // seq-шейпах ствола («Unable to compute the
                    // prediction», error -1). Канон локального harness —
                    // CPU: детерминированный паритет с fp32-каноном
                    // (эталонные векторы считаются в fp32).
                    b.with_auto_device(ort::session::builder::AutoDevicePolicy::PreferCPU)?
                        .with_no_environment_execution_providers()?
                        .with_execution_providers([ort::ep::CPU::default().build()])?
                        .commit_from_file(&model_path)
                })
                .map_err(|e| {
                    if coreml_err.is_empty() {
                        Error::env_onnx(format!("ort session: {e}"))
                    } else {
                        Error::env_onnx(format!(
                            "the ort session: the CoreML EP refused \
                                 ({coreml_err}); CPU: {e}"
                        ))
                    }
                })?,
        };

        let tok_path = weights_dir.join("tokenizer.json");
        if !tok_path.is_file() {
            return Err(Error::weights_missing(format!(
                "tokenizer.json is not found: {}",
                tok_path.display()
            )));
        }
        let mut tokenizer = Tokenizer::from_file(&tok_path)
            .map_err(|e| Error::weights_missing(format!("tokenizer: {e}")))?;

        let meta_path = weights_dir.join("embed_meta.json");
        let meta_text = std::fs::read_to_string(&meta_path)
            .map_err(|e| Error::weights_missing(format!("embed_meta.json: {e}")))?;
        let meta: EmbedMeta = serde_json::from_str(&meta_text)
            .map_err(|e| Error::weights_missing(format!("embed_meta.json parsing: {e}")))?;
        if meta.dim == 0 {
            return Err(Error::weights_missing("embed_meta.json: dim=0"));
        }
        // Статические оси: только под feature `coreml`
        // (дефолтная сборка их игнорирует — путь бит-в-бит).
        let static_shapes = if cfg!(feature = "coreml") {
            meta.static_shapes.filter(|st| st.seq > 0)
        } else {
            None
        };
        // Усечение: у статического графа — всегда фикс. seq; иначе
        // max_len сайдкара (B2) > дефолт MAX_LEN. Читается ДО настройки
        // tokenizer — truncation-параметры зависят от него.
        let max_len = static_shapes.as_ref().map_or(
            if meta.max_len > 0 {
                meta.max_len
            } else {
                MAX_LEN
            },
            |st| st.seq,
        );

        // pad_id по факту словаря (gemma/<pad>; фолбэк 0 безопасен:
        // masked-mean игнорирует паддинг-позиции по attention_mask)
        let pad_id = tokenizer.token_to_id("<pad>").unwrap_or(0);
        tokenizer
            .with_truncation(Some(TruncationParams {
                max_length: max_len,
                ..Default::default()
            }))
            .map_err(|e| Error::weights_missing(format!("tokenizer truncation: {e}")))?;
        // Статический граф: паддинг всегда до фикс. seq (Fixed), иначе
        // ort-прогон не совпадает с объявленными осями графа.
        let strategy = static_shapes
            .as_ref()
            .map_or(PaddingStrategy::BatchLongest, |st| {
                PaddingStrategy::Fixed(st.seq)
            });
        tokenizer.with_padding(Some(PaddingParams {
            strategy,
            pad_id,
            pad_token: String::from("<pad>"),
            ..Default::default()
        }));

        Ok(Self {
            session: std::sync::Mutex::new(session),
            tokenizer,
            dim: meta.dim,
            prefixes: meta.prefixes,
            max_len,
            model_sha: meta.sha256_model,
            static_shapes,
            ep,
        })
    }

    /// Фактическое усечение (сайдкар > дефолт MAX_LEN; B2).
    pub fn max_len(&self) -> usize {
        self.max_len
    }

    /// sha256 модели из сайдкара (ключ кеша; пусто у фикстур — ок).
    pub fn model_sha(&self) -> &str {
        &self.model_sha
    }

    pub fn dim(&self) -> usize {
        self.dim
    }

    /// Фактический execution provider ("cpu" | "coreml").
    pub fn ep(&self) -> &'static str {
        self.ep
    }

    /// Статические оси (batch, seq) — только под feature `coreml`
    /// (ENCODER-GPU-1); None у динамического графа.
    #[cfg(feature = "coreml")]
    pub fn static_axes(&self) -> Option<(Option<usize>, usize)> {
        self.static_shapes.as_ref().map(|st| (st.batch, st.seq))
    }

    /// Применяет ли ствол e5-префиксы (справочно для вызывающего).
    pub fn prefixes(&self) -> bool {
        self.prefixes
    }

    /// Тексты → L2-нормированные векторы [N, dim].
    ///
    /// Граф уже mean-pool + L2; идемпотентная перенормализация на всякий
    /// случай — дёшево и безопасно (квантованные/export-drift графики).
    /// Префиксы e5 (если prefixes=true) навешиваются ЗДЕСЬ (query-канон).
    pub fn encode(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let prepared: Vec<String> = if self.prefixes {
            texts
                .iter()
                .map(|t| format!("{E5_QUERY_PREFIX}{t}"))
                .collect()
        } else {
            texts.iter().map(|t| t.to_string()).collect()
        };
        let mut out: Vec<Vec<f32>> = Vec::with_capacity(prepared.len());
        // Статический граф с фикс. batch (ENCODER-GPU-1): нарезка строго
        // по B, последний чанк добивается пустыми строками с нулевой
        // маской (masked-mean их игнорирует; лишние строки отбрасываем).
        let batch_size = self
            .static_shapes
            .as_ref()
            .and_then(|st| st.batch)
            .unwrap_or(BATCH);
        for chunk in prepared.chunks(batch_size) {
            let encodings = self
                .tokenizer
                .encode_batch(chunk.to_vec(), true)
                .map_err(|e| Error::env_onnx(format!("tokenization: {e}")))?;
            let seq = encodings
                .iter()
                .map(|e| e.get_ids().len())
                .max()
                .unwrap_or(1);
            let batch = encodings.len();
            // Добивка до фикс. batch статического графа (нулевые id,
            // нулевая маска); у динамического графа rows == batch.
            let rows = batch_size.max(batch);
            let mut ids = vec![0i64; rows * seq];
            let mut mask = vec![0i64; rows * seq];
            for (i, e) in encodings.iter().enumerate() {
                for (j, id) in e.get_ids().iter().enumerate() {
                    ids[i * seq + j] = *id as i64;
                }
                for (j, m) in e.get_attention_mask().iter().enumerate() {
                    mask[i * seq + j] = *m as i64;
                }
            }
            let input = ort::value::Tensor::from_array(([rows, seq], ids))
                .map_err(|e| Error::env_onnx(format!("tensor input_ids: {e}")))?;
            let amask = ort::value::Tensor::from_array(([rows, seq], mask))
                .map_err(|e| Error::env_onnx(format!("tensor attention_mask: {e}")))?;
            let mut session = self
                .session
                .lock()
                .map_err(|_| Error::tool("session lock poisoned"))?;
            let outputs = session
                .run(ort::inputs![
                    "input_ids" => input,
                    "attention_mask" => amask,
                ])
                .map_err(|e| Error::env_onnx(format!("run: {e}")))?;
            // outputs заимствует сессию до конца чанка — lock живёт здесь
            let emb = outputs["embeddings"]
                .try_extract_array::<f32>()
                .map_err(|e| Error::env_onnx(format!("extract: {e}")))?;
            let shape = emb.shape();
            if shape.len() != 2 || shape[0] < batch {
                return Err(Error::env_onnx(format!(
                    "the output shape {:?} is not [batch, dim]",
                    shape
                )));
            }
            let dim = shape[1];
            for (i, input) in chunk.iter().enumerate() {
                let mut row: Vec<f32> = emb.iter().skip(i * dim).take(dim).cloned().collect();
                normalize_row(&mut row, input)?;
                out.push(row);
            }
        }
        Ok(out)
    }
}

/// L2-normalize one embedding row in place. A zero (degenerate) row cannot
/// be normalized and would poison every cosine score and sort downstream,
/// so it is a `TOOL_FAILED` naming the input.
fn normalize_row(row: &mut [f32], input: &str) -> Result<()> {
    let norm: f32 = row.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm <= 1e-9 {
        return Err(Error::tool(format!(
            "the encoder returned a zero (degenerate) embedding for the input {input:?}"
        )));
    }
    for v in row.iter_mut() {
        *v /= norm;
    }
    Ok(())
}

/// Всегда-собираемая граница `encoder::TextEncoder` (см. crate::encoder):
/// индексы `text_index`/`embed_index` принимают любой энкодер и не зависят
/// от `embed`/ONNX. Делегирует ингерент-методам — поведение то же.
impl crate::encoder::TextEncoder for TextEmbed {
    fn encode(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        TextEmbed::encode(self, texts)
    }

    fn dim(&self) -> usize {
        TextEmbed::dim(self)
    }
}

/// Результат команды `embed` CLI: размер вектора + вектор на непустую
/// строку входа (порядок строк сохранён).
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct EmbedOut {
    pub dim: usize,
    pub vectors: Vec<Vec<f32>>,
}

/// Публичная детерминированная фикстура весов: tests/fixtures/
/// embed_tiny.onnx (dim=32) + честный manifest → временный weights-dir.
/// Для интеграционных тестов (демон, индексы) без настоящих весов.
pub fn fixture_weights_dir(prefixes: bool) -> Result<std::path::PathBuf> {
    let dir = std::env::temp_dir().join(format!(
        "brain-rt-embed-{}-{}-{}",
        if prefixes { "pref" } else { "nop" },
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| Error::tool(e.to_string()))?
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).map_err(|e| Error::io(e.to_string()))?;
    let fx = |n: &str| {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(n)
    };
    let onnx = fx("embed_tiny.onnx");
    std::fs::copy(&onnx, dir.join("model.onnx")).map_err(|e| Error::io(e.to_string()))?;
    std::fs::copy(fx("embed_tiny_tokenizer.json"), dir.join("tokenizer.json"))
        .map_err(|e| Error::io(e.to_string()))?;
    let sha = crate::sha256_hex(&std::fs::read(&onnx).map_err(|e| Error::io(e.to_string()))?);
    std::fs::write(
        dir.join("manifest.json"),
        format!(
            r#"{{"schema":"brain-rt/1","version":1,
            "models":{{"text_embed":{{"kind":"onnx",
            "file":"model.onnx","sha256":"{sha}"}}}}}}"#
        ),
    )
    .map_err(|e| Error::io(e.to_string()))?;
    std::fs::write(
        dir.join("embed_meta.json"),
        format!(
            r#"{{"model":"tiny-fixture","dim":32,
            "kind":"tiny","prefixes":{},"pooling":"mean"}}"#,
            prefixes
        ),
    )
    .map_err(|e| Error::io(e.to_string()))?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::normalize_row;
    use super::*;

    /// The `BRAIN_RT_EP` environment variable is process-global: the test
    /// that flips it must not run while a test that compares exact float
    /// values builds its session (CoreML yields slightly different floats
    /// than CPU). Every test below that touches either side holds this.
    static EP_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Диагностика на настоящих весах оператора (только чтение):
    /// `cargo test -p brain-rt --release encode_real -- --ignored --nocapture`.
    /// Каталог весов задаётся переменной BRAIN_RT_WEIGHTS_DIR.
    #[test]
    #[ignore = "нужны настоящие веса: BRAIN_RT_WEIGHTS_DIR=<weights-dir>"]
    fn encode_real_sequence_of_short_texts() {
        let Ok(home) = std::env::var("BRAIN_RT_WEIGHTS_DIR") else {
            eprintln!("BRAIN_RT_WEIGHTS_DIR не задан — пропуск");
            return;
        };
        let dir = std::path::PathBuf::from(home);
        if !dir.join("model.onnx").is_file() {
            eprintln!("весов нет — пропуск");
            return;
        }
        let started = std::time::Instant::now();
        let te = TextEmbed::load(&dir).expect("загрузка энкодера");
        eprintln!(
            "load: {:?} dim {} max_len {}",
            started.elapsed(),
            te.dim(),
            te.max_len()
        );
        for (i, text) in [
            "Тема 1.", "Раздел 1: условия, сроки и цены по теме номер 1. Доставка по городу три дня, гарантия два года, предоплата 50 процентов.",
            "Тема 2.", "Раздел 2: условия, сроки и цены по теме номер 2. Доставка по городу три дня, гарантия два года, предоплата 50 процентов.",
            "Тема 3.", "Доставка и оплата.", "Доставка.",
        ].iter().enumerate() {
            let at = std::time::Instant::now();
            match te.encode(&[text]) {
                Ok(vectors) => eprintln!("#{i} ok {:?} dim {} first {:.4}", at.elapsed(), vectors[0].len(), vectors[0][0]),
                Err(error) => eprintln!("#{i} ERR {:?}: {error}", at.elapsed()),
            }
        }
        // один батч из всех семи — как зовёт мозг
        let all = te.encode(&[
            "Тема 1.",
            "Раздел 1: x",
            "Тема 2.",
            "Раздел 2: y",
            "Тема 3.",
            "Доставка и оплата.",
            "Доставка.",
        ]);
        eprintln!("батч 7: {:?}", all.map(|v| v.len()));
    }

    /// ══ ДЕТЕРМИНИРОВАННАЯ ФИКССТУРА (паттерн router_tiny.onnx) ══
    /// Генератор tests/fixtures/gen_embed_fixture.py (torch) и ЭТОТ
    /// тест независимо вычисляют веса по ОДНОЙ формуле:
    ///   W_emb[i][j]  = ((i*31 + j*17) % 13 - 6) / 7.0   (vocab 32, d 16)
    ///   W_proj[o][i] = ((o*29 + i*11) % 19 - 9) / 11.0  (Linear 16 → 32)
    ///   b[o]         = ((o*7) % 5 - 2) / 13.0
    /// Граф: embed → linear → mean-pool по маске → L2. Токены char-level:
    ///   <pad>=0 <unk>=1 'a'..'z'=2..27 ' '=28 '.'=29 '-'=30 ','=31
    // константа формулы весов (см. шапку), в коде не читается
    #[allow(dead_code)]
    const VOCAB: usize = 32;
    const D_IN: usize = 16;
    const D_OUT: usize = 32;

    fn w_emb(i: usize, j: usize) -> f32 {
        (((i * 31 + j * 17) % 13) as i32 - 6) as f32 / 7.0
    }
    fn w_proj(o: usize, i: usize) -> f32 {
        (((o * 29 + i * 11) % 19) as i32 - 9) as f32 / 11.0
    }
    fn b_proj(o: usize) -> f32 {
        (((o * 7) % 5) as i32 - 2) as f32 / 13.0
    }

    fn char_id(c: char) -> usize {
        match c {
            'a'..='z' => 2 + (c as usize - 'a' as usize),
            ' ' => 28,
            '.' => 29,
            '-' => 30,
            ',' => 31,
            _ => 1, // <unk> (генератор маппит всё вне словаря в unk)
        }
    }

    /// numpy-зеркало графа ВРУЧНУЮ (независимо от ort): честный расчёт.
    fn hand_expected(text: &str, max_len: usize) -> Vec<f32> {
        let ids: Vec<usize> = text.chars().take(max_len).map(char_id).collect();
        assert!(!ids.is_empty(), "пустой текст не тестируем");
        let mut acc = [0f32; D_OUT];
        for &id in &ids {
            for (o, slot) in acc.iter_mut().enumerate() {
                let mut y = b_proj(o);
                for i in 0..D_IN {
                    y += w_emb(id, i) * w_proj(o, i);
                }
                *slot += y;
            }
        }
        let n = ids.len() as f32;
        let norm: f32 = acc.iter().map(|v| (v / n) * (v / n)).sum::<f32>().sqrt();
        acc.iter().map(|v| v / n / norm).collect()
    }

    fn fixture(name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
    }

    /// Собрать weights-dir: фикстуры + честный manifest + сайдкар.
    fn weights_dir(prefixes: bool) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "brain-rt-embed-{}-{}-{}",
            if prefixes { "pref" } else { "nop" },
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let onnx = fixture("embed_tiny.onnx");
        std::fs::copy(&onnx, dir.join("model.onnx")).unwrap();
        std::fs::copy(
            fixture("embed_tiny_tokenizer.json"),
            dir.join("tokenizer.json"),
        )
        .unwrap();
        let sha = crate::sha256_hex(&std::fs::read(&onnx).unwrap());
        std::fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{"schema":"brain-rt/1","version":1,
                "models":{{"text_embed":{{"kind":"onnx",
                "file":"model.onnx","sha256":"{sha}"}}}}}}"#
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("embed_meta.json"),
            format!(
                r#"{{"model":"tiny-fixture","dim":{D_OUT},
                "kind":"tiny","prefixes":{},"pooling":"mean"}}"#,
                prefixes
            ),
        )
        .unwrap();
        dir
    }

    /// Статический weights-dir: фикстура с ФИКС. осями
    /// [2,16] + сайдкар со static_shapes. Генератор
    /// tests/fixtures/gen_embed_fixture_static.py (torch), формула весов
    /// та же, что embed_tiny.onnx.
    #[cfg(feature = "coreml")]
    fn static_weights_dir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "brain-rt-embed-static-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let onnx = fixture("embed_tiny_static_b2s16.onnx");
        std::fs::copy(&onnx, dir.join("model.onnx")).unwrap();
        std::fs::copy(
            fixture("embed_tiny_tokenizer.json"),
            dir.join("tokenizer.json"),
        )
        .unwrap();
        let sha = crate::sha256_hex(&std::fs::read(&onnx).unwrap());
        std::fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{"schema":"brain-rt/1","version":1,
                "models":{{"text_embed":{{"kind":"onnx",
                "file":"model.onnx","sha256":"{sha}"}}}}}}"#
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("embed_meta.json"),
            format!(
                r#"{{"model":"tiny-fixture-static","dim":{D_OUT},
                "kind":"tiny","prefixes":false,"pooling":"mean",
                "max_len":16,
                "static_shapes":{{"batch":2,"seq":16}}}}"#
            ),
        )
        .unwrap();
        dir
    }

    /// Статическая модель (только feature coreml): паддинг всегда до
    /// фикс. seq, нарезка/добивка батча до B, векторы == формуле весов
    /// (паддинг по маске на результат не влияет).
    #[cfg(feature = "coreml")]
    #[test]
    fn static_model_fixed_axes_chunking_and_padding() {
        let _ep = EP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = static_weights_dir();
        let te = TextEmbed::load(&dir).unwrap();
        assert_eq!(te.static_axes(), Some((Some(2), 16)));
        assert_eq!(te.max_len(), 16);
        // 5 текстов → чанки 2+2+1 (последний добит пустой строкой с
        // нулевой маской); длиннее 16 символов усекаются.
        let texts = [
            "ab",
            "hello world!",
            "xyzzy",
            "a b c d e f g h i j k",
            "short",
        ];
        let got = te.encode(&texts).unwrap();
        assert_eq!(got.len(), texts.len());
        for (i, t) in texts.iter().enumerate() {
            let want = hand_expected(t, 16);
            for (g, w) in got[i].iter().zip(want.iter()) {
                assert!((g - w).abs() < 1e-5, "text {t:?}");
            }
            let norm: f32 = got[i].iter().map(|v| v * v).sum::<f32>().sqrt();
            assert!((norm - 1.0).abs() < 1e-5);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// EP-переключение: дефолт CPU; мусор → CPU; под
    /// feature coreml BRAIN_RT_EP=coreml — сессия строится ЛИБО честный
    /// откат на CPU (факт виден в ep(), загрузка не ломается).
    /// ВНИМАНИЕ: set_var процесс-глобален — env возвращаем в конце.
    #[test]
    fn ep_env_selection_with_fallback() {
        let _ep = EP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("BRAIN_RT_EP", "cpu") };
        let dir = weights_dir(false);
        let te = TextEmbed::load(&dir).unwrap();
        assert_eq!(te.ep(), "cpu");
        unsafe { std::env::set_var("BRAIN_RT_EP", "not-an-ep") };
        let dir2 = weights_dir(false);
        let te2 = TextEmbed::load(&dir2).unwrap();
        assert_eq!(te2.ep(), "cpu");
        #[cfg(feature = "coreml")]
        {
            unsafe { std::env::set_var("BRAIN_RT_EP", "coreml") };
            let dir3 = weights_dir(false);
            let te3 = TextEmbed::load(&dir3).unwrap();
            assert!(matches!(te3.ep(), "cpu" | "coreml"), "ep = {}", te3.ep());
            let _ = std::fs::remove_dir_all(&dir3);
        }
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
        unsafe { std::env::set_var("BRAIN_RT_EP", "cpu") };
    }

    #[test]
    fn fixture_matches_hand_computed() {
        let _ep = EP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = weights_dir(false);
        let te = TextEmbed::load(&dir).unwrap();
        assert_eq!(te.dim(), D_OUT);
        assert!(!te.prefixes());
        for text in ["ab", "hello world", "quick brown fox, dog - cat.", "xyzzy"] {
            let got = te.encode(&[text]).unwrap();
            let want = hand_expected(text, MAX_LEN);
            assert_eq!(got.len(), 1);
            assert_eq!(got[0].len(), D_OUT);
            for (g, w) in got[0].iter().zip(want.iter()) {
                assert!((g - w).abs() < 1e-5, "text {text:?}: got {g:?} want {w:?}");
            }
            let norm: f32 = got[0].iter().map(|v| v * v).sum::<f32>().sqrt();
            assert!((norm - 1.0).abs() < 1e-5, "norm {norm} ≠ 1.0");
        }
        // несколько текстов за раз (батч с общим паддингом)
        let texts = ["ab", "hello world", "xyzzy"];
        let got = te.encode(&texts).unwrap();
        for (i, t) in texts.iter().enumerate() {
            let want = hand_expected(t, MAX_LEN);
            for (g, w) in got[i].iter().zip(want.iter()) {
                assert!((g - w).abs() < 1e-5);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn truncation_at_max_len() {
        let _ep = EP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // дефолт усечения — 512: 700 символов усекаются до 512, но
        // 200-символьный текст проходит ЦЕЛИКОМ.
        let dir = weights_dir(false);
        let te = TextEmbed::load(&dir).unwrap();
        assert_eq!(te.max_len(), MAX_LEN);
        assert_eq!(te.max_len(), 512);
        let mid: String = std::iter::repeat_n('a', 200).collect();
        let got_mid = te.encode(&[mid.as_str()]).unwrap();
        let want_mid = hand_expected(&mid, 200); // не усечён
        for (g, w) in got_mid[0].iter().zip(want_mid.iter()) {
            assert!((g - w).abs() < 1e-5, "200 символов не усекаются при 512");
        }
        let long: String = std::iter::repeat_n('a', 700).collect();
        let got = te.encode(&[long.as_str()]).unwrap();
        let want = hand_expected(&long, 512);
        for (g, w) in got[0].iter().zip(want.iter()) {
            assert!((g - w).abs() < 1e-5);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn max_len_override_by_sidecar() {
        let _ep = EP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // экспортёр может задать своё усечение в embed_meta.json
        // (max_len=64) — рантайм уважает его поверх дефолта.
        let dir = weights_dir(false);
        let meta = std::fs::read_to_string(dir.join("embed_meta.json")).unwrap();
        let patched = meta.replace("\"dim\":32", "\"dim\":32,\"max_len\":64");
        std::fs::write(dir.join("embed_meta.json"), patched).unwrap();
        let te = TextEmbed::load(&dir).unwrap();
        assert_eq!(te.max_len(), 64);
        let long: String = std::iter::repeat_n('a', 100).collect();
        let got = te.encode(&[long.as_str()]).unwrap();
        let want = hand_expected(&long, 64);
        for (g, w) in got[0].iter().zip(want.iter()) {
            assert!((g - w).abs() < 1e-5);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn e5_prefixes_applied_by_runtime() {
        // prefixes=true → encode("ab") ≡ encode("query: ab") без префикса
        // (канон e5: query-префикс навешивается рантаймом, не оператором)
        let dir_pref = weights_dir(true);
        let dir_nop = weights_dir(false);
        let te_pref = TextEmbed::load(&dir_pref).unwrap();
        assert!(te_pref.prefixes());
        let te_nop = TextEmbed::load(&dir_nop).unwrap();
        let a = te_pref.encode(&["ab"]).unwrap();
        let b = te_nop.encode(&["query: ab"]).unwrap();
        assert_eq!(a[0].len(), b[0].len());
        for (x, y) in a[0].iter().zip(b[0].iter()) {
            assert!((x - y).abs() < 1e-6, "{x:?} vs {y:?}");
        }
        // и ≠ от encode("ab") без префикса (префикс реально влияет)
        let c = te_nop.encode(&["ab"]).unwrap();
        assert!(
            a[0].iter()
                .zip(c[0].iter())
                .any(|(x, y)| (x - y).abs() > 1e-6)
        );
        let _ = std::fs::remove_dir_all(&dir_pref);
        let _ = std::fs::remove_dir_all(&dir_nop);
    }

    #[test]
    fn empty_input_ok() {
        let dir = weights_dir(false);
        let te = TextEmbed::load(&dir).unwrap();
        assert!(te.encode(&[]).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_sha_rejected() {
        let dir = weights_dir(false);
        // битый sha256 → integrity-отказ ещё на WeightStore
        std::fs::write(
            dir.join("manifest.json"),
            r#"{"schema":"brain-rt/1","version":1,
                "models":{"text_embed":{"kind":"onnx",
                "file":"model.onnx","sha256":"deadbeef"}}}"#,
        )
        .unwrap();
        assert!(TextEmbed::load(&dir).is_err());
        // порча самих весов при честном манифесте — тот же отказ
        let dir2 = weights_dir(false);
        std::fs::write(dir2.join("model.onnx"), b"corrupted").unwrap();
        assert!(TextEmbed::load(&dir2).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    #[test]
    fn missing_pieces_rejected() {
        // нет каталога вовсе
        let nowhere = std::env::temp_dir().join("brain-rt-embed-nowhere-42");
        assert!(TextEmbed::load(&nowhere).is_err());
        // нет tokenizer.json
        let dir = weights_dir(false);
        std::fs::remove_file(dir.join("tokenizer.json")).unwrap();
        assert!(TextEmbed::load(&dir).is_err());
        // нет сайдкара embed_meta.json
        let dir2 = weights_dir(false);
        std::fs::remove_file(dir2.join("embed_meta.json")).unwrap();
        assert!(TextEmbed::load(&dir2).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    #[test]
    fn zero_norm_row_is_a_tool_failure_naming_the_input() {
        let mut zero = vec![0.0_f32; 8];
        let error =
            normalize_row(&mut zero, "the troubled line").expect_err("a zero row cannot normalize");
        assert_eq!(error.code, "TOOL_FAILED");
        assert!(
            error.message.contains("the troubled line"),
            "{}",
            error.message
        );
        // a healthy row still normalizes to unit length
        let mut ok = vec![3.0, 4.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        normalize_row(&mut ok, "fine").expect("a healthy row normalizes");
        assert!((ok[0] - 0.6).abs() < 1e-6 && (ok[1] - 0.8).abs() < 1e-6);
    }
}

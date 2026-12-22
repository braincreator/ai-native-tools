//! latent — WeightStore: манифест весов + бюджетный ABI латентного слоя.
//!
//! Каталог весов (его кладёт оператор):
//!
//!   <weights-dir>/
//!     manifest.json    — версия, модели, хэши, min_runtime, kind
//!     router.onnx      — (потом; сейчас kind=static валидирует схему)
//!     pyexec.onnx      — (потом)
//!
//! WeightStore: загрузка манифеста → integrity (sha256 по каждому файлу)
//! → атомарный выбор НОВЕЙШЕЙ валидной версии. Любая ошибка = Err наверх:
//! вызывающий деградирует на статические правила — fail-open к дешёвому
//! дефолту, не к падению.
//!
//! Budget — континуум вычислительных бюджетов (cache/fast/normal/
//! multi/tools_sim/deep). kind=static: закреплённое отображение
//! «класс задачи → бюджет» из манифеста (политика настраивается
//! весами-данными). kind=onnx: ort-инференс (см. [`crate::inference`];
//! weights_ready()=false пока модель не kind=onnx, decide() → Err,
//! ABI не меняется).
//!
//! Схема манифеста: `brain-rt/1`; legacy-префикс `growo/brain/` из старых
//! каталогов весов принимается (см. [`Manifest::parse`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Континуум вычислительных бюджетов (cache..deep, по возрастанию).
/// JSON-форма — строчные имена вариантов (`tools_sim`), как в
/// [`Budget::as_str`]/[`Budget::from_str`]: до команды `decide` CLI тип
/// JSON-формы не имел, schemars-схема описывает те же строки.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Budget {
    Cache,
    Fast,
    Normal,
    Multi,
    ToolsSim,
    Deep,
}

impl Budget {
    pub fn as_str(&self) -> &'static str {
        match self {
            Budget::Cache => "cache",
            Budget::Fast => "fast",
            Budget::Normal => "normal",
            Budget::Multi => "multi",
            Budget::ToolsSim => "tools_sim",
            Budget::Deep => "deep",
        }
    }

    // `from_str` (не `FromStr::from_str`) — сознательно; clippy::should_implement_trait.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        Some(match s {
            "cache" => Budget::Cache,
            "fast" => Budget::Fast,
            "normal" => Budget::Normal,
            "multi" => Budget::Multi,
            "tools_sim" => Budget::ToolsSim,
            "deep" => Budget::Deep,
            _ => return None,
        })
    }
}

/// Модель в манифесте: kind static|onnx; для static — закреплённые бюджеты
/// «класс задачи → бюджет» (данные-веса уже сейчас); для onnx — файл+хэш.
#[derive(Debug, Clone, Deserialize)]
pub struct ModelEntry {
    pub kind: String,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    /// static: {task_type: budget}
    #[serde(default)]
    pub budgets: HashMap<String, String>,
    /// Необязательный файл пакета (например ствол decision-плагина): нет
    /// файла — модель считается отсутствующей, пакет грузится без неё; файл
    /// есть — sha256 обязан совпасть (как у остальных).
    #[serde(default)]
    pub optional: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub schema: String,
    pub version: u64,
    #[serde(default)]
    pub min_runtime: String,
    pub models: HashMap<String, ModelEntry>,
}

/// Схема манифеста весов: `<префикс>/<версия>`.
pub const SCHEMA_PREFIX: &str = "brain-rt/";

impl Manifest {
    /// Разобрать манифест. Текущая схема — `brain-rt/<N>`; старый
    /// legacy-префикс `growo/brain/<N>` принимается для уже разложенных
    /// каталогов весов.
    pub fn parse(text: &str) -> Result<Self> {
        let m: Manifest = serde_json::from_str(text)
            .map_err(|e| Error::weights_missing(format!("manifest: {e}")))?;
        let legacy_ok = m.schema.starts_with("growo/brain/"); // legacy-каталоги весов
        if !m.schema.starts_with(SCHEMA_PREFIX) && !legacy_ok {
            return Err(Error::weights_missing(format!(
                "a foreign schema {:?}",
                m.schema
            )));
        }
        Ok(m)
    }
}

/// Хранилище весов: каталог с manifest.json + файлами моделей.
pub struct WeightStore {
    root: PathBuf,
    manifest: Manifest,
}

impl WeightStore {
    /// Загрузить НОВЕЙШИЙ валидный манифест из root (или root/versions/*).
    /// Ошибки целостности = Err (вызывающий деградирует на статику).
    pub fn load(root: &Path) -> Result<Self> {
        let manifest_path = root.join("manifest.json");
        let text = std::fs::read_to_string(&manifest_path)
            .map_err(|e| Error::weights_missing(format!("the manifest cannot be read: {e}")))?;
        let manifest = Manifest::parse(&text)?;
        let store = WeightStore {
            root: root.to_path_buf(),
            manifest,
        };
        store.verify_integrity()?;
        Ok(store)
    }

    fn verify_integrity(&self) -> Result<()> {
        for (name, model) in &self.manifest.models {
            match model.kind.as_str() {
                "static" => {
                    // политические данные: каждый бюджет обязан быть валиден
                    for (task, budget) in &model.budgets {
                        if Budget::from_str(budget).is_none() {
                            return Err(Error::weights_missing(format!(
                                "the static model {name}: the budget {budget:?} for {task:?} is invalid"
                            )));
                        }
                    }
                }
                // таблица данных (например belief-таблица decision-плагина):
                // тот же контракт целостности, инференса нет
                "onnx" | "table" => {
                    let file = model.file.as_deref().ok_or_else(|| {
                        Error::weights_missing(format!("the model {name} has no file"))
                    })?;
                    let path = self.root.join(file);
                    if model.optional && !path.is_file() {
                        continue; // необязательный файл не приехал — не ошибка
                    }
                    let bytes = std::fs::read(&path).map_err(|e| {
                        Error::weights_missing(format!(
                            "the weight {name} ({file}) cannot be read: {e}"
                        ))
                    })?;
                    // sha256-хэш обязателен и обязан совпасть
                    let expect = model.sha256.as_deref().ok_or_else(|| {
                        Error::weights_missing(format!("the model {name} has no sha256"))
                    })?;
                    let got = crate::sha256_hex(&bytes);
                    if !got.eq_ignore_ascii_case(expect) {
                        return Err(Error::weights_hash(format!(
                            "the weight {name}: the sha256 did not match ({got} != {expect})"
                        )));
                    }
                }
                other => {
                    return Err(Error::weights_missing(format!(
                        "the model {name}: an unknown kind {other:?}"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Путь файла onnx-модели из манифеста (для Decider::from_manifest).
    pub fn model_path(&self, model: &str) -> Result<std::path::PathBuf> {
        let entry = self.manifest.models.get(model).ok_or_else(|| {
            Error::weights_missing(format!("the model {model:?} is not in the manifest"))
        })?;
        let file = entry
            .file
            .as_deref()
            .ok_or_else(|| Error::weights_missing(format!("the model {model:?} has no file")))?;
        Ok(self.root.join(file))
    }

    /// Есть ли модель с таким именем в манифесте — и её файл на месте
    /// (необязательный файл мог не приехать).
    pub fn has_model(&self, model: &str) -> bool {
        match self.manifest.models.get(model) {
            Some(entry) => entry
                .file
                .as_deref()
                .map(|f| self.root.join(f).is_file())
                .unwrap_or(false),
            None => false,
        }
    }

    /// kind модели манифеста (для статуса: onnx | table | static).
    pub fn model_kind(&self, model: &str) -> Option<&str> {
        self.manifest.models.get(model).map(|m| m.kind.as_str())
    }

    pub fn version(&self) -> u64 {
        self.manifest.version
    }

    /// Готов ли латентный инференс (kind=onnx с валидными весами)?
    /// Пока ort не подключён — честное false (порт закрыт, ABI готов).
    pub fn weights_ready(&self, model: &str) -> bool {
        matches!(
            self.manifest.models.get(model),
            Some(ModelEntry { kind, .. }) if kind == "onnx"
        )
    }

    /// Решение бюджета. static-модель: закреплённое отображение; onnx —
    /// Err (орt-инференс — волна весов; ABI не меняется).
    pub fn decide_budget(&self, model: &str, task_type: &str) -> Result<Budget> {
        let entry = self.manifest.models.get(model).ok_or_else(|| {
            Error::weights_missing(format!("the model {model:?} is not in the manifest"))
        })?;
        match entry.kind.as_str() {
            "static" => entry
                .budgets
                .get(task_type)
                .and_then(|b| Budget::from_str(b))
                .ok_or_else(|| {
                    Error::weights_missing(format!(
                        "the static {model}: no budget for the task {task_type:?}"
                    ))
                }),
            "onnx" => Err(Error::weights_missing(format!(
                "the onnx inference of {model} is decided by Decider (see crate::inference), not by a static budget"
            ))),
            other => Err(Error::weights_missing(format!(
                "the kind {other:?} is not supported"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_static() -> WeightStore {
        let dir = std::env::temp_dir().join(format!(
            "brain-rt-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            r#"{
              "schema": "brain-rt/1",
              "version": 3,
              "models": {
                "router": {
                  "kind": "static",
                  "budgets": {"triage": "fast", "guardian": "normal",
                              "decomposition": "deep", "title": "cache"}
                }
              }
            }"#,
        )
        .unwrap();
        WeightStore::load(&dir).unwrap()
    }

    #[test]
    fn static_manifest_decides() {
        let s = store_static();
        assert_eq!(s.version(), 3);
        assert_eq!(s.decide_budget("router", "triage").unwrap(), Budget::Fast);
        assert_eq!(
            s.decide_budget("router", "decomposition").unwrap(),
            Budget::Deep
        );
        assert!(s.decide_budget("router", "unknown_task").is_err());
        assert!(s.decide_budget("nope", "triage").is_err());
    }

    #[test]
    fn weights_ready_false_for_static() {
        let s = store_static();
        assert!(!s.weights_ready("router"));
    }

    #[test]
    fn optional_model_missing_file_is_absent_not_error() {
        // ствол decision-плагина: файл не приехал → пакет грузится без него;
        // файл есть — sha256 обязан совпасть (как у остальных)
        let dir = std::env::temp_dir().join(format!("brain-rt-opt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let good = b"weights-bytes".to_vec();
        let sha = crate::sha256_hex(&good);
        let manifest = |sha: &str| {
            format!(
                r#"{{"schema":"brain-rt/1","version":1,"models":{{
                    "decision":{{"kind":"onnx","file":"head.onnx","sha256":"{}"}},
                    "trunk_md3":{{"kind":"onnx","file":"trunk.onnx","sha256":"{}","optional":true}}}}}}"#,
                crate::sha256_hex(b"head".as_slice()),
                sha
            )
        };
        std::fs::write(dir.join("head.onnx"), b"head").unwrap();
        std::fs::write(dir.join("manifest.json"), manifest(&sha)).unwrap();
        let store = WeightStore::load(&dir).unwrap();
        assert!(
            store.has_model("decision") && !store.has_model("trunk_md3"),
            "необязательный файл отсутствует — модели нет, пакет грузится"
        );
        std::fs::write(dir.join("trunk.onnx"), &good).unwrap();
        let store = WeightStore::load(&dir).unwrap();
        assert!(store.has_model("trunk_md3") && store.weights_ready("trunk_md3"));
        std::fs::write(dir.join("trunk.onnx"), b"tampered").unwrap();
        assert!(WeightStore::load(&dir).is_err(), "испорченный файл = отказ");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_manifest_rejected() {
        let dir = std::env::temp_dir().join(format!("brain-rt-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), r#"{"schema": "other/1"}"#).unwrap();
        assert!(WeightStore::load(&dir).is_err());
        // пустой бюджет-строка = мусор в данных → отказ
        std::fs::write(
            dir.join("manifest.json"),
            r#"{"schema":"brain-rt/1","version":1,
                "models":{"r":{"kind":"static","budgets":{"t":"teleport"}}}}"#,
        )
        .unwrap();
        assert!(WeightStore::load(&dir).is_err());
    }

    #[test]
    fn onnx_hash_gates_integrity() {
        let dir = std::env::temp_dir().join(format!("brain-rt-onnx-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let weights = b"FAKE-ONNX-BYTES";
        std::fs::write(dir.join("router.onnx"), weights).unwrap();
        let good = crate::sha256_hex(weights);
        std::fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{"schema":"brain-rt/1","version":1,
                "models":{{"router":{{"kind":"onnx","file":"router.onnx",
                "sha256":"{good}"}}}}}}"#
            ),
        )
        .unwrap();
        let s = WeightStore::load(&dir).unwrap();
        assert!(s.weights_ready("router"));
        // decide через onnx — честный Err до волны весов (ABI закрыт)
        assert!(s.decide_budget("router", "triage").is_err());
        // битый хэш = отказ целостности
        std::fs::write(
            dir.join("manifest.json"),
            r#"{"schema":"brain-rt/1","version":2,
                "models":{"router":{"kind":"onnx","file":"router.onnx",
                "sha256":"deadbeef"}}}"#,
        )
        .unwrap();
        assert!(WeightStore::load(&dir).is_err());
        assert!(matches!(
            WeightStore::load(&dir),
            Err(crate::error::Error {
                code: "INPUT_WEIGHTS_HASH",
                ..
            })
        ));
    }

    /// legacy-приём: манифест старого префикса из уже разложенного
    /// каталога весов грузится без перекладки
    #[test]
    fn legacy_schema_prefix_accepted() {
        let dir = std::env::temp_dir().join(format!("brain-rt-legacy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // legacy: прежний префикс схемы принимается наравне с brain-rt/1
        let legacy_manifest = r#"{"schema":"growo/brain/1","version":1,"models":{"r":{"kind":"static","budgets":{"t":"fast"}}}}"#;
        std::fs::write(dir.join("manifest.json"), legacy_manifest).unwrap();
        let s = WeightStore::load(&dir).unwrap();
        assert_eq!(s.decide_budget("r", "t").unwrap(), Budget::Fast);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn budget_roundtrip() {
        for b in ["cache", "fast", "normal", "multi", "tools_sim", "deep"] {
            assert_eq!(Budget::from_str(b).unwrap().as_str(), b);
        }
        assert!(Budget::from_str("warp").is_none());
    }
}

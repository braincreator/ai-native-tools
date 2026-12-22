//! inference — ONNX-инференс: Decider (классификатор бюджета) и
//! OnnxModel (общий бегунок f32-голов).
//!
//! Полный конвейер: manifest → sha256-integrity (WeightStore) →
//! ort-сессия → decide(). Веса любого происхождения встают в готовый
//! ABI БЕЗ правок кода — фиксируется тестом на детерминированной
//! фикстуре (tests/fixtures/router_tiny.onnx, linear 4→6 с заданными
//! весами: feats[0]→class 2 normal, feats[1]→class 5 deep).
//!
//! Контракт Decider: вход — вектор фич латентного состояния (N float32,
//! форма задаётся моделью), выход — (бюджет cache..deep, confidence
//! softmax top-1). Классы соответствуют Budget-континууму по порядку.

use std::path::Path;

use crate::error::{Error, Result};
use crate::latent::{Budget, WeightStore};

static ENV: std::sync::OnceLock<ort::environment::Environment> = std::sync::OnceLock::new();

/// ort допускает ОДНУ Environment на процесс (init().build() повторно —
/// ошибка); синглтон переиспользуется всеми Decider'ами и TextEmbed
/// (НЕ создавать вторую Environment — переиспользовать эту).
pub(crate) fn env() -> Result<&'static ort::environment::Environment> {
    if let Some(e) = ENV.get() {
        return Ok(e);
    }
    let built = ort::environment::init()
        .build()
        .map_err(|e| Error::env_onnx(format!("ort env: {e}")))?;
    // Ok(...get()): если гонка — второй set() бездействует, а get() вернёт
    // победивший Environment; None после успешного set() не бывает
    let _ = ENV.set(built);
    Ok(ENV.get().unwrap())
}

pub struct Decider {
    session: ort::session::Session,
    /// входная размерность; узнаётся первым прогоном (Outlet без паблик-dim)
    input_dim: Option<usize>,
    n_classes: usize,
}

impl Decider {
    /// Загрузить ONNX-модель напрямую (путь).
    pub fn load(path: &Path) -> Result<Self> {
        let session = ort::session::Session::builder(env()?)
            .and_then(|mut b| b.commit_from_file(path))
            .map_err(|e| Error::env_onnx(format!("ort session: {e}")))?;
        Ok(Self {
            session,
            input_dim: None,
            n_classes: 0,
        })
    }

    /// Из манифеста WeightStore: integrity уже проверен при load стора.
    pub fn from_manifest(store: &WeightStore, model: &str) -> Result<Self> {
        if !store.weights_ready(model) {
            return Err(Error::weights_missing(format!(
                "the model {model:?} is not kind=onnx (weights_ready=false)"
            )));
        }
        // путь файла достаём повторной проверкой манифеста через API стора
        let path = store.model_path(model)?;
        Self::load(&path)
    }

    /// Инференс: фичи → (бюджет argmax-класса, softmax top-1).
    pub fn decide(&mut self, feats: &[f32]) -> Result<(Budget, f64)> {
        let dim = self.input_dim.unwrap_or(feats.len());
        let feats: Vec<f32> = if feats.len() == dim {
            feats.to_vec()
        } else {
            // паддинг/обрезка под вход модели (латент-вектор контура)
            let mut v = vec![0.0f32; dim];
            for (i, x) in feats.iter().take(dim).enumerate() {
                v[i] = *x;
            }
            v
        };
        let input = ort::value::Tensor::from_array(([1usize, dim], feats))
            .map_err(|e| Error::env_onnx(format!("tensor: {e}")))?;
        let outputs = self
            .session
            .run(ort::inputs!["feats" => input])
            .map_err(|e| Error::env_onnx(format!("run: {e}")))?;
        let logits = outputs["logits"]
            .try_extract_array::<f32>()
            .map_err(|e| Error::env_onnx(format!("extract: {e}")))?;
        let flat: Vec<f32> = logits.iter().cloned().collect::<Vec<f32>>();
        // запоминаем формы после первого успешного прогона
        self.input_dim = Some(dim);
        if self.n_classes == 0 {
            self.n_classes = flat.len();
        }
        let max = flat.iter().cloned().fold(f32::MIN, f32::max);
        let exps: Vec<f64> = flat.iter().map(|&v| ((v - max) as f64).exp()).collect();
        let sum: f64 = exps.iter().sum();
        // max_by unwrap: NaN в логитах не даёт Ordering::Less сравниться —
        // f32::partial_cmp возвращает None только на NaN; список непуст и
        // max_by всегда возвращает Some для непустого итератора
        let (best, _) = flat
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
            .ok_or_else(|| Error::env_onnx("an empty output"))?;
        let budget = Budget::from_str(CLASSES.get(best).copied().unwrap_or("normal"))
            .ok_or_else(|| Error::env_onnx(format!("the class {best} is outside the continuum")))?;
        Ok((budget, exps[best] / sum))
    }
}

/// OnnxModel — сессия с именованными входами/выходами f32: общий бегунок
/// голов (decision и другие). CPU-канон TextEmbed (CoreML на
/// dynamic-шейпах падает), intra-op = 2 потока: крошечная модель не
/// должна душить машину.
pub struct OnnxModel {
    session: ort::session::Session,
}

impl OnnxModel {
    pub fn from_file(path: &Path) -> Result<Self> {
        let session = Self::builder()?
            .commit_from_file(path)
            .map_err(|e| Error::env_onnx(format!("ort session: {e}")))?;
        Ok(Self { session })
    }

    /// Из байтов в памяти (вшитая модель или пакет плагина).
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let session = Self::builder()?
            .commit_from_memory(bytes)
            .map_err(|e| Error::env_onnx(format!("ort session (memory): {e}")))?;
        Ok(Self { session })
    }

    fn builder() -> Result<ort::session::builder::SessionBuilder> {
        // шаг за шагом: ort-typed Error<SessionBuilder> ≠ Error<()> — в одну
        // цепочку and_then их не сложить, переводим в строку на каждом шаге
        let mut b = ort::session::Session::builder(env()?)
            .map_err(|e| Error::env_onnx(format!("ort builder: {e}")))?;
        b = b
            .with_auto_device(ort::session::builder::AutoDevicePolicy::PreferCPU)
            .map_err(|e| Error::env_onnx(format!("ort auto device: {e}")))?;
        b = b
            .with_no_environment_execution_providers()
            .map_err(|e| Error::env_onnx(format!("ort ep env: {e}")))?;
        b = b
            .with_execution_providers([ort::ep::CPU::default().build()])
            .map_err(|e| Error::env_onnx(format!("ort ep: {e}")))?;
        b.with_intra_threads(2)
            .map_err(|e| Error::env_onnx(format!("ort threads: {e}")))
    }

    /// Прогон: входы (имя, форма, данные) → запрошенные выходы
    /// (имя, форма, данные). Сессия принимает один прогон одновременно
    /// (ort: run(&mut self)): вызывающий сериализует (движок держит Mutex).
    // сигнатура без type-alias — читаемее для вызывающего; clippy::type_complexity.
    #[allow(clippy::type_complexity)]
    pub fn run_f32(
        &mut self,
        inputs: &[(&str, Vec<usize>, Vec<f32>)],
        outputs: &[&str],
    ) -> Result<Vec<(String, Vec<usize>, Vec<f32>)>> {
        let mut feed: Vec<(String, ort::value::Value)> = Vec::with_capacity(inputs.len());
        for (name, shape, data) in inputs {
            let tensor = ort::value::Tensor::from_array((shape.clone(), data.clone()))
                .map_err(|e| Error::env_onnx(format!("tensor {name}: {e}")))?;
            feed.push(((*name).to_string(), tensor.into_dyn()));
        }
        let out = self
            .session
            .run(feed)
            .map_err(|e| Error::env_onnx(format!("run: {e}")))?;
        let mut got = Vec::with_capacity(outputs.len());
        for name in outputs {
            let view = out[*name]
                .try_extract_array::<f32>()
                .map_err(|e| Error::env_onnx(format!("extract {name}: {e}")))?;
            let shape = view.shape().to_vec();
            let data: Vec<f32> = view.iter().copied().collect();
            got.push(((*name).to_string(), shape, data));
        }
        Ok(got)
    }
}

/// Результат команды `decide` CLI: бюджет вычислений + уверенность top-1
/// softmax'а.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct DecideOut {
    pub budget: Budget,
    pub confidence: f64,
}

/// Порядок классов = Budget-континуум (контракт экспорта лаборатории).
pub const CLASSES: [&str; 6] = ["cache", "fast", "normal", "multi", "tools_sim", "deep"];

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/router_tiny.onnx")
    }

    #[test]
    fn fixture_decides_deterministically() {
        let mut d = Decider::load(&fixture()).unwrap();
        // веса фикстуры заданы: feats[0]=1 → класс 2 (normal)
        let (b, conf) = d.decide(&[1.0, 0.0, 0.0, 0.0]).unwrap();
        assert_eq!(b, Budget::Normal);
        assert!(conf > 0.9, "confidence {conf}");
        // feats[1]=1 → класс 5 (deep)
        let (b2, _) = d.decide(&[0.0, 1.0, 0.0, 0.0]).unwrap();
        assert_eq!(b2, Budget::Deep);
        // паддинг короткого вектора
        let (b3, _) = d.decide(&[1.0]).unwrap();
        assert_eq!(b3, Budget::Normal);
    }

    #[test]
    fn from_manifest_and_integrity() {
        // манифест с честным sha256 фикстуры
        let data = std::fs::read(fixture()).unwrap();
        let sha = crate::sha256_hex(&data);
        let dir = std::env::temp_dir().join(format!(
            "brain-rt-inf-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(fixture(), dir.join("router.onnx")).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{"schema":"brain-rt/1","version":1,
                "models":{{"router":{{"kind":"onnx","file":"router.onnx",
                "sha256":"{sha}"}}}}}}"#
            ),
        )
        .unwrap();
        let store = WeightStore::load(&dir).unwrap();
        assert!(store.weights_ready("router"));
        let mut d = Decider::from_manifest(&store, "router").unwrap();
        let (b, _) = d.decide(&[1.0, 0.0, 0.0, 0.0]).unwrap();
        assert_eq!(b, Budget::Normal);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn static_model_not_a_decider() {
        let dir = std::env::temp_dir().join(format!("brain-rt-inf-static-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            r#"{"schema":"brain-rt/1","version":1,
               "models":{"r":{"kind":"static","budgets":{"t":"fast"}}}}"#,
        )
        .unwrap();
        let store = WeightStore::load(&dir).unwrap();
        assert!(Decider::from_manifest(&store, "r").is_err());
    }
}

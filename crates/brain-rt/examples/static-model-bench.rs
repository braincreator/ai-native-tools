//! Measures the static-shape encoder: one run, the same 24 chunks of
//! 1600 characters, through the CPU dynamic graph (baseline) and three
//! CoreML static models (b1s512, b32s512, dynamic batch); prints latency
//! and RSS per phase. Needs the `coreml` feature (implies `onnx`) and
//! operator weights.
//! Run: cargo run --release -p brain-rt --features coreml --example static-model-bench

use brain_rt::embed::TextEmbed;

/// Текущий RSS процесса, KB (сэмпл по фазам; истинный пик даёт
/// /usr/bin/time -l в обёртке).
fn rss_kb() -> u64 {
    let pid = std::process::id();
    std::process::Command::new("/bin/ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

fn chunks24() -> Vec<String> {
    let mut texts = Vec::new();
    for i in 0..24 {
        let base = format!(
            "Раздел {i}: условия, сроки и цены. Доставка \
            по городу три дня, гарантия два года, предоплата 50 \
            процентов. Инженерные требования и ограничения аппаратуры, \
            регламент обслуживания, регресс и приёмка. "
        );
        let mut t = String::new();
        while t.len() < 1600 {
            t.push_str(&base);
        }
        t.truncate(1600);
        texts.push(t);
    }
    texts
}

fn bench_phase(
    name: &str,
    dir: &std::path::Path,
    ep: &str,
    texts: &[String],
    do_b32: bool,
) -> serde_json::Value {
    unsafe { std::env::set_var("BRAIN_RT_EP", ep) };
    let t = std::time::Instant::now();
    let te = match TextEmbed::load(dir) {
        Ok(te) => te,
        Err(e) => {
            return serde_json::json!({"phase": name, "load_error": e.message});
        }
    };
    let load_ms = t.elapsed().as_millis() as u64;
    let ep_fact = te.ep();
    let refs: Vec<&str> = texts.iter().map(|s| s.as_str()).collect();

    let _ = te.encode(&refs[..1]); // прогрев
    // батч 1: 8 одиночных чанков
    let mut single_ms = 0u64;
    let mut single_ok = 0usize;
    let mut single_err = String::new();
    for t in refs.iter().take(8) {
        let s = std::time::Instant::now();
        match te.encode(&[t]) {
            Ok(_) => {
                single_ms += s.elapsed().as_millis() as u64;
                single_ok += 1;
            }
            Err(e) => {
                single_err = e.message;
                break;
            }
        }
    }
    // батч 24 ×3 (краш-тест CoreML: «Unable to compute the prediction»)
    let mut b24_ms = 0u64;
    let mut b24_ok = 0usize;
    let mut b24_err = String::new();
    for _ in 0..3 {
        let s = std::time::Instant::now();
        match te.encode(&refs) {
            Ok(_) => {
                b24_ms += s.elapsed().as_millis() as u64;
                b24_ok += 1;
            }
            Err(e) => {
                b24_err = e.message;
                break;
            }
        }
    }
    // батч 32 ×1 (там, где граф его держит)
    let mut b32_ms: Option<u64> = None;
    let mut b32_err = String::new();
    if do_b32 {
        let mut refs32: Vec<&str> = refs.clone();
        for i in 24..32 {
            refs32.push(texts[i % texts.len()].as_str());
        }
        let s = std::time::Instant::now();
        match te.encode(&refs32) {
            Ok(_) => b32_ms = Some(s.elapsed().as_millis() as u64),
            Err(e) => b32_err = e.message,
        }
    }
    serde_json::json!({
        "phase": name,
        "ep_requested": ep,
        "ep_actual": ep_fact,
        "static_axes": te.static_axes(),
        "dim": te.dim(),
        "max_len": te.max_len(),
        "encoder_load_ms": load_ms,
        "single_chunk_ms_avg": if single_ok > 0 {
            serde_json::json!(single_ms / single_ok as u64)
        } else { serde_json::Value::Null },
        "single_ok_of8": single_ok,
        "single_err": single_err,
        "batch24_runs_ok": b24_ok,
        "batch24_ms_avg": if b24_ok > 0 {
            serde_json::json!(b24_ms / b24_ok as u64)
        } else { serde_json::Value::Null },
        "batch24_per_chunk_ms": if b24_ok > 0 {
            serde_json::json!((b24_ms as f64 / b24_ok as f64) / 24.0)
        } else { serde_json::Value::Null },
        "batch24_err": b24_err,
        "batch32_ms": b32_ms,
        "batch32_err": b32_err,
        "rss_kb_after_phase": rss_kb(),
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let home = std::env::var("HOME")?;
    let d = |p: &str| std::path::PathBuf::from(p.replace("$HOME", &home));
    let args: Vec<String> = std::env::args().collect();
    let baseline = args
        .get(1)
        .map(|s| d(s))
        .unwrap_or_else(|| d("$HOME/weights/text_embed"));
    let a = args
        .get(2)
        .map(|s| d(s))
        .unwrap_or_else(|| d("$HOME/weights/text_embed_static/b1s512"));
    let b = args
        .get(3)
        .map(|s| d(s))
        .unwrap_or_else(|| d("$HOME/weights/text_embed_static/b32s512"));
    let c = args
        .get(4)
        .map(|s| d(s))
        .unwrap_or_else(|| d("$HOME/weights/text_embed_static/bdyms512"));
    for dir in [&baseline, &a, &b, &c] {
        if !brain_rt::embed::weights_present(dir) {
            eprintln!("весов нет: {}", dir.display());
            std::process::exit(2);
        }
    }
    let texts = chunks24();
    let phases = vec![
        bench_phase("cpu_dynamic_baseline", &baseline, "cpu", &texts, true),
        bench_phase("coreml_static_b1s512", &a, "coreml", &texts, false),
        bench_phase("coreml_static_b32s512", &b, "coreml", &texts, true),
        bench_phase("coreml_static_bdyms512", &c, "coreml", &texts, true),
    ];
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "bench": "encoder-static",
            "chunks": 24,
            "chunk_chars": 1600,
            "phases": phases,
        }))?
    );
    Ok(())
}

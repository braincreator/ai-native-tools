//! Smoke-tests the real encoder: load a weights directory, embed a pair
//! of short texts, print dim, norm and latency, then throughput on short
//! labels and file heads. Needs the `onnx` feature and operator weights
//! ($BRAIN_RT_WEIGHTS_DIR or $HOME/weights/text_embed).
//! Run: cargo run --release -p brain-rt --example embed-smoke -- <weights_dir>

use std::path::Path;
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = match std::env::args().nth(1) {
        Some(d) => d,
        None => std::env::var("BRAIN_RT_WEIGHTS_DIR").unwrap_or_else(|_| {
            format!(
                "{}/weights/text_embed",
                std::env::var("HOME").unwrap_or_default()
            )
        }),
    };
    let dir = Path::new(&dir);
    let t = Instant::now();
    let te = brain_rt::embed::TextEmbed::load(dir)?;
    println!("load_ms {}", t.elapsed().as_millis());

    let pairs = [
        "правила перезапуска сервисов",
        "restart service rules policy",
        "семантический поиск по графу репо",
        "semantic search over repository graph",
    ];
    let t = Instant::now();
    let v = te.encode(&pairs)?;
    println!("pair_ms {}", t.elapsed().as_millis());
    for (i, (text, vec)) in pairs.iter().zip(&v).enumerate() {
        let norm: f32 = vec.iter().map(|x| x * x).sum::<f32>().sqrt();
        println!("v{i} dim={} norm={:.4} text={text:?}", vec.len(), norm);
    }
    let cos = |a: &[f32], b: &[f32]| -> f32 { a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>() };
    println!("cos(ru_restart,en_restart) {:.4}", cos(&v[0], &v[1]));
    println!("cos(ru_graph,en_graph) {:.4}", cos(&v[2], &v[3]));
    println!("cos(ru_restart,en_graph) {:.4}", cos(&v[0], &v[3]));

    // throughput: 128 коротких ярлыков батчами по 64 (модель узлов)
    let labels: Vec<String> = (0..128)
        .map(|i| format!("render_frame_{}: функция шага конвейера {}", i, i))
        .collect();
    let refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
    let t = Instant::now();
    let _ = te.encode(&refs)?;
    let dt = t.elapsed().as_secs_f64();
    println!(
        "short_128_ms {} => {}/s",
        (dt * 1000.0) as u64,
        (128.0 / dt) as u64
    );

    // throughput: 32 головы файлов ~1200 символов (модель файлов)
    let heads: Vec<String> = (0..32)
        .map(|i| {
            let base = format!(
                "src/module_{i}/proc_{i}.rs\n//! Модуль {i}: обработка кадров, \
             бюджет, очередь задач, правила перезапуска сервисов, proxy "
            );
            base.repeat(12)
        })
        .collect();
    let refs: Vec<&str> = heads.iter().map(|s| s.as_str()).collect();
    let t = Instant::now();
    let _ = te.encode(&refs)?;
    let dt = t.elapsed().as_secs_f64();
    println!(
        "head_32_ms {} => {}/s (len ~{} c)",
        (dt * 1000.0) as u64,
        (32.0 / dt) as u64,
        heads[0].len()
    );
    Ok(())
}

//! Measures TextEmbed throughput: load time and encode speed on
//! 1600-character chunk documents (prose, code and mixed). Needs the
//! `onnx` feature and operator weights ($BRAIN_RT_WEIGHTS_DIR or
//! $HOME/weights/text_embed).
use brain_rt::embed::TextEmbed;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::path::PathBuf::from(
        std::env::var("BRAIN_RT_WEIGHTS_DIR").or_else(|_| std::env::var("HOME"))?,
    )
    .join(if std::env::var("BRAIN_RT_WEIGHTS_DIR").is_ok() {
        ""
    } else {
        "weights/text_embed"
    });
    let t0 = std::time::Instant::now();
    let te = TextEmbed::load(&dir)?;
    println!(
        "load {:.1} c, dim {} max_len {}",
        t0.elapsed().as_secs_f64(),
        te.dim(),
        te.max_len()
    );
    let doc_ru: String =
        "/// Правила перезапуска сервисов: релей сообщений, песочница команд, бюджет токенов. "
            .repeat(23);
    let doc_code: String =
        "fn zeta_impl(x: f32) -> f32 { let y = x * 0.5; y + compute_weight(x) } // комментарий\n"
            .repeat(21);
    let doc = format!("src/fake.rs\n{doc_ru}{doc_code}");
    let doc: String = doc.chars().take(1600).collect();
    println!("doc chars {} ", doc.chars().count());
    for &n in &[64usize, 256, 1024] {
        let docs: Vec<String> = (0..n).map(|i| format!("{doc}{i}")).collect();
        let t = std::time::Instant::now();
        let mut ok = 0;
        for b in docs.chunks(256) {
            let refs: Vec<&str> = b.iter().map(|s| s.as_str()).collect();
            let v = te.encode(&refs)?;
            ok += v.len();
        }
        let dt = t.elapsed().as_secs_f64();
        println!("n={n}: {dt:.1} c => {:.0} мс/док", dt * 1000.0 / ok as f64);
    }
    Ok(())
}

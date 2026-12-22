//! Measures the daemon model: the per-file incremental graph cache and
//! the HTTP daemon against a one-process-per-query model, over a code
//! directory (default: the current one). Needs the `daemon` feature.
//! Run: cargo run --release -p brain-rt --example daemon-bench -- <out.json> [root]

use std::path::{Path, PathBuf};
use std::time::Instant;

use brain_rt::daemon::{self, Daemon};
use brain_rt::warpbuild;

/// Подготовка собственного tmp-корпуса бенча; ошибки записи — паника
/// по замыслу (сборка стенда не должна продолжаться с половиной корпуса).
fn mk_corpus(dir: &Path, n: usize) {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    for i in 0..n {
        std::fs::write(
            dir.join(format!("src/m{i}.py")),
            format!("import math\n\ndef fn_{i}(x):\n    return x + {i}\n\n",),
        )
        .unwrap();
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "bench_after3.json".into());
    let bench_root = std::env::args()
        .nth(2)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    // ── A. пофайловый инкрементальный кэш графа (50 файлов) ─────────────
    let dir = std::env::temp_dir().join(format!(
        "daemon-bench-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    mk_corpus(&dir, 50);
    let cache = dir.join(".brain-rt/graph_cache.json");

    let t = Instant::now();
    let (full_json, _) = warpbuild::build_graph(&dir)?;
    let full_ms = t.elapsed().as_millis() as u64;

    let t = Instant::now();
    let (j, m_cold) = warpbuild::build_graph_with_cache(&dir, Some(&cache))?;
    let cache_cold_ms = t.elapsed().as_millis() as u64;
    assert_eq!(j, full_json);

    let t = Instant::now();
    let (j, m_warm) = warpbuild::build_graph_with_cache(&dir, Some(&cache))?;
    let cache_warm_ms = t.elapsed().as_millis() as u64;
    assert_eq!(j, full_json, "тёплый rebuild изменил граф");

    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::write(dir.join("src/m7.py"), "class Renamed:\n    pass\n").unwrap();
    let t = Instant::now();
    let (j_inc1, m_inc1) = warpbuild::build_graph_with_cache(&dir, Some(&cache))?;
    let inc1_ms = t.elapsed().as_millis() as u64;
    let (full2, _) = warpbuild::build_graph(&dir)?;
    let inc1_eq_full = j_inc1 == full2;

    for i in 10..15 {
        std::fs::write(
            dir.join(format!("src/m{i}.py")),
            format!("enum E{i} {{ A{i} }}\n"),
        )
        .unwrap();
    }
    let t = Instant::now();
    let (j_inc5, m_inc5) = warpbuild::build_graph_with_cache(&dir, Some(&cache))?;
    let inc5_ms = t.elapsed().as_millis() as u64;
    let (full3, _) = warpbuild::build_graph(&dir)?;
    let inc5_eq_full = j_inc5 == full3;
    let _ = std::fs::remove_dir_all(&dir);

    // ── B. демон vs процесс-модель ──────────────────────────────────────
    // энкодер: настоящие веса оператора, если есть (unwrap: стенд без
    // весов не собрать — падаем громко)
    let wdir = std::env::var("BRAIN_RT_WEIGHTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_default();
            Path::new(&home).join("weights/text_embed")
        });
    let encoder = brain_rt::embed::weights_present(&wdir);
    let te = encoder.then(|| brain_rt::embed::TextEmbed::load(&wdir).unwrap());

    // процесс-модель (фасад-в-процессе): на каждый запрос новый
    // процесс — энкодер + граф + запрос
    let t = Instant::now();
    let q_process_ms = te
        .as_ref()
        .and_then(|te| {
            let query = "build graph of repo";
            // «холодный процесс»: load энкодера (уже загружен в te — честно
            // считаем только то, что делает новый процесс: сборка) НЕЛЬЗЯ
            // повторить без загрузки; замеряем полный путь: build + запрос.
            // Любая ошибка — замер не состоялся: 0 (не ложь о скорости).
            let root = &bench_root;
            let (gj, _) = warpbuild::build_graph(root).ok()?;
            let mut ws = brain_rt::warpsearch::WarpSearch::load(&gj).ok()?;
            let _ = ws.query(query, 3, 32);
            te.encode(&[query]).ok()?;
            Some(t.elapsed().as_millis() as u64)
        })
        .unwrap_or(0);

    // демон: один процесс, клиенты ходят HTTP
    let rt = tokio::runtime::Runtime::new()?;
    let (daemon_first_build_ms, daemon_first_query_ms, daemon_warm_query_ms, daemon_build_meta) =
        rt.block_on(async {
            let d = Daemon {
                te: encoder.then(|| brain_rt::embed::TextEmbed::load(&wdir).unwrap()),
                ..Daemon::default()
            };
            let addr = daemon::spawn_test_daemon(d).await.ok()?;
            let t = Instant::now();
            let (_, bv) = daemon::http_json(
                addr,
                "POST",
                "/build",
                &serde_json::json!({"root": bench_root}).to_string(),
            )
            .await
            .ok()?;
            let build_ms = t.elapsed().as_millis() as u64;
            let query = "build graph of repo";
            let q = serde_json::json!({"query": query, "k": 5,
                                   "mode": "hybrid"})
            .to_string();
            let t = Instant::now();
            let (_, _qv) = daemon::http_json(addr, "POST", "/query_hybrid", &q)
                .await
                .ok()?;
            let first_ms = t.elapsed().as_millis() as u64;
            let mut reps = Vec::new();
            for _ in 0..20 {
                let t = Instant::now();
                let _ = daemon::http_json(addr, "POST", "/query_hybrid", &q)
                    .await
                    .ok()?;
                reps.push(t.elapsed().as_micros() as u64);
            }
            reps.sort_unstable();
            Some((build_ms, first_ms, reps[reps.len() / 2], bv))
        })
        .ok_or("демон-часть бенча не удалась")?;

    let out = serde_json::json!({
        "date": "2026-12-02",
        "front": "daemon-bench: incremental graph + daemon vs process",
        "encoder": {"present": encoder, "dir": wdir.display().to_string()},
        "bench_root": bench_root.display().to_string(),
        "incremental_graph": {
            "corpus_files": 50,
            "full_build_ms": full_ms,
            "cache_cold_build_ms": cache_cold_ms,
            "cache_cold_rebuilt_files": m_cold.rebuilt_files,
            "cache_warm_build_ms": cache_warm_ms,
            "cache_warm_cached_files": m_warm.cached_files,
            "inc1_change_ms": inc1_ms,
            "inc1_cached": m_inc1.cached_files,
            "inc1_rebuilt": m_inc1.rebuilt_files,
            "inc1_eq_full_bitwise": inc1_eq_full,
            "inc5_change_ms": inc5_ms,
            "inc5_cached": m_inc5.cached_files,
            "inc5_rebuilt": m_inc5.rebuilt_files,
            "inc5_eq_full_bitwise": inc5_eq_full,
        },
        "daemon_vs_process": {
            "process_model_build_plus_first_query_ms": q_process_ms,
            "daemon_cold_build_ms": daemon_first_build_ms,
            "daemon_first_query_ms": daemon_first_query_ms,
            "daemon_warm_query_median_us": daemon_warm_query_ms,
            "daemon_build_meta": daemon_build_meta,
        },
    });
    std::fs::write(&out_path, serde_json::to_string_pretty(&out)? + "\n")?;
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

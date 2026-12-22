//! Гейты на реальном корпусе — запускаются вручную (ignored):
//!   `MARKUP_GATE_CORPUS=<OUT>/corpus.tsv cargo test --release -p brain-rt markup_serde_oracle_gate -- --ignored --nocapture`
//!   `MARKUP_GATE_BENCH_DIR=<каталог с bench.* и targets.json> cargo test --release -p brain-rt markup_speed_gate -- --ignored --nocapture`

use serde_json::Value;

use crate::apply::apply_markup;

fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Независимый оракул serde_json: после каждой правки JSON разбирается
/// целиком, JSONL — построчно.
#[test]
#[ignore]
fn markup_serde_oracle_gate() {
    // Секция b гейта запускает все ignored-тесты: без корпуса ручной гейт
    // пропускается (не паникует) — иначе любое окно рестарта красное.
    let Ok(tsv) = std::env::var("MARKUP_GATE_CORPUS") else {
        eprintln!(
            "the serde_json oracle: MARKUP_GATE_CORPUS is not set — the manual gate is skipped"
        );
        return;
    };
    let (mut docs, mut apps, mut refused, mut fails) = (0usize, 0usize, 0usize, 0usize);
    for line in read(&tsv).lines().skip(1) {
        let col: Vec<&str> = line.split('\t').collect();
        if col.len() < 7 || col[4] != "1" {
            continue;
        }
        let (path, lang) = (col[1], col[2]);
        if lang != "json" && lang != "jsonl" {
            continue;
        }
        let programs: Vec<Vec<Value>> = serde_json::from_str(col[6]).unwrap_or_default();
        if programs.is_empty() {
            continue;
        }
        let text = read(path);
        docs += 1;
        for prog in programs {
            match apply_markup(&text, path, &prog) {
                Ok(out) => {
                    apps += 1;
                    let ok = if lang == "json" {
                        serde_json::from_str::<Value>(&out.new_text).is_ok()
                    } else {
                        out.new_text
                            .lines()
                            .filter(|l| !l.trim().is_empty())
                            .all(|l| serde_json::from_str::<Value>(l).is_ok())
                    };
                    if !ok {
                        fails += 1;
                        eprintln!("SERDE FAIL {path}");
                    }
                }
                Err(_) => refused += 1,
            }
        }
    }
    eprintln!(
        "the serde_json oracle: documents={docs} applications_ok={apps} refused={refused} oracle_failures={fails}"
    );
    assert_eq!(fails, 0, "serde_json did not parse an edited result");
}

/// Скорость: 1 МБ реального файла каждого языка, один шаг, медиана 20 прогонов,
/// serial; линейность 4 МБ / 1 МБ ≤ 6. Числа печатает; вердикт по нагрузке
/// машины (load average > 8 → NOT_MEASURED) — в отчёте.
#[test]
#[ignore]
fn markup_speed_gate() {
    let Ok(dir) = std::env::var("MARKUP_GATE_BENCH_DIR") else {
        eprintln!("speed: MARKUP_GATE_BENCH_DIR is not set — the manual gate is skipped");
        return;
    };
    let targets: Value =
        serde_json::from_str(&read(&format!("{dir}/targets.json"))).expect("targets.json");
    let loadavg: f64 = std::process::Command::new("sysctl")
        .args(["-n", "vm.loadavg"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.split_whitespace().nth(1).and_then(|t| t.parse().ok()))
        .unwrap_or(f64::NAN);
    // (расширение файла, язык, лимит 1 МБ в мс)
    let langs = [
        ("json", "JSON", 2.0f64),
        ("jsonl", "JSONL", 2.0),
        ("html", "HTML", 5.0),
        ("svg", "XML/SVG", 5.0),
        ("css", "CSS", 5.0),
    ];
    let median = |size: &str, ext: &str| -> (f64, usize) {
        let name = format!("bench{size}.{ext}");
        let text = read(&format!("{dir}/{name}"));
        let prog = targets[&name]
            .as_array()
            .expect("program in targets.json")
            .clone();
        let mut times = Vec::new();
        let mut changed = 0usize;
        for i in 0..22 {
            if i < 2 {
                assert!(
                    apply_markup(&text, &name, &prog).is_ok(),
                    "warm-up: the step must apply"
                );
                continue;
            }
            let t = std::time::Instant::now();
            let out = apply_markup(&text, &name, &prog).expect("the step must apply");
            times.push(t.elapsed().as_secs_f64() * 1e3);
            changed = out.changed.len();
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        eprintln!(
            "    {name}: {} bytes, median {} ms, min {} ms, {changed} changed ranges",
            text.len(),
            times[times.len() / 2],
            times[0]
        );
        (times[times.len() / 2], text.len())
    };
    eprintln!("speed: the 1-minute load average at run time = {loadavg:.2}");
    for (ext, title, limit) in langs {
        let (m1, _) = median("", ext);
        let (m4, _) = median("4", ext);
        let ratio = m4 / m1;
        let pass = m1 <= limit && ratio <= 6.0;
        eprintln!(
            "speed {title:8} 1MB={m1:.3} ms (limit {limit}) | 4MB={m4:.3} ms | 4MB/1MB={ratio:.2} (limit 6.0) | {}",
            if pass {
                "within the limit"
            } else {
                "OUTSIDE THE LIMIT"
            }
        );
    }
}

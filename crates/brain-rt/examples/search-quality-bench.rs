//! Measures search quality on the golden set over a real repository:
//! the built graph, the graph with query expansion, BM25 over the text
//! corpus, and the semantic/hybrid modes when an encoder is present
//! (honest nulls without weights). The manifest builds it under the
//! `daemon` feature; the semantic modes additionally need operator weights.
//! Run: cargo run -p brain-rt --release --features daemon --example search-quality-bench -- <repo_root> <out.json>

use std::collections::HashMap;

use brain_rt::golden::{self, fixture, score};
use brain_rt::text_index::{SemanticTextIndex, TextDoc, rrf};
use brain_rt::warpbuild;
use brain_rt::warpsearch::WarpSearch;

/// Ранжирование файлов по реальному графу: токены запроса → отдельные
/// запросы; файл-ответ = source_file хитов, скор = max по токенам.
fn rank_real(ws: &mut WarpSearch, k: usize, expand: bool, decay: f64) -> Vec<Vec<String>> {
    // partial_cmp → unwrap ниже: скоры хитов конечны — порядок не None
    fixture()
        .queries
        .iter()
        .map(|q| {
            let mut best: HashMap<String, f64> = HashMap::new();
            for tok in
                q.q.split(|c: char| !c.is_alphanumeric())
                    .filter(|t| t.chars().count() >= 4)
            {
                let hits = if expand {
                    ws.query_expanded(tok, 2, k * 3, 4, decay)
                } else {
                    ws.query(tok, 2, k * 3)
                };
                for h in hits {
                    let f = h.source_file().to_string();
                    let e = best.entry(f).or_insert(0.0);
                    if h.score() > *e {
                        *e = h.score();
                    }
                }
            }
            let mut rows: Vec<(String, f64)> = best.into_iter().collect();
            rows.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap().then(a.0.cmp(&b.0)));
            rows.truncate(k);
            rows.into_iter().map(|(f, _)| f).collect()
        })
        .collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let out_path = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "bench_after5.json".into());
    let root = std::path::PathBuf::from(root);

    // 1) реальный граф репозитория (кэш вне репозитория — его файлы не трогаем)
    let cache = std::env::temp_dir().join("brain-rt-search-quality-bench-cache/graph_cache.json");
    let t0 = std::time::Instant::now();
    let (graph_json, meta) = warpbuild::build_graph_with_cache(&root, Some(&cache))?;
    let build_ms = t0.elapsed().as_millis() as u64;
    let mut ws = WarpSearch::load(&graph_json)?;
    println!(
        "граф: {} узлов, {} рёбер, build {} мс (cached {})",
        meta.nodes, meta.edges, build_ms, meta.cached_files
    );

    let expected = golden::expected();
    let g_base = score(&rank_real(&mut ws, 10, false, 0.0), &expected);
    let g_exp = score(&rank_real(&mut ws, 10, true, 0.6), &expected);
    println!(
        "graph   hit@1={:.3} hit@5={:.3} MRR={:.3}",
        g_base.hit1, g_base.hit5, g_base.mrr
    );
    println!(
        "graph_x hit@1={:.3} hit@5={:.3} MRR={:.3}",
        g_exp.hit1, g_exp.hit5, g_exp.mrr
    );

    // 2) text (BM25 по реестру)
    let t_base = score(&golden::rank_text(10), &expected);
    println!(
        "text    hit@1={:.3} hit@5={:.3} MRR={:.3}",
        t_base.hit1, t_base.hit5, t_base.mrr
    );

    let mut out = serde_json::json!({
        "front": "search-quality-bench: golden-set search metrics on a real repo",
        "date": "2026-12-02",
        "golden_queries": fixture().queries.len(),
        "corpus": "tool registry texts + code targets",
        "real_graph": {"root": root.display().to_string(),
                       "nodes": meta.nodes, "edges": meta.edges,
                       "build_ms": build_ms,
                       "cached_files": meta.cached_files},
        "modes": {
            "graph":   {"hit1": g_base.hit1, "hit5": g_base.hit5,
                        "mrr": g_base.mrr},
            "graph_x": {"hit1": g_exp.hit1, "hit5": g_exp.hit5,
                        "mrr": g_exp.mrr},
            "text":    {"hit1": t_base.hit1, "hit5": t_base.hit5,
                        "mrr": t_base.mrr},
        },
    });

    // 3) semantic/hybrid — нужен энкодер
    let te = brain_rt::daemon::Daemon::load_encoder();
    match te {
        Some(te) => {
            let mut idx = SemanticTextIndex::new(&te, "search-quality-bench".into());
            let docs: Vec<TextDoc> = fixture()
                .entries
                .iter()
                .map(|e| TextDoc {
                    id: e.path.clone(),
                    text: e.text.clone(),
                    meta: e.path.clone(),
                })
                .collect();
            let t = std::time::Instant::now();
            idx.replace_corpus(&te, &docs)?;
            let encode_ms = t.elapsed().as_millis() as u64;
            let sem = score(
                &fixture()
                    .queries
                    .iter()
                    .map(|q| {
                        Ok::<_, brain_rt::error::Error>(
                            idx.query_texts(&te, &q.q, 10)?
                                .into_iter()
                                .map(|(id, _)| id)
                                .collect::<Vec<_>>(),
                        )
                    })
                    .collect::<Result<Vec<Vec<_>>, _>>()?,
                &expected,
            );
            let hy = score(
                &fixture()
                    .queries
                    .iter()
                    .map(|q| {
                        Ok::<_, brain_rt::error::Error>(
                            idx.query_hybrid(&te, &q.q, 10, "hybrid")?
                                .into_iter()
                                .map(|(id, _)| id)
                                .collect::<Vec<_>>(),
                        )
                    })
                    .collect::<Result<Vec<Vec<_>>, _>>()?,
                &expected,
            );
            // hybrid_x: RRF(text, semantic, graph_x) — гибрид сортирует
            // расширенный граф-набор
            let gx = rank_real(&mut ws, 10, true, 0.6);
            let txt = golden::rank_text(10);
            let hx: Vec<Vec<String>> = fixture()
                .queries
                .iter()
                .enumerate()
                .map(|(i, _)| {
                    Ok::<_, brain_rt::error::Error>({
                        let l1: Vec<_> = txt[i]
                            .iter()
                            .enumerate()
                            .map(|(r, id)| (id.clone(), 1.0 / (r + 61) as f64))
                            .collect();
                        let l2: Vec<_> = idx
                            .query_hybrid(&te, &fixture().queries[i].q, 10, "hybrid")?
                            .into_iter()
                            .collect();
                        let l3: Vec<_> = gx[i]
                            .iter()
                            .enumerate()
                            .map(|(r, id)| (id.clone(), 1.0 / (r + 31) as f64))
                            .collect();
                        rrf(&[l2, l1, l3], 10)
                            .into_iter()
                            .map(|(id, _)| id)
                            .collect()
                    })
                })
                .collect::<Result<Vec<Vec<String>>, _>>()?;
            let hx_m = score(&hx, &expected);
            println!(
                "semantic hit@1={:.3} hit@5={:.3} MRR={:.3} (encode {} мс)",
                sem.hit1, sem.hit5, sem.mrr, encode_ms
            );
            println!(
                "hybrid   hit@1={:.3} hit@5={:.3} MRR={:.3}",
                hy.hit1, hy.hit5, hy.mrr
            );
            println!(
                "hybrid_x hit@1={:.3} hit@5={:.3} MRR={:.3}",
                hx_m.hit1, hx_m.hit5, hx_m.mrr
            );
            out["modes"]["semantic"] = json2(&sem, encode_ms);
            out["modes"]["hybrid"] = json2(&hy, 0);
            out["modes"]["hybrid_x"] = json2(&hx_m, 0);
            out["encoder"] = serde_json::json!({"present": true,
                "corpus_encode_ms": encode_ms});
        }
        None => {
            println!("энкодера нет — semantic/hybrid: null (честно)");
            out["encoder"] = serde_json::json!({"present": false});
            out["modes"]["semantic"] = serde_json::Value::Null;
            out["modes"]["hybrid"] = serde_json::Value::Null;
            out["modes"]["hybrid_x"] = serde_json::Value::Null;
        }
    }
    std::fs::write(&out_path, serde_json::to_string_pretty(&out)?)?;
    println!("записано: {}", out_path);
    Ok(())
}

fn json2(m: &golden::Metrics, encode_ms: u64) -> serde_json::Value {
    let mut v = serde_json::json!({"hit1": m.hit1, "hit5": m.hit5,
                                   "mrr": m.mrr});
    if encode_ms > 0 {
        v["corpus_encode_ms"] = serde_json::json!(encode_ms);
    }
    v
}

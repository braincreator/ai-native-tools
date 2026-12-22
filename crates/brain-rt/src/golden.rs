//! golden — регрессия поиска по golden-set.
//!
//! 60 документов и 60 эталонных запросов с известным ответом (путь файла
//! в дереве `library/` стандартной библиотеки Rust): 42 описания-реестра
//! (по первой `//!`-строке файла, kind `registry`), 10 запросов,
//! сформулированных как инженерная потребность (kind `code`), и 8 запросов
//! на платформенно-языковом стыке C/FFI, Windows/Unix API, CPU
//! (kind `mlang`). Фикстура fixtures/golden_search.json — компилируется
//! в бинарник (include_str): тест герметичен и не зависит от внешних
//! корпусов на диске; генератор — fixtures/gen_golden_search.py.
//!
//! Мера: hit@1 / hit@5 / MRR по режимам:
//!   graph   — WarpSearch (сиды по ярлыкам, BFS);
//!   graph_x — WarpSearch + графовое расширение запроса;
//!   text    — BM25 (SemanticTextIndex::bm25_rank);
//!   semantic / hybrid — только с энкодером (examples/search-quality-bench).
//! Хит: source_file узла (граф) или id текста (BM25) == ожидаемый путь.
//! Пороги тестов: текст-база MRR > 0.2; граф-база MRR > 0; расширение
//! не деградирует MRR.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;

#[derive(Deserialize)]
pub struct GoldenEntry {
    pub path: String,
    /// name + purpose тулзы (реестр) — корпус поиска
    pub text: String,
}

#[derive(Deserialize)]
pub struct GoldenQuery {
    pub q: String,
    pub expected: String,
    /// "registry" | "code" | "mlang"
    pub kind: String,
}

#[derive(Deserialize)]
pub struct GoldenFixture {
    pub schema: String,
    pub n_queries: usize,
    pub entries: Vec<GoldenEntry>,
    pub queries: Vec<GoldenQuery>,
}

pub fn fixture() -> &'static GoldenFixture {
    static FX: OnceLock<GoldenFixture> = OnceLock::new();
    FX.get_or_init(|| {
        // expect не падает: fixture_complete в этом модуле проверяет, что
        // committed-фикстура разбирается и полна — ломается тест, не panic
        serde_json::from_str(include_str!("../fixtures/golden_search.json"))
            .expect("golden fixture")
    })
}

/// Метрики ранжирования: hit@k и MRR по списку ранжированных путей.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub hit1: f64,
    pub hit5: f64,
    pub mrr: f64,
}

pub fn score(ranked: &[Vec<String>], expected: &[String]) -> Metrics {
    assert_eq!(ranked.len(), expected.len());
    let (mut h1, mut h5, mut rr) = (0.0, 0.0, 0.0);
    for (list, exp) in ranked.iter().zip(expected) {
        if let Some(pos) = list.iter().position(|p| p == exp) {
            rr += 1.0 / (pos + 1) as f64;
            if pos == 0 {
                h1 += 1.0;
            }
            if pos < 5 {
                h5 += 1.0;
            }
        }
    }
    let n = ranked.len() as f64;
    Metrics {
        hit1: h1 / n,
        hit5: h5 / n,
        mrr: rr / n,
    }
}

/// Текст-корпус фикстуры → BM25-индекс БЕЗ энкодера: чанки с телами,
/// вектора-заглушки (BM25 вектора не читает; dim=1 — маркер «не для
/// семантики», semantic на этом индексе бессмыслен и не вызывается).
pub fn bm25_index() -> crate::text_index::SemanticTextIndex {
    let fx = fixture();
    let mut texts = Vec::new();
    for e in &fx.entries {
        texts.push(crate::text_index::IndexedText {
            id: e.path.clone(),
            meta: e.path.clone(),
            chunks: vec![crate::text_index::TextChunk {
                body: e.text.to_lowercase(),
                vec: vec![0.0; 1],
            }],
        });
    }
    crate::text_index::SemanticTextIndex {
        key: "golden-bm25".into(),
        dim: 1,
        texts,
    }
}

/// BM25-режим: id документа == путь тулзы.
pub fn rank_text(k: usize) -> Vec<Vec<String>> {
    let idx = bm25_index();
    fixture()
        .queries
        .iter()
        .map(|q| {
            idx.bm25_rank(&q.q, k)
                .into_iter()
                .map(|(id, _)| id)
                .collect()
        })
        .collect()
}

/// Синтетический граф фикстуры: файл-узел на тулзу + «символьные» узлы
/// по содержательным токенам текста (слова ≥4 симв., не-стоп) — граф
/// получает сиды на лексическом пересечении запроса и описания, как
/// реальный граф получает сиды на имени символа. Рёбра: символ → файл.
/// Граф строится из собственных данных фикстуры — WarpSearch::load на
/// таком node-link JSON не может ошибиться (узлы без дублей, links валидны).
pub fn graph_json() -> String {
    let fx = fixture();
    let stop: std::collections::HashSet<&str> = [
        "над",
        "все",
        "для",
        "como",
        "например",
        "работы",
        "протокол",
        "директива",
        "закрытие",
        "модальности",
        "проверка",
    ]
    .into_iter()
    .collect();
    let mut nodes: Vec<serde_json::Value> = Vec::new();
    let mut links: Vec<serde_json::Value> = Vec::new();
    for e in &fx.entries {
        let base = e.path.rsplit('/').next().unwrap_or(&e.path);
        let fid = format!("file_{}", crate::warpbuild::golden_slug(e.path.as_str()));
        nodes.push(serde_json::json!({"id": fid, "label": base,
            "source_file": e.path, "community": 0}));
        let mut seen = std::collections::HashSet::new();
        let mut n_sym = 0;
        for w in e.text.split(|c: char| !c.is_alphanumeric()) {
            if w.chars().count() < 4
                || stop.contains(w.to_lowercase().as_str())
                || !seen.insert(w.to_lowercase())
            {
                continue;
            }
            nodes.push(serde_json::json!({
                "id": format!("{fid}::{}", w.to_lowercase()),
                "label": w, "source_file": e.path, "community": 0}));
            links.push(serde_json::json!({"source":
                format!("{fid}::{}", w.to_lowercase()), "target": fid}));
            n_sym += 1;
            if n_sym >= 10 {
                break;
            }
        }
    }
    serde_json::json!({"directed": true, "multigraph": false,
        "nodes": nodes, "links": links})
    .to_string()
}

/// Граф-режим (с расширением или без): запрос = NL-строка → токены
/// (слова ≥4 симв.), каждый токен — отдельный запрос в WarpSearch;
/// файлы-ответы ранжируются по max-скорости совпавшего токена
/// (расширение подтягивает соседей с затуханием). Дедуп по файлу.
pub fn rank_graph(k: usize, expand: bool, decay: f64) -> Vec<Vec<String>> {
    let json = graph_json();
    // unwrap: graph_json() строит валидный node-link сам — load не ошибается
    let mut ws = crate::warpsearch::WarpSearch::load(&json).unwrap();
    fixture()
        .queries
        .iter()
        .map(|q| {
            // лучший скор файла: max по токенам (с расширением —-expanded-набор)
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
            // hit scores are finite; a NaN sorts as Equal, not a panic
            rows.sort_by(|a, b| {
                b.1.partial_cmp(&a.1)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(a.0.cmp(&b.0))
            });
            rows.truncate(k);
            rows.into_iter().map(|(f, _)| f).collect()
        })
        .collect()
}

pub fn expected() -> Vec<String> {
    fixture()
        .queries
        .iter()
        .map(|q| q.expected.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Метрики считаются честно; идеальный ранжир = все единицы.
    #[test]
    fn metrics_sanity() {
        let m = score(&[vec!["a".into(), "b".into()]], &["a".to_string()]);
        assert_eq!(
            m,
            Metrics {
                hit1: 1.0,
                hit5: 1.0,
                mrr: 1.0
            }
        );
        let m = score(&[vec!["x".into(), "a".into()]], &["a".to_string()]);
        assert_eq!(
            m,
            Metrics {
                hit1: 0.0,
                hit5: 1.0,
                mrr: 0.5
            }
        );
        let m = score(&[vec!["x".into()]], &["a".to_string()]);
        assert_eq!(
            m,
            Metrics {
                hit1: 0.0,
                hit5: 0.0,
                mrr: 0.0
            }
        );
    }

    /// Фикстура полна (число запросов сходится, ответы в корпусе).
    #[test]
    fn fixture_complete() {
        let fx = fixture();
        assert_eq!(fx.queries.len(), fx.n_queries);
        assert!(fx.queries.len() >= 50, "golden-set < 50 запросов");
        let paths: std::collections::HashSet<&str> =
            fx.entries.iter().map(|e| e.path.as_str()).collect();
        assert!(fx.entries.len() >= 50);
        for q in &fx.queries {
            assert!(
                paths.contains(q.expected.as_str()),
                "ответ {} вне корпуса",
                q.expected
            );
        }
        assert!(fx.queries.iter().filter(|q| q.kind == "code").count() == 10);
        // 8 запросов на платформенно-языковом стыке (C/FFI, Windows/Unix API, CPU)
        assert!(fx.queries.iter().filter(|q| q.kind == "mlang").count() == 8);
    }

    /// BM25-база по golden-set. Регрессия: режим не деградирует
    /// ниже зафиксированной базы (база пере-зафиксируется в search-quality-bench).
    #[test]
    fn text_baseline_regression() {
        let m = score(&rank_text(10), &expected());
        eprintln!(
            "golden text: hit@1={:.3} hit@5={:.3} MRR={:.3}",
            m.hit1, m.hit5, m.mrr
        );
        assert!(m.mrr > 0.2, "BM25-база рухнула: {m:?}");
    }

    /// Графовая база и граф+расширение. Требование: расширение
    /// не деградирует MRR.
    #[test]
    fn graph_baseline_and_expansion() {
        let base = score(&rank_graph(10, false, 0.0), &expected());
        let exp = score(&rank_graph(10, true, 0.6), &expected());
        eprintln!(
            "golden graph:      hit@1={:.3} hit@5={:.3} MRR={:.3}",
            base.hit1, base.hit5, base.mrr
        );
        eprintln!(
            "golden graph_x0.6: hit@1={:.3} hit@5={:.3} MRR={:.3}",
            exp.hit1, exp.hit5, exp.mrr
        );
        assert!(base.mrr > 0.0, "граф-база пустая");
        assert!(
            exp.mrr >= base.mrr - 1e-9,
            "расширение деградировало MRR: {base:?} → {exp:?}"
        );
    }

    /// Детерминизм ранжирования (двух прогонов бит-в-бит).
    #[test]
    fn ranking_deterministic() {
        assert_eq!(rank_text(10), rank_text(10));
        assert_eq!(rank_graph(10, true, 0.6), rank_graph(10, true, 0.6));
    }
}

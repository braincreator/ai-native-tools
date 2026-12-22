//! warpsearch — запросы по графу кодовой базы (node-link graph.json).
//!
//! Граф строится один раз (см. [`crate::warpbuild`]); запрос (BFS от
//! матчей с бюджетом) поверх загруженного графа стоит
//! микросекунды-миллисекунды. Здесь — Rust: загрузка один раз,
//! запросы — микросекунды.
//!
//! Формат (толерантный): nodes[{id,label,file_type,source_file,community,
//! norm_label?}], links[{source,target}] — ПУСТЫЕ links не ломают поиск:
//! неявные рёбра по общему source_file (файл = мини-сообщество узлов).
//!
//! Запрос: seeds = нечувствительные подстроки-матчи по label/norm_label
//! (топ по качеству), BFS глубины ≤ depth с бюджетом узлов, ранжирование
//! (hop-дистанция, степень, совпадение community с сидом).

use std::collections::{HashMap, HashSet, VecDeque};

use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

#[derive(Debug, Clone, Deserialize)]
struct RawNode {
    #[serde(default)]
    id: String,
    #[serde(default)]
    label: String,
    /// Поле принимается ради совместимости входных графов, но не читается;
    /// deleting it would change accepted inputs.
    #[allow(dead_code)]
    #[serde(default)]
    file_type: String,
    #[serde(default)]
    source_file: String,
    #[serde(default)]
    community: i64,
    #[serde(default)]
    norm_label: String,
}

#[derive(Debug, Clone, Deserialize)]
struct RawLink {
    #[serde(default)]
    source: String,
    #[serde(default)]
    target: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Hit {
    pub id: String,
    label: String,
    source_file: String,
    community: i64,
    hop: u32,
    score: f64,
    /// How many of the query's terms this node carries: every term for a
    /// full match, fewer for a partial one (the fallback of design section
    /// 6, defect 1, as amended), 0 for a node the BFS walk pulled in.
    matched_terms: u32,
}

/// Неявные рёбра по общему source_file: файл — мини-клика. Добавляются
/// только узлам БЕЗ явных рёбер: если в графе есть links, но часть файла
/// осталась не связанной, эти члены всё равно получают соседей.
/// Каждый узел связывается со следующими `cap` членами файла, поэтому
/// хвост файла не остаётся изолированным (прежний `.take(cap)` брал только
/// первые cap членов и обрывал остальные).
fn add_file_edges(adj: &mut [Vec<u32>], files: &[String], cap: usize) {
    /// потолок на файл: не даём маразм-файлу раздуть рёбра
    const MAX_FILE_MEMBERS: usize = 4096;
    let mut by_file: HashMap<&str, Vec<u32>> = HashMap::new();
    for (i, f) in files.iter().enumerate() {
        if f.is_empty() {
            continue; // без файла связывать нечем
        }
        by_file.entry(f.as_str()).or_default().push(i as u32);
    }
    let mut extra: Vec<(u32, u32)> = Vec::new();
    for members in by_file.values() {
        if members.len() < 2 {
            continue; // одиночка — мимо
        }
        let members = if members.len() > MAX_FILE_MEMBERS {
            &members[..MAX_FILE_MEMBERS]
        } else {
            members.as_slice()
        };
        for (i, &a) in members.iter().enumerate() {
            if !adj[a as usize].is_empty() {
                continue; // узел уже связан явно
            }
            for &b in members.iter().skip(i + 1).take(cap) {
                extra.push((a, b));
            }
        }
    }
    for (a, b) in extra {
        adj[a as usize].push(b);
        adj[b as usize].push(a);
    }
}

pub struct WarpSearch {
    ids: Vec<String>,
    labels: Vec<String>,
    /// предвычисленный нижний регистр ярлыка (качество матча)
    lower: Vec<String>,
    /// поисковый горизонт узла: `label \x01 id \x01 source_file` в нижнем
    /// регистре. Матчинг и trigram-индекс строятся по нему, поэтому
    /// запросы по id/имени файла больше не дают ноль хитов.
    hay: Vec<String>,
    files: Vec<String>,
    communities: Vec<i64>,
    by_id: HashMap<String, u32>,
    /// CSR-смежность: offsets[n..n+1] — срез соседей в flat
    offsets: Vec<u32>,
    neighbors_flat: Vec<u32>,
    /// trigram-индекс сидов: уникальные трёхграммы ярлыка → узлы
    trigram: HashMap<[u8; 3], Vec<u32>>,
    /// K2: байтовая таблица присутствия (все байты всех lower-ярлыков) —
    /// отсутствие байта иглы ⇒ substring-матчей не существует
    byte_present: [bool; 256],
    /// штампы поколений BFS (без HashMap-visited)
    visit_gen: Vec<u32>,
    visit_mark: u32,
}

/// Потолок сидов на запрос. Прежние 16 обрывали recall на частых
/// терминах (КАНОН: 16 сидов из 1200 совпадений → BFS ходил по случайным).
const SEED_LIMIT: usize = 64;

/// What one node carries of the query: how many terms matched and the sum
/// of their scores.
struct TermCarry {
    node: u32,
    count: u32,
    sum: f64,
}

/// The quality ladder of one term against the lower-cased label and the
/// hay (`label \x01 id \x01 source_file`): an exact match outranks a
/// prefix/suffix, that outranks a substring, that a match in the id or the
/// source file. A free function so the parallel fullscan checks it without
/// borrowing the index.
fn hay_score(lower_label: &str, hay: &str, nl: &str) -> Option<f64> {
    if lower_label == nl {
        Some(3.0)
    } else if lower_label.starts_with(nl) || lower_label.ends_with(nl) {
        Some(2.0)
    } else if lower_label.contains(nl) {
        Some(1.0)
    } else if hay.contains(nl) {
        Some(0.8) // matched by id or source_file
    } else {
        None
    }
}

impl WarpSearch {
    /// Загрузить graph.json (node-link). Ошибка формата = `INPUT_GRAPH`;
    /// у ошибки разбора есть место (строка/колонка из serde_json), но нет
    /// имени файла — [`crate::error::Error`] несёт `location` с ПУСТЫМ
    /// `file`: вызывающий, знающий путь графа, вписывает его (CLI так и
    /// делает).
    ///
    /// Принимает и голый граф, и конверт `build --json` (`result` = граф):
    /// агент, сохранивший вывод `build --json` в файл, иначе получал бы
    /// тихое «no hits». Конверт разбирается только когда на верхнем уровне
    /// нет узлов, поэтому обычный граф стоит столько же, сколько и раньше.
    pub fn load(text: &str) -> Result<Self> {
        #[derive(Default, Deserialize)]
        struct RawGraph {
            #[serde(default)]
            nodes: Vec<RawNode>,
            #[serde(default)]
            links: Vec<RawLink>,
        }
        let parse_at = |e: serde_json::Error| {
            Error::graph(format!("json: {e}")).at(agent_contract::Location {
                file: String::new(),
                line: (e.line() as u32).max(1),
                column: (e.column() as u32).max(1),
            })
        };
        let mut rg: RawGraph = serde_json::from_str(text).map_err(parse_at)?;
        if rg.nodes.is_empty() {
            // Документ без графа в `result` остаётся пустым графом, как и
            // раньше; конверт неудачной сборки — ошибка этой сборки.
            #[derive(Deserialize)]
            struct Failure {
                code: String,
                message: String,
            }
            #[derive(Default, Deserialize)]
            struct Envelope {
                #[serde(default)]
                errors: Vec<Failure>,
                #[serde(default)]
                result: RawGraph,
            }
            if let Ok(envelope) = serde_json::from_str::<Envelope>(text) {
                if let Some(failure) = envelope.errors.first() {
                    return Err(Error::graph(format!(
                        "the file holds a failed result ({}), not a graph: {}",
                        failure.code, failure.message
                    ))
                    .at(agent_contract::Location {
                        file: String::new(),
                        line: 1,
                        column: 1,
                    }));
                }
                rg = envelope.result;
            }
        }
        let raw_nodes = rg.nodes;
        let raw_links = rg.links;

        let n = raw_nodes.len();
        let mut ws = WarpSearch {
            ids: Vec::with_capacity(n),
            labels: Vec::with_capacity(n),
            lower: Vec::with_capacity(n),
            hay: Vec::with_capacity(n),
            files: Vec::with_capacity(n),
            communities: Vec::with_capacity(n),
            by_id: HashMap::with_capacity(n),
            offsets: Vec::with_capacity(n + 1),
            neighbors_flat: Vec::new(),
            trigram: HashMap::new(),
            byte_present: [false; 256],
            visit_gen: vec![0; n],
            visit_mark: 0,
        };
        // временные списки соседей → CSR в конце
        let mut adj: Vec<Vec<u32>> = vec![Vec::new(); n];
        for rn in raw_nodes {
            let id = if rn.id.is_empty() {
                rn.label.clone()
            } else {
                rn.id
            };
            if id.is_empty() || ws.by_id.contains_key(&id) {
                continue; // дубли/пустые — пропускаем
            }
            ws.by_id.insert(id.clone(), ws.ids.len() as u32);
            let label = if rn.label.is_empty() {
                rn.norm_label.clone()
            } else {
                rn.label.clone()
            };
            let low = label.to_lowercase();
            let hay = format!(
                "{low}\u{1}{}\u{1}{}",
                id.to_lowercase(),
                rn.source_file.to_lowercase()
            );
            ws.ids.push(id);
            ws.lower.push(low);
            ws.hay.push(hay);
            ws.labels.push(label);
            ws.files.push(rn.source_file);
            ws.communities.push(rn.community);
        }
        for l in &raw_links {
            if let (Some(&a), Some(&b)) = (ws.by_id.get(&l.source), ws.by_id.get(&l.target))
                && a != b
            {
                adj[a as usize].push(b);
                adj[b as usize].push(a);
            }
        }
        // неявные рёбра: общий source_file (файл — мини-клика; кап
        // соседей, чтобы файл-гигант не раздул степень). Работает и при
        // частичных links — иначе изолированные члены файла не находятся.
        add_file_edges(&mut adj, &ws.files, 16);
        // уникализация соседей → CSR + trigram-индекс
        ws.offsets.push(0);
        for list in adj.iter_mut() {
            list.sort_unstable();
            list.dedup();
            ws.neighbors_flat.extend_from_slice(list);
            ws.offsets.push(ws.neighbors_flat.len() as u32);
        }
        for (i, hay) in ws.hay.iter().enumerate() {
            let b = hay.as_bytes();
            // K2: байтовая таблица присутствия (для коротких игл)
            for &byte in b {
                ws.byte_present[byte as usize] = true;
            }
            if b.len() < 3 {
                continue;
            }
            let mut seen = std::collections::HashSet::new();
            for w in b.windows(3) {
                if seen.insert([w[0], w[1], w[2]]) {
                    ws.trigram
                        .entry([w[0], w[1], w[2]])
                        .or_default()
                        .push(i as u32);
                }
            }
        }
        Ok(ws)
    }

    /// The score of one term against node `i`'s haystack: the same ladder
    /// as always — exact 3.0, prefix/suffix 2.0, substring 1.0, a match in
    /// the id or the source file 0.8; `None` is no match.
    fn term_score(&self, i: usize, nl: &str) -> Option<f64> {
        hay_score(&self.lower[i], &self.hay[i], nl)
    }

    /// The matches of one term: (node, score) in ascending node order.
    /// Candidates come from the term's smallest trigram posting (a match
    /// contains every trigram, so it sits in every posting); a term shorter
    /// than three bytes checks the whole graph, unless one of its bytes is
    /// absent everywhere.
    fn term_matches(&self, term: &str) -> Vec<(u32, f64)> {
        let nl = term.to_lowercase();
        let nb = nl.as_bytes();
        let cand: Option<Vec<u32>> = if nb.len() >= 3 {
            let mut any = false;
            let mut best: Option<&Vec<u32>> = None;
            for w in nb.windows(3) {
                let key = [w[0], w[1], w[2]];
                if let Some(list) = self.trigram.get(&key) {
                    any = true;
                    best = match best {
                        None => Some(list),
                        Some(cur) if list.len() < cur.len() => Some(list),
                        other => other,
                    };
                }
            }
            if !any {
                return vec![]; // a proven miss — instantly
            }
            best.cloned()
        } else {
            if nb.iter().any(|&b| !self.byte_present[b as usize]) {
                return vec![]; // the graph has none of this byte
            }
            None
        };
        let mut out: Vec<(u32, f64)> = Vec::new();
        match cand {
            Some(list) => {
                for &i in &list {
                    if let Some(q) = self.term_score(i as usize, &nl) {
                        out.push((i, q));
                    }
                }
            }
            None => {
                // K3: параллельный фуллскан (большие графы). Локальные
                // векторы чанков сливаются по порядку → порядок вставки =
                // возрастание idx — бит-в-бит как последовательная база.
                if self.lower.len() >= 16384 {
                    const K3_CHUNK: usize = 4096;
                    let lower = &self.lower;
                    let hay = &self.hay;
                    let parts: Vec<Vec<(u32, f64)>> = lower
                        .par_chunks(K3_CHUNK)
                        .enumerate()
                        .map(|(ci, chunk)| {
                            let base = ci * K3_CHUNK;
                            let mut local: Vec<(u32, f64)> = Vec::new();
                            for (k, ll) in chunk.iter().enumerate() {
                                if let Some(q) = hay_score(ll, &hay[base + k], &nl) {
                                    local.push(((base + k) as u32, q));
                                }
                            }
                            local
                        })
                        .collect();
                    for local in parts {
                        out.extend(local);
                    }
                } else {
                    for i in 0..self.lower.len() {
                        if let Some(q) = self.term_score(i, &nl) {
                            out.push((i as u32, q));
                        }
                    }
                }
            }
        }
        out
    }

    /// What every node carries of the query's terms: the per-term matches
    /// accumulated — the matched count and the sum of the term scores. A
    /// node missing from the answer carries no term at all.
    fn term_carries(&self, terms: &[&str]) -> Vec<TermCarry> {
        let mut acc: HashMap<u32, (u32, f64)> = HashMap::new();
        for term in terms {
            for (node, score) in self.term_matches(term) {
                let carry = acc.entry(node).or_insert((0, 0.0));
                carry.0 += 1;
                carry.1 += score;
            }
        }
        acc.into_iter()
            .map(|(node, (count, sum))| TermCarry { node, count, sum })
            .collect()
    }

    /// BFS от матчей: → узлы в порядке (hop, score). Бюджет — потолок
    /// посещённых. Пусто/нет матчей — пустой вектор (не ошибка).
    pub fn query(&mut self, needle: &str, depth: u32, budget: usize) -> Vec<Hit> {
        self.query_meta(needle, depth, budget).0
    }

    /// Как `query`, но отдаёт флаг обрезки: BFS оборван бюджетом, выдача
    /// неполная. Раньше это молча скрывалось за `truncate(budget.min(200))`.
    pub fn query_meta(&mut self, needle: &str, depth: u32, budget: usize) -> (Vec<Hit>, bool) {
        let budget = budget.max(1);
        let terms: Vec<&str> = needle.split_whitespace().collect();
        if terms.is_empty() {
            return (vec![], false); // an empty needle: the whole graph is not a match
        }
        let n_terms = terms.len() as u32;
        let mut carries = self.term_carries(&terms);
        if carries.is_empty() {
            return (vec![], false);
        }
        let max_carry = carries.iter().map(|c| c.count).max().unwrap_or(0);
        // the seeds' total order, as it always was: score ↓, ties by the
        // shorter label, then by node. partial_cmp → unwrap: sums of finite
        // f64 and counters are finite, NaN never arises.
        let cmp = |a: &(u32, f64), b: &(u32, f64)| {
            b.1.partial_cmp(&a.1)
                .unwrap()
                .then(
                    self.ids[a.0 as usize]
                        .len()
                        .cmp(&self.ids[b.0 as usize].len()),
                )
                .then(a.0.cmp(&b.0))
        };
        if max_carry == n_terms {
            // Full matches exist: they and only they are the seeds — the
            // multi-word rule of design section 6, defect 1 — and the BFS
            // walk runs from them exactly as for one term.
            let mut seed_list: Vec<(u32, f64)> = carries
                .iter()
                .filter(|c| c.count == n_terms)
                .map(|c| (c.node, c.sum))
                .collect();
            // 16 сидов обрывали recall на частых терминах (КАНОН: 16 из 1200).
            if seed_list.len() > SEED_LIMIT {
                seed_list.select_nth_unstable_by(SEED_LIMIT - 1, cmp);
                seed_list.truncate(SEED_LIMIT);
            }
            seed_list.sort_by(cmp);
            return self.walk_from_seeds(seed_list, depth, budget, n_terms);
        }
        // The partial fallback (design section 6, defect 1, amendment): no
        // node carries every term, so the answer is the nodes that carry
        // the most — ranked by the matched count, then by the sum of the
        // term scores. No BFS: the matches themselves are the answer, an
        // agent asked for the phrase, not for the graph around it.
        carries.sort_by(|a: &TermCarry, b: &TermCarry| {
            b.count
                .cmp(&a.count)
                .then_with(|| b.sum.partial_cmp(&a.sum).unwrap())
                .then_with(|| {
                    self.ids[a.node as usize]
                        .len()
                        .cmp(&self.ids[b.node as usize].len())
                })
                .then_with(|| a.node.cmp(&b.node))
        });
        carries.truncate(budget);
        let hits = carries
            .iter()
            .map(|c| self.hit_of(c.node, 0, c.sum, c.count))
            .collect();
        (hits, false)
    }

    /// The BFS walk from the full-match seeds: generations instead of a
    /// HashMap-visited (zero allocation per query), hits in (hop, score)
    /// order, budget capping both the walk and the answer. A seed carries
    /// every term (`seed_terms`); a walked node carries none of the query.
    fn walk_from_seeds(
        &mut self,
        seed_list: Vec<(u32, f64)>,
        depth: u32,
        budget: usize,
        seed_terms: u32,
    ) -> (Vec<Hit>, bool) {
        let seed_communities: HashSet<i64> = seed_list
            .iter()
            .map(|&(i, _)| self.communities[i as usize])
            .collect();
        let seed_quality: HashMap<u32, f64> = seed_list.iter().cloned().collect();

        // поколения вместо HashMap-visited (нулевая аллокация на запрос)
        self.visit_mark = self.visit_mark.wrapping_add(1);
        let mark = self.visit_mark;
        let mut visited_count = 0usize;
        let mut truncated = false;
        let mut hops: Vec<(u32, u32)> = Vec::new();
        let mut queue: VecDeque<(u32, u32)> = VecDeque::new();
        for &(i, _) in &seed_list {
            if self.visit_gen[i as usize] != mark {
                self.visit_gen[i as usize] = mark;
                visited_count += 1;
                hops.push((i, 0));
                queue.push_back((i, 0));
            }
        }
        while let Some((node, hop)) = queue.pop_front() {
            if visited_count >= budget {
                truncated = true;
                break;
            }
            if hop >= depth {
                continue;
            }
            let (a, b) = (
                self.offsets[node as usize] as usize,
                self.offsets[node as usize + 1] as usize,
            );
            for &nb in &self.neighbors_flat[a..b] {
                if visited_count >= budget {
                    truncated = true; // хаб не раздувает выдачу
                    break;
                }
                if self.visit_gen[nb as usize] != mark {
                    self.visit_gen[nb as usize] = mark;
                    visited_count += 1;
                    hops.push((nb, hop + 1));
                    queue.push_back((nb, hop + 1));
                }
            }
        }
        let mut hits: Vec<Hit> = hops
            .iter()
            .map(|&(i, hop)| {
                let community = self.communities[i as usize];
                let score = seed_quality.get(&i).copied().unwrap_or(0.0)
                    + (depth.saturating_sub(hop)) as f64 * 0.5
                    + if seed_communities.contains(&community) {
                        1.0
                    } else {
                        0.0
                    }
                    + ((self.offsets[i as usize + 1] - self.offsets[i as usize]) as f64)
                        .ln()
                        .max(0.0)
                        * 0.25;
                self.hit_of(i, hop, score, if hop == 0 { seed_terms } else { 0 })
            })
            .collect();
        // partial_cmp → unwrap: score конечен (формулы RRF/BM25 по конечным
        // f64) — порядок никогда не None
        hits.sort_by(|a, b| {
            a.hop
                .cmp(&b.hop) // ближе — выше
                .then(b.score.partial_cmp(&a.score).unwrap())
        });
        hits.truncate(budget); // лимит бюджета, без скрытых 200
        (hits, truncated)
    }

    /// One hit of the answer, built from a node's row.
    fn hit_of(&self, node: u32, hop: u32, score: f64, matched_terms: u32) -> Hit {
        Hit {
            id: self.ids[node as usize].clone(),
            label: self.labels[node as usize].clone(),
            source_file: self.files[node as usize].clone(),
            community: self.communities[node as usize],
            hop,
            score,
            matched_terms,
        }
    }

    pub fn stats(&self) -> (usize, usize) {
        (self.ids.len(), self.neighbors_flat.len() / 2)
    }

    // ─── доступ к документам узлов для embed-индекса ───────────────────
    // Вектор узла строится по «label \n id \n source_file»
    // (path-фрагмент — сознательное решение, не случай); read-only,
    // порядок = порядок вставки (стабилен).

    /// Число узлов (после чистки дублей/пустых).
    // `is_empty` сознательно не добавляем; clippy::len_without_is_empty.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn label_of(&self, i: usize) -> &str {
        &self.labels[i]
    }

    pub fn id_of(&self, i: usize) -> &str {
        &self.ids[i]
    }

    pub fn file_of(&self, i: usize) -> &str {
        &self.files[i]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn graph(nodes: &[(&str, &str, i64)], links: &[(&str, &str)]) -> String {
        let n: Vec<Value> = nodes
            .iter()
            .map(|(id, file, com)| {
                serde_json::json!({
                    "id": id, "label": id, "source_file": file, "community": com,
                })
            })
            .collect();
        let l: Vec<Value> = links
            .iter()
            .map(|(a, b)| {
                serde_json::json!({
                    "source": a, "target": b,
                })
            })
            .collect();
        serde_json::json!({"nodes": n, "links": l}).to_string()
    }

    #[test]
    fn bfs_depth_and_budget() {
        let mut g = WarpSearch::load(&graph(
            &[
                ("auth", "a.py", 1),
                ("auth_login", "a.py", 1),
                ("db_pool", "b.py", 2),
                ("db_conn", "b.py", 2),
            ],
            &[("auth", "db_pool"), ("db_pool", "db_conn")],
        ))
        .unwrap();
        let hits = g.query("auth", 2, 50);
        assert!(hits.iter().any(|h| h.id == "auth_login")); // файл-сосед
        assert!(hits.iter().any(|h| h.id == "db_conn")); // hop 2
        let d1 = g.query("auth", 0, 50); // depth 0: только сиды
        assert!(d1.iter().all(|h| h.hop == 0));
        let capped = g.query("auth", 4, 2);
        assert!(capped.len() <= 2);
    }

    #[test]
    fn a_saved_build_envelope_is_the_graph() {
        let bare = graph(
            &[
                ("alpha_fn", "alpha_mod.py", 1),
                ("beta_fn", "beta_mod.py", 1),
            ],
            &[],
        );
        // what `brain-rt build --json` writes: the graph under `result`
        let saved = format!(
            r#"{{"schema_version":1,"ok":true,"result":{bare},"errors":[],"timings":{{}}}}"#
        );
        let (hits_bare, hits_saved) = (
            WarpSearch::load(&bare).unwrap().query("alpha", 2, 50),
            WarpSearch::load(&saved).unwrap().query("alpha", 2, 50),
        );
        assert_eq!(hits_bare.len(), 1, "one node carries the term");
        assert_eq!(hits_saved.len(), hits_bare.len());
        for (a, b) in hits_bare.iter().zip(&hits_saved) {
            assert_eq!((&a.id, a.score), (&b.id, b.score));
        }
    }

    #[test]
    fn a_failed_build_envelope_is_not_an_empty_graph() {
        let saved = r#"{"schema_version":1,"ok":false,"errors":[{"code":"INPUT_GRAPH",
            "message":"the directory has no source files"}],"timings":{}}"#;
        let Err(err) = WarpSearch::load(saved) else {
            panic!("a failed build envelope must not load as a graph");
        };
        assert!(
            format!("{err}")
                .contains("(INPUT_GRAPH), not a graph: the directory has no source files")
        );
    }

    #[test]
    fn a_document_without_a_graph_stays_an_empty_graph() {
        for text in [
            "{}",
            r#"{"result":7}"#,
            r#"{"ok":true,"result":{"nodes":[],"links":[]}}"#,
        ] {
            assert!(
                WarpSearch::load(text)
                    .unwrap()
                    .query("alpha", 2, 50)
                    .is_empty(),
                "{text}"
            );
        }
    }

    #[test]
    fn fuzzy_exact_prefix_substring_order() {
        let mut g = WarpSearch::load(&graph(
            &[
                ("Foo", "a.py", 1),
                ("my_foo", "a.py", 1),
                ("foo_bar", "a.py", 1),
                ("unrelated", "b.py", 2),
            ],
            &[],
        ))
        .unwrap();
        let hits = g.query("foo", 1, 50);
        let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids.first(), Some(&"Foo")); // exact выше префиксов
        assert!(ids.contains(&"foo_bar") && ids.contains(&"my_foo"));
        assert!(!ids.contains(&"unrelated"));
        assert!(g.query("zzzz", 1, 50).is_empty());
    }

    #[test]
    fn empty_links_fall_back_to_file_edges() {
        let mut g = WarpSearch::load(&graph(
            &[("x1", "f.py", 7), ("x2", "f.py", 7), ("y1", "g.py", 8)],
            &[],
        ))
        .unwrap();
        let (n, e) = g.stats();
        assert_eq!(n, 3);
        assert!(e >= 1); // f.py связал x1—x2
        assert!(g.query("x1", 1, 50).iter().any(|h| h.id == "x2"));
        assert!(!g.query("x1", 1, 50).iter().any(|h| h.id == "y1"));
    }

    #[test]
    fn empty_needle_is_empty() {
        let mut g = WarpSearch::load(&graph(&[("a", "a.py", 1), ("b", "b.py", 2)], &[])).unwrap();
        assert!(g.query("", 2, 50).is_empty());
        assert!(g.query("   ", 2, 50).is_empty());
    }

    /// The multi-word rule (design section 6, defect 1): a query of several
    /// words is split on whitespace, a hit matches EVERY term (each a
    /// case-insensitive substring, as for one term), and the seeds rank by
    /// the sum of the term scores. One term behaves exactly as before.
    #[test]
    fn a_multi_word_query_matches_every_term_and_ranks_by_the_sum() {
        let mut g = WarpSearch::load(&graph(
            &[
                // "blue": starts_with → 2.0, "red": ends_with → 2.0; sum 4.0
                ("blue_red", "a.py", 1),
                // "blue": exact → 3.0, "red": only in the file path → 0.8; sum 3.8
                ("blue", "red.py", 1),
                // "blue": contains → 1.0, "red": starts_with → 2.0; sum 3.0
                ("red_blue_x", "a.py", 1),
                // matches only one term — never a hit
                ("blue_only", "b.py", 2),
            ],
            &[],
        ))
        .unwrap();
        let hits = g.query("blue red", 2, 50);
        let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, vec!["blue_red", "blue", "red_blue_x"], "sum order");
        // a full match exists, so only full matches come back, each naming
        // the count of the query's terms it carries
        for hit in &hits {
            assert_eq!(hit.matched_terms(), 2, "hit {} matched_terms", hit.id);
        }
        // case-insensitive terms, order irrelevant, extra blanks irrelevant
        assert_eq!(
            g.query("RED   Blue", 2, 50)
                .iter()
                .map(|h| h.id.as_str())
                .collect::<Vec<_>>(),
            ids
        );
        // a hit ranks by the sum, not by a single term: the exact match of
        // one term ("blue", 3.0) sits below the double-substring node (4.0)
        assert_eq!(hits[0].id, "blue_red");
    }

    /// One term behaves exactly as before (the multi-word rule is a
    /// generalization, not a change): the exact match outranks the prefix,
    /// and every match carries 1 of 1 terms.
    #[test]
    fn a_single_term_query_is_unchanged() {
        let mut g = WarpSearch::load(&graph(
            &[
                ("Foo", "a.py", 1),
                ("my_foo", "a.py", 1),
                ("foo_bar", "a.py", 1),
            ],
            &[],
        ))
        .unwrap();
        fn ids(hits: &[Hit]) -> Vec<String> {
            hits.iter().map(|h| h.id.clone()).collect()
        }
        let one_term = g.query("foo", 1, 50);
        let as_phrase = ids(&g.query(" foo ", 1, 50));
        assert_eq!(ids(&one_term), as_phrase, "blanks change nothing");
        assert_eq!(as_phrase.first().map(String::as_str), Some("Foo"));
        for hit in &one_term {
            assert_eq!(hit.matched_terms(), 1, "hit {}", hit.id);
        }
    }

    /// The partial fallback (design section 6, item 1, amendment): no node
    /// carries every term, so the nodes that carry the most come back,
    /// ranked by the matched count, then by the sum of the term scores.
    /// This is the case the old single-substring search answered with
    /// nothing at all.
    #[test]
    fn a_query_without_a_full_match_returns_the_closest_nodes() {
        let mut g = WarpSearch::load(&graph(
            &[
                // carries "alpha" (prefix, 2.0), not "beta"
                ("alpha_one", "a.py", 1),
                // carries "beta" (prefix, 2.0), not "alpha"
                ("beta_two", "b.py", 2),
                // in alpha_one's file: a file edge, but no term — the
                // fallback returns matches, not the walk around them
                ("gamma_pad", "a.py", 1),
            ],
            &[],
        ))
        .unwrap();
        let hits = g.query("alpha beta", 2, 50);
        let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["beta_two", "alpha_one"],
            "both single-term matches, equal sums (tie: the shorter label first)"
        );
        for hit in &hits {
            assert_eq!(hit.matched_terms(), 1, "hit {}", hit.id);
            assert_eq!(hit.hop(), 0, "hit {} is a match, not a walk", hit.id);
        }
        // the term-less neighbour stayed out
        assert!(!ids.contains(&"gamma_pad"));
    }

    /// The partial ranking: nodes carrying more terms come first, whatever
    /// their single-term scores; then by the sum.
    #[test]
    fn the_closest_nodes_rank_by_matched_terms_then_sum() {
        let mut g = WarpSearch::load(&graph(
            &[
                // carries blue (2.0, prefix) + red (2.0, suffix) = 4.0 of 3 terms
                ("blue_red_x", "a.py", 1),
                // carries blue only (3.0, exact)
                ("blue", "b.py", 2),
                // carries red only (2.0, prefix)
                ("red_b", "c.py", 2),
                // carries green only (3.0, exact)
                ("green", "d.py", 2),
            ],
            &[],
        ))
        .unwrap();
        let hits = g.query("blue red green", 2, 50);
        let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["blue_red_x", "blue", "green", "red_b"],
            "2 terms before 1 term; among 1 term, by the sum (blue 3.0, green 3.0, red_b 2.0)"
        );
        assert_eq!(hits[0].matched_terms(), 2);
        for hit in hits.iter().skip(1) {
            assert_eq!(hit.matched_terms(), 1);
        }
    }

    /// A query with a term that matches nothing is no longer silent: the
    /// nodes that carry the other terms come back as the closest (the old
    /// single-substring behavior answered with nothing).
    #[test]
    fn a_query_with_a_missing_term_returns_the_closest_nodes() {
        let mut g =
            WarpSearch::load(&graph(&[("blue_red", "a.py", 1), ("blue", "b.py", 2)], &[])).unwrap();
        let hits = g.query("blue zzz", 2, 50);
        let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["blue", "blue_red"],
            "by the sum: exact 3.0 over prefix 2.0"
        );
        for hit in &hits {
            assert_eq!(hit.matched_terms(), 1, "hit {}", hit.id);
        }
    }

    #[test]
    fn matches_id_and_source_file() {
        let mut g = WarpSearch::load(&graph(
            &[("tools_reflexes_py_foo", "tools/reflexes.py", 1)],
            &[],
        ))
        .unwrap();
        assert_eq!(g.query("tools_reflexes_py", 1, 10).len(), 1); // по id
        assert_eq!(g.query("reflexes.py", 1, 10).len(), 1); // по файлу
    }

    #[test]
    fn seed_limit_above_16() {
        let ids: Vec<String> = (0..40).map(|i| format!("kanon_{i}")).collect();
        let files: Vec<String> = (0..40).map(|i| format!("f{i}.py")).collect();
        let nodes: Vec<Value> = ids
            .iter()
            .zip(&files)
            .map(|(id, f)| {
                serde_json::json!({"id": id, "label": id, "source_file": f,
                               "community": 0})
            })
            .collect();
        let json = serde_json::json!({"nodes": nodes, "links": []}).to_string();
        let mut g = WarpSearch::load(&json).unwrap();
        let hits = g.query("kanon", 0, 100);
        assert_eq!(hits.len(), 40); // было 16 из-за truncate(16)
    }

    #[test]
    fn budget_caps_hub_and_reports_truncation() {
        // хаб + 200 листьев: бюджет 8 не должен раздувать выдачу
        let mut nodes: Vec<Value> = vec![serde_json::json!({
            "id": "hub", "label": "hub", "source_file": "h.py",
            "community": 0})];
        let mut links: Vec<Value> = Vec::new();
        for i in 0..200 {
            nodes.push(serde_json::json!({
                "id": format!("leaf{i}"), "label": format!("leaf{i}"),
                "source_file": format!("l{i}.py"), "community": 0}));
            links.push(serde_json::json!({
                "source": "hub", "target": format!("leaf{i}")}));
        }
        let json = serde_json::json!({"nodes": nodes, "links": links}).to_string();
        let mut g = WarpSearch::load(&json).unwrap();
        let (hits, truncated) = g.query_meta("hub", 2, 8);
        assert!(hits.len() <= 8);
        assert!(truncated);
    }

    #[test]
    fn garbage_tolerant() {
        assert!(WarpSearch::load("{}").is_ok()); // пусто = пустой граф
        let g = WarpSearch::load(
            r#"{"nodes":[{"id":"","label":""},{"id":"a","label":"A"}],
                "links":[{"source":"нет","target":"a"}]}"#,
        )
        .unwrap();
        assert_eq!(g.stats().0, 1); // битые записи выкинуты
    }
}

// ═══ контент-поиск (content.rs) ═══
// Гибридный поиск: graph-путь (BFS по сидам ярлыков) — БЕЗ ИЗМЕНЕНИЙ,
// побитно прежнему warpsearch; при ПУСТЫХ сидах — контент-режим:
// триграмм-индекс по телам файлов графа (модуль content.rs).
// Закрывает content-разрыв эталона rg (тела файлов не индексировались:
// content hit@5 = 0.0 против rg-эталона 1.0 — см. content.rs).
// Прежние строки warpsearch.rs не тронуты.

impl WarpSearch {
    /// Уникальные source_file узлов графа (отсортированы) — список тел
    /// для ContentIndex::build(root, &ws.content_files()).
    pub fn content_files(&self) -> Vec<String> {
        let mut set = std::collections::HashSet::new();
        let mut out: Vec<String> = Vec::new();
        for f in &self.files {
            if !f.is_empty() && set.insert(f.clone()) {
                out.push(f.clone());
            }
        }
        out.sort();
        out
    }

    /// Гибрид: graph-BFS как `query`; сидов нет → контент-поиск по телам
    /// файлов (WORD/PHRASE-режимы content.rs, см. PREREG лабы).
    /// Пусто = честное пусто (доказуемый промах сохранён).
    pub fn query_hybrid(
        &mut self,
        needle: &str,
        depth: u32,
        budget: usize,
        content: &crate::content::ContentIndex,
    ) -> Vec<Hit> {
        let hits = self.query(needle, depth, budget);
        if !hits.is_empty() {
            return hits; // graph-путь: побитно база
        }
        content
            .search(needle, budget)
            .into_iter()
            .map(|ch| Hit {
                id: format!("content\x01{}", ch.file),
                label: ch.label,
                source_file: ch.file,
                community: -1,
                hop: 0,
                score: ch.score,
                // a content hit matched the body index, not the query's
                // terms; the count is honest zero
                matched_terms: 0,
            })
            .collect()
    }
}
// ═══ K4-CONTENT — КОНЕЦ ДОБАВЛЕННОЙ СЕКЦИИ ═══

// ═══ ГРАФОВОЕ РАСШИРЕНИЕ ЗАПРОСА ═══
// Запрос даёт seed-узлы → подтянуть соседей 1-го уровня от топ-хитов
// (вызовы/импорты/определения = рёбра графа) с весом затухания decay:
// score соседа = score родителя * decay. Расширенный набор сливается
// и сортируется по score — гибрид поверх графа ранжирует расширенное
// множество, а не только прямые матчи.

impl Hit {
    /// Файл-источник узла (для golden-set: hit засчитан, если
    /// source_file == ожидаемый путь).
    pub fn source_file(&self) -> &str {
        &self.source_file
    }

    /// BFS-глубина узла от ближайшего сида (0 = сид).
    pub fn hop(&self) -> u32 {
        self.hop
    }

    /// Скор узла (с учётом расширения, если был расширен).
    pub fn score(&self) -> f64 {
        self.score
    }

    /// How many of the query's terms the node carries (a walk neighbour
    /// carries none).
    pub fn matched_terms(&self) -> u32 {
        self.matched_terms
    }
}

impl WarpSearch {
    /// Расширение запроса: базовый BFS-набор → соседи 1-го уровня топ-N
    /// хитов с затуханием score * decay (по умолчанию 0.6). Сосед уже
    /// в базе — не трогаем (база важнее расширенного). Возврат:
    /// отсортированный по score (tie: hop ↑, id ↑) набор ≤ budget.
    pub fn query_expanded(
        &mut self,
        needle: &str,
        depth: u32,
        budget: usize,
        expand_top: usize,
        decay: f64,
    ) -> Vec<Hit> {
        let mut base = self.query(needle, depth, budget);
        if base.is_empty() || expand_top == 0 || decay <= 0.0 {
            return base;
        }
        let mut seen: std::collections::HashSet<&str> =
            base.iter().map(|h| h.id.as_str()).collect();
        let mut extra: Vec<Hit> = Vec::new();
        for parent in base.iter().take(expand_top) {
            let Some(&pi) = self.by_id.get(parent.id.as_str()) else {
                continue;
            };
            let (a, b) = (
                self.offsets[pi as usize] as usize,
                self.offsets[pi as usize + 1] as usize,
            );
            for &nb in &self.neighbors_flat[a..b] {
                let id = self.ids[nb as usize].as_str();
                if !seen.insert(id) {
                    continue; // уже в базе/расширении
                }
                extra.push(Hit {
                    id: id.to_string(),
                    label: self.labels[nb as usize].clone(),
                    source_file: self.files[nb as usize].clone(),
                    community: self.communities[nb as usize],
                    hop: parent.hop + 1,
                    score: parent.score * decay,
                    // an expansion neighbour is the walk, not a term match
                    matched_terms: 0,
                });
                if base.len() + extra.len() >= budget.max(1) * 4 {
                    break; // потолок расширения
                }
            }
        }
        base.extend(extra);
        // partial_cmp → unwrap: score конечен (формулы RRF/BM25 по конечным
        // f64), NaN не возникает — порядок никогда не None
        base.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap()
                .then(a.hop.cmp(&b.hop))
                .then(a.id.cmp(&b.id))
        });
        base.truncate(budget);
        base
    }
}
// ═══ КОНЕЦ СЕКЦИИ ГРАФОВОГО РАСШИРЕНИЯ ═══

#[cfg(test)]
mod expanded_tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn expansion_pulls_one_hop_neighbors_with_decay() {
        let n: Vec<Value> = [
            ("render", "r.py"),
            ("rf_frame", "r.py"),
            ("enc_thing", "enc.py"),
            ("unrelated", "u.py"),
        ]
        .iter()
        .map(|(id, f)| {
            serde_json::json!({
            "id": id, "label": id, "source_file": f, "community": 0})
        })
        .collect();
        let l: Vec<Value> = [("render", "rf_frame"), ("render", "enc_thing")]
            .iter()
            .map(|(a, b)| serde_json::json!({"source": a, "target": b}))
            .collect();
        let json = serde_json::json!({"nodes": n, "links": l}).to_string();
        let mut g = WarpSearch::load(&json).unwrap();
        // depth=0: база = только сиды, соседи попадают лишь через расширение
        let hits = g.query_expanded("render", 0, 50, 4, 0.5);
        let by_id: std::collections::HashMap<&str, &Hit> =
            hits.iter().map(|h| (h.id.as_str(), h)).collect();
        // сосед 1-го уровня подтянут с затуханием и на depth=0 (только сиды)
        assert_eq!(by_id["rf_frame"].source_file(), "r.py");
        assert!(
            by_id["rf_frame"].score() <= by_id["render"].score() * 0.5 + 1e-9,
            "затухание не применилось"
        );
        assert!(by_id["enc_thing"].score() > 0.0);
        assert!(!by_id.contains_key("unrelated"), "нерасширяемый не попал");
        // база не просела: сид по-прежнему первый
        assert_eq!(hits[0].id, "render");
    }

    #[test]
    fn expansion_never_loses_base_hit() {
        let mut g = WarpSearch::load(
            &serde_json::json!({
            "nodes": [{"id": "x", "label": "x", "source_file": "x.rs",
                       "community": 0},
                      {"id": "y", "label": "y", "source_file": "y.rs",
                       "community": 0}],
            "links": [{"source": "x", "target": "y"}]})
            .to_string(),
        )
        .unwrap();
        // бюджет 1: расширение обязано вытеснить соседей, но сохранить сид
        for _ in 0..3 {
            let hits = g.query_expanded("x", 2, 1, 4, 0.6);
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].id, "x");
        }
        // decay=0 → побитно база
        let base = g.query("x", 2, 50);
        let nod = g.query_expanded("x", 2, 50, 4, 0.0);
        assert_eq!(base.len(), nod.len());
    }
}
// ═══ КОНЕЦ ТЕСТОВ ГРАФОВОГО РАСШИРЕНИЯ ═══

//! Границы идентификаторов без regex (этап 6): замена `\\bfrom\\b` → `to`
//! токенайзером. Слово-символ — как `\\w` в Unicode-режиме regex-крейта:
//! Alphabetic ∪ M ∪ Nd ∪ Pc ∪ Join_Control. Таблица диапазонов
//! (`word_ranges.rs`) сгенерирована тестом `generate_word_ranges` по таблицам
//! самого regex-крейта; эквивалентность доказана тестом
//! `replace_all_matches_regex_reference` (regex — только под `cfg(test)`).

#[path = "word_ranges.rs"]
mod ranges;

#[inline]
pub fn is_word(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphanumeric() || c == '_';
    }
    let cp = c as u32;
    ranges::RANGES
        .binary_search_by(|&(a, b)| {
            if cp < a {
                std::cmp::Ordering::Greater
            } else if cp > b {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

#[inline]
fn boundary(prev: Option<char>, cur: Option<char>) -> bool {
    is_word(prev.unwrap_or('\0')) != is_word(cur.unwrap_or('\0'))
}

/// Все непересекающиеся вхождения `from` по границам слова (как
/// `regex::Regex::new(r"\\b{from}\\b").replace_all(line, NoExpand(to))`).
pub fn replace_all(line: &str, from: &str, to: &str) -> String {
    if from.is_empty() {
        return insert_at_boundaries(line, to);
    }
    if !line.contains(from) {
        return line.to_string();
    }
    let (first, last) = (
        from.chars().next().expect("a non-empty string"),
        from.chars().next_back().expect("a non-empty string"),
    );
    let mut out = String::with_capacity(line.len());
    let (mut pos, mut base, mut prev) = (0usize, 0usize, None);
    'outer: loop {
        for (s, c) in line[base..].char_indices() {
            let s = base + s;
            if line[s..].starts_with(from) {
                let e = s + from.len();
                let next = line[e..].chars().next();
                if boundary(prev, Some(first)) && boundary(Some(last), next) {
                    out.push_str(&line[pos..s]);
                    out.push_str(to);
                    pos = e;
                    base = e;
                    prev = Some(last);
                    continue 'outer;
                }
            }
            prev = Some(c);
        }
        break;
    }
    if pos == 0 {
        return line.to_string();
    }
    out.push_str(&line[pos..]);
    out
}

/// Пустой `from`: как `\\b\\b` — вставка в каждой границе слова.
fn insert_at_boundaries(line: &str, to: &str) -> String {
    let mut out = String::with_capacity(line.len() + to.len());
    let mut prev: Option<char> = None;
    for (s, c) in line.char_indices() {
        if boundary(prev, Some(c)) {
            out.push_str(to);
        }
        prev = Some(c);
        let rest = &line[s..];
        out.push_str(&rest[..c.len_utf8()]);
    }
    if boundary(prev, None) {
        out.push_str(to);
    }
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Генератор таблицы слово-символов (запускается вручную):
    /// `cargo test --release -p brain-rt generate_word_ranges -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn generate_word_ranges() {
        let re = regex::Regex::new(r"^\w$").unwrap();
        let mut buf = [0u8; 4];
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        let mut start: Option<u32> = None;
        let mut prev = 0u32;
        for cp in 0u32..=0x10FFFF {
            if (0xD800..=0xDFFF).contains(&cp) {
                continue;
            }
            let c = char::from_u32(cp).expect("не суррогат");
            if re.is_match(c.encode_utf8(&mut buf)) {
                start.get_or_insert(cp);
                prev = cp;
            } else if let Some(s) = start.take() {
                ranges.push((s, prev));
            }
        }
        if let Some(s) = start {
            ranges.push((s, prev));
        }
        let mut out = String::from(
            "// СГЕНЕРИРОВАНО тестом `word::tests::generate_word_ranges` (regex-крейт, Unicode-таблицы\n\
             // его версии): слово-символы `\\w` = Alphabetic ∪ M ∪ Nd ∪ Pc ∪ Join_Control.\n\
             // Перегенерация: cargo test --release -p brain-rt generate_word_ranges -- --ignored --nocapture\n\
             pub(super) static RANGES: &[(u32, u32)] = &[\n",
        );
        for (a, b) in &ranges {
            out.push_str(&format!("    (0x{a:04X}, 0x{b:04X}),\n"));
        }
        out.push_str("];\n");
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/apply/word_ranges.rs");
        std::fs::write(path, &out).unwrap();
        eprintln!(
            "word_ranges: {} диапазонов, {} байт",
            ranges.len(),
            out.len()
        );
        let re = regex::Regex::new(r"\b\b").unwrap();
        for s in ["ab cd", "a+b", "", " x", "x ", "a1_b-бв"] {
            eprintln!(
                "empty-from regex {:?} -> {:?}",
                s,
                re.replace_all(s, regex::NoExpand("<>"))
            );
        }
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    /// Доказательство эквивалентности с regex-эталоном: 12 000 сгенерированных
    /// случаев, 0 расхождений.
    #[test]
    fn replace_all_matches_regex_reference() {
        const ALPHA: &str = "abcXYZ019_абвгдеАБВГДЕЁёαιβγΩλΣ";
        const PUNCT: &str = " .,;:()[]{}<>=+-*/&|^!~?@#$%'\"\\\t«»—…";
        let alpha: Vec<char> = ALPHA.chars().collect();
        let punct: Vec<char> = PUNCT.chars().collect();
        let mut rng = Rng(0x5EED_1234_ABCD);
        let id = |rng: &mut Rng| -> String {
            (0..1 + rng.below(4))
                .map(|_| alpha[rng.below(alpha.len())])
                .collect()
        };
        let mut mismatches = 0usize;
        for case in 0..12_000 {
            let from = id(&mut rng);
            let mut to = id(&mut rng);
            match rng.below(5) {
                0 => to.push('$'),
                1 => to.push_str("${1}"),
                2 => to.push('\\'),
                3 => to.push_str("$1"),
                _ => to.push_str("}{$"),
            }
            let mut line = String::new();
            for _ in 0..=rng.below(14) {
                match rng.below(5) {
                    0 => line.push_str(&id(&mut rng)),
                    1 => line.push(punct[rng.below(punct.len())]),
                    2 => line.push_str(&from),
                    3 => {
                        // `from` внутри более длинного идентификатора
                        line.push(alpha[rng.below(alpha.len())]);
                        line.push_str(&from);
                        line.push(alpha[rng.below(alpha.len())]);
                    }
                    _ => line.push('ю'),
                }
            }
            let re = regex::Regex::new(&format!(r"\b{}\b", regex::escape(&from))).unwrap();
            let expected = re.replace_all(&line, regex::NoExpand(&to)).into_owned();
            let got = replace_all(&line, &from, &to);
            if expected != got {
                mismatches += 1;
                if mismatches <= 5 {
                    eprintln!(
                        "РАСХОЖДЕНИЕ {case}: line={line:?} from={from:?} to={to:?} regex={expected:?} ours={got:?}"
                    );
                }
            }
        }
        assert_eq!(mismatches, 0, "расхождений с regex-эталоном");
    }

    #[test]
    fn simple_cases() {
        assert_eq!(replace_all("foo = bar", "foo", "baz"), "baz = bar");
        assert_eq!(replace_all("foobar foo", "foo", "x"), "foobar x");
        assert_eq!(replace_all("a.b a_b", "b", "X"), "a.X a_b");
        assert_eq!(replace_all("поиск по-русски", "по", "X"), "поиск X-русски");
        assert_eq!(replace_all("def foo3(x):", "foo3", "$bar"), "def $bar(x):");
    }
}

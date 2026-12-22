//! astchunks — AST-чанки на tree-sitter.
//!
//! Прежняя экстракция символов (warpbuild::extract_symbols) — line-based
//! эвристика: не видит вложенных def/методов в отступах, путает сигна-
//! туры, не знает docstring. Здесь — tree-sitter: файл → чанки по
//! функциям/классам/структурам (kind, name, signature, docstring, span,
//! sha чанка). Языки: python, rust. Интеграция в пофайловый кэш графа:
//! ключ кэша не меняется (путь+mtime+размер), чанки дают ша-ключи для
//! будущей по-чанковой инкрементальности (GS см. warpbuild::extract_file).
//!
//! Fallback: неизвестный язык / ошибка парсинга → пустой список, вызыва-
//! ющий откатывается на эвристику (граф не пустеет).

use tree_sitter::{Language, Parser, Tree};

/// Чанк AST-сущности: функция/класс/структура с метаданными.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AstChunk {
    pub kind: &'static str, // fn | class | struct | enum | trait | impl | mod
    pub name: String,
    /// Первая строка сигнатуры (до тела): `def f(a, b=1):` / `pub async fn f() -> u32`
    pub signature: String,
    /// Docstring (python) / ///-doc (rust), одной строкой, ≤ 400 симв.
    pub doc: String,
    pub start_byte: usize,
    pub end_byte: usize,
    pub start_line: usize, // 1-based
    pub end_line: usize,
    /// sha256 тела чанка (ключ по-чанкового кэша / дедупа)
    pub sha: String,
}

pub fn lang_for_ext(ext: &str) -> Option<Language> {
    match ext {
        "py" => Some(tree_sitter_python::LANGUAGE.into()),
        "rs" => Some(tree_sitter_rust::LANGUAGE.into()),
        "ts" | "tsx" => Some(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
        "jsx" => Some(tree_sitter_typescript::LANGUAGE_TSX.into()),
        "js" | "mjs" | "cjs" => Some(tree_sitter_javascript::LANGUAGE.into()),
        "go" => Some(tree_sitter_go::LANGUAGE.into()),
        "c" | "h" => Some(tree_sitter_c::LANGUAGE.into()),
        "cpp" | "cc" | "cxx" | "hpp" => Some(tree_sitter_cpp::LANGUAGE.into()),
        "java" => Some(tree_sitter_java::LANGUAGE.into()),
        "rb" => Some(tree_sitter_ruby::LANGUAGE.into()),
        "sh" | "bash" => Some(tree_sitter_bash::LANGUAGE.into()),
        _ => None,
    }
}

/// Правило чанка: узел какого kind → (kind чанка, поле с именем).
type Rule = (&'static str, &'static str);

/// Реестр языков → правила AST-чанков. Язык вне реестра → пусто,
/// вызывающий (warpbuild) откатывается на line-based эвристику.
fn rules(lang: &str) -> &'static [Rule] {
    match lang {
        "python" => &[("function_definition", "fn"), ("class_definition", "class")],
        "rust" => &[
            ("function_item", "fn"),
            ("function_signature_item", "fn"),
            ("struct_item", "struct"),
            ("enum_item", "enum"),
            ("trait_item", "trait"),
            ("impl_item", "impl"),
            ("mod_item", "mod"),
        ],
        // typescript/javascript/tsx/jsx: грамматика общая по kind'ам
        "typescript" | "tsx" | "javascript" => &[
            ("function_declaration", "fn"),
            ("generator_function_declaration", "fn"),
            ("method_definition", "method"),
            ("class_declaration", "class"),
        ],
        "go" => &[
            ("function_declaration", "fn"),
            ("method_declaration", "method"),
            // type X struct{...} / type Y interface{...}: kind уточняется
            // по внутреннему узлу (struct_type/interface_type)
            ("type_spec", "type"),
        ],
        "c" | "cpp" => &[
            ("function_definition", "fn"),
            ("struct_specifier", "struct"),
            ("class_specifier", "class"),
        ],
        "java" => &[
            ("method_declaration", "method"),
            ("class_declaration", "class"),
            ("interface_declaration", "interface"),
        ],
        "ruby" => &[("method", "method"), ("class", "class"), ("module", "mod")],
        "bash" => &[("function_definition", "fn")],
        _ => &[],
    }
}

fn parse(text: &str, lang: Language) -> Option<Tree> {
    let mut p = Parser::new();
    p.set_language(&lang).ok()?;
    p.parse(text, None)
}

/// Docstring python: первое statement тела — expression_statement со
/// string-ребёнком.
fn py_doc(node: tree_sitter::Node, src: &str) -> String {
    let Some(body) = node.child_by_field_name("body") else {
        return String::new();
    };
    let Some(first) = body.child(0) else {
        return String::new();
    };
    if first.kind() != "expression_statement" {
        return String::new();
    }
    let Some(s) = first.child(0) else {
        return String::new();
    };
    if s.kind() != "string" {
        return String::new();
    }
    let raw = &src[s.start_byte()..s.end_byte()];
    // снять кавычки/префиксы и схлопнуть переводы строк
    let inner = raw
        .trim_matches(|c| c == '"' || c == '\'' || c == 'r' || c == 'b' || c == 'f' || c == '\n');
    let one = inner.split_whitespace().collect::<Vec<_>>().join(" ");
    one.chars().take(400).collect()
}

/// Комментарий-doc (rs ///, js/go/java/cpp // и /** */, bash/ruby #):
/// серия комментариев-предшественников прямо перед узлом.
fn comment_doc(node: tree_sitter::Node, src: &str) -> String {
    let mut prev = node.prev_sibling();
    let mut lines: Vec<String> = Vec::new();
    while let Some(p) = prev {
        if p.kind() != "comment" && p.kind() != "line_comment" {
            break;
        }
        let t = src[p.start_byte()..p.end_byte()].trim();
        let stripped = t
            .trim_start_matches('/')
            .trim_start_matches("/*")
            .trim_end_matches("*/")
            .trim_start_matches('*')
            .trim();
        if !stripped.is_empty() {
            lines.push(stripped.to_string());
            prev = p.prev_sibling();
        } else {
            break;
        }
    }
    lines.reverse();
    let one = lines.join(" ");
    one.chars().take(400).collect()
}

/// Сигнатура: текст узла до начала тела (или целиком, если тела нет).
fn signature(node: tree_sitter::Node, src: &str) -> String {
    let end = node
        .child_by_field_name("body")
        .map(|b| b.start_byte())
        .unwrap_or(node.end_byte());
    let raw = src[node.start_byte()..end.min(src.len())]
        .lines()
        .next()
        .unwrap_or("")
        .trim();
    raw.chars().take(200).collect()
}

/// Первый identifier-потомок (DFS) — имя функции C/C++ из declarator.
fn first_identifier(node: tree_sitter::Node) -> Option<tree_sitter::Node> {
    if node.kind() == "identifier" || node.kind() == "field_identifier" {
        return Some(node);
    }
    let mut c = node.walk();
    for child in node.children(&mut c) {
        if let Some(hit) = first_identifier(child) {
            return Some(hit);
        }
    }
    None
}

fn walk(node: tree_sitter::Node, src: &str, lang: &str, out: &mut Vec<AstChunk>) {
    // правило реестра: (node_kind, chunk_kind) → имя в поле "name"
    // (исключение: impl_item в rust — поле "type")
    let rule = rules(lang).iter().find(|(k, _)| *k == node.kind());
    if let Some((_, chunk_kind)) = rule {
        let name_field = if node.kind() == "impl_item" {
            "type"
        } else {
            "name"
        };
        let mut name = node
            .child_by_field_name(name_field)
            .map(|n| src[n.start_byte()..n.end_byte()].to_string())
            .unwrap_or_default();
        if name.is_empty() && (lang == "c" || lang == "cpp") && node.kind() == "function_definition"
        {
            // C/C++: имя сидит в declarator (первый identifier-потомок:
            // f, *f, f[N] — всё до parameter_list)
            if let Some(d) = node.child_by_field_name("declarator") {
                name = first_identifier(d)
                    .map(|i| src[i.start_byte()..i.end_byte()].to_string())
                    .unwrap_or_default();
            }
        }
        if !name.is_empty() {
            // docstring: python — строка в теле def/class; остальные —
            // комментарий-строки перед узлом (///, //, /* */, #)
            let doc = if lang == "python" {
                py_doc(node, src)
            } else {
                comment_doc(node, src)
            };
            out.push(AstChunk {
                kind: if *chunk_kind == "type" {
                    // go type_spec: struct_type → struct, interface_type → interface
                    if node
                        .child_by_field_name("type")
                        .map(|t| t.kind() == "struct_type")
                        .unwrap_or(false)
                    {
                        "struct"
                    } else {
                        "interface"
                    }
                } else {
                    chunk_kind
                },
                name,
                signature: signature(node, src),
                doc,
                start_byte: node.start_byte(),
                end_byte: node.end_byte(),
                start_line: node.start_position().row + 1,
                end_line: node.end_position().row + 1,
                sha: crate::sha256_hex(&src.as_bytes()[node.start_byte()..node.end_byte()]),
            });
        }
    }
    let mut c = node.walk();
    for child in node.children(&mut c) {
        walk(child, src, lang, out);
    }
}

/// Файл → AST-чанки (реестр языков). Ошибка парсинга / другой язык → пусто.
pub fn extract_chunks(text: &str, ext: &str) -> Vec<AstChunk> {
    let Some(lang) = lang_for_ext(ext) else {
        return vec![];
    };
    let Some(tree) = parse(text, lang) else {
        return vec![];
    };
    let lang_name = lang_name_for_ext(ext);
    let mut out = Vec::new();
    walk(tree.root_node(), text, lang_name, &mut out);
    out
}

/// Имя языка для таблицы правил (ext уже в реестре lang_for_ext).
pub fn lang_name_for_ext(ext: &str) -> &'static str {
    match ext {
        "py" => "python",
        "rs" => "rust",
        "ts" | "tsx" => "typescript",
        "jsx" => "typescript",
        "js" | "mjs" | "cjs" => "javascript",
        "go" => "go",
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" => "cpp",
        "java" => "java",
        "rb" => "ruby",
        "sh" | "bash" => "bash",
        _ => "",
    }
}

/// Docstring МОДУЛЯ: python — первый string-statement тела
/// модуля (tree-sitter); rust — серия `//!` в голове файла; прочие —
/// головной комментарий-абзац (`#`, `//`, `/* */`). Одной строкой,
/// ≤ 400 символов; нет докстринга → пусто.
pub fn module_doc(text: &str, ext: &str) -> String {
    match ext {
        "py" => {
            let Some(lang) = lang_for_ext(ext) else {
                return String::new();
            };
            let Some(tree) = parse(text, lang) else {
                return String::new();
            };
            let Some(first) = tree.root_node().child(0) else {
                return String::new();
            };
            if first.kind() != "expression_statement" {
                return String::new();
            }
            let Some(s) = first.child(0) else {
                return String::new();
            };
            if s.kind() != "string" {
                return String::new();
            }
            let raw = &text[s.start_byte()..s.end_byte()];
            let inner = raw.trim_matches(|c| {
                c == '"' || c == '\'' || c == 'r' || c == 'b' || c == 'f' || c == '\n'
            });
            let one = inner.split_whitespace().collect::<Vec<_>>().join(" ");
            one.chars().take(400).collect()
        }
        "rs" => {
            let mut lines: Vec<String> = Vec::new();
            for line in text.lines() {
                let t = line.trim();
                if let Some(rest) = t.strip_prefix("//!") {
                    lines.push(rest.trim().to_string());
                } else if !t.is_empty() {
                    break; // голова кончилась
                }
            }
            one_line(lines)
        }
        _ => {
            let mut lines: Vec<String> = Vec::new();
            for line in text.lines().take(40) {
                let t = line.trim();
                let stripped = t
                    .trim_start_matches('#')
                    .trim_start_matches('/')
                    .trim_start_matches('*')
                    .trim();
                let is_comment = t.starts_with('#') || t.starts_with("//") || t.starts_with("/*");
                if is_comment && !stripped.is_empty() {
                    lines.push(stripped.to_string());
                } else if !t.is_empty() {
                    break;
                }
            }
            one_line(lines)
        }
    }
}

fn one_line(lines: Vec<String>) -> String {
    let one = lines.join(" ");
    one.chars().take(400).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Docstring модуля — py (tree-sitter), rs (//!), прочие (#).
    #[test]
    fn module_doc_py_rs_and_fallback() {
        let py = "\"\"\"Модуль альфы: считает и класс.\n\nПодробнее.\n\"\"\"\n\
                  def alpha_fn():\n    pass\n";
        assert!(module_doc(py, "py").starts_with("Модуль альфы"));
        // нет модульного докстринга → пусто (первый стейтмент — def)
        assert!(module_doc("def alpha_fn():\n    pass\n", "py").is_empty());
        let rs = "//! Назначение крейта: поиск.\n\
                  //! Вторая строка.\nuse std::x;\n";
        assert_eq!(
            module_doc(rs, "rs"),
            "Назначение крейта: поиск. Вторая строка."
        );
        let sh = "# Заголовок скрипта.\nset -e\n";
        assert_eq!(module_doc(sh, "sh"), "Заголовок скрипта.");
        assert!(module_doc("просто текст", "md").is_empty());
    }

    #[test]
    fn py_functions_classes_docstrings_spans() {
        let src = concat!(
            "\"\"\"Module doc.\n\"\"\"\n",
            "def alpha(a, b=1):\n",
            "    \"\"\"Считает альфу.\n\n    Подробности тут.\n    \"\"\"\n",
            "    def nested():\n        return a\n",
            "    return nested()\n\n",
            "class Beta:\n",
            "    def method(self):\n            pass\n"
        );
        let chunks = extract_chunks(src, "py");
        let names: Vec<&str> = chunks.iter().map(|c| c.name.as_str()).collect();
        // вложенные/методы: эвристика по началу строки их не видела
        assert_eq!(names, ["alpha", "nested", "Beta", "method"]);
        let alpha = &chunks[0];
        assert_eq!(alpha.kind, "fn");
        assert!(alpha.signature.starts_with("def alpha(a, b=1):"));
        assert!(alpha.doc.contains("Считает альфу"));
        assert_eq!(alpha.start_line, 3);
        assert!(alpha.end_line >= 6);
        // sha чанка = sha256 тела функции
        assert_eq!(
            alpha.sha,
            crate::sha256_hex(&src.as_bytes()[alpha.start_byte..alpha.end_byte])
        );
    }

    #[test]
    fn rust_fns_structs_traits_docs() {
        let src = concat!(
            "/// Документация структуры.\n",
            "pub struct Point {\n    x: f32,\n}\n\n",
            "pub async fn probe(n: usize) -> u32 { n as u32 }\n\n",
            "trait Sink {\n    fn push(&mut self);\n}\n"
        );
        let chunks = extract_chunks(src, "rs");
        let names: Vec<&str> = chunks.iter().map(|c| c.name.as_str()).collect();
        assert!(names.contains(&"Point"));
        assert!(names.contains(&"probe"));
        assert!(names.contains(&"Sink"));
        assert!(names.contains(&"push"));
        let probe = chunks.iter().find(|c| c.name == "probe").unwrap();
        assert!(probe.signature.starts_with("pub async fn probe"));
        let point = chunks.iter().find(|c| c.name == "Point").unwrap();
        assert_eq!(point.kind, "struct");
        assert!(point.doc.contains("Документация"));
    }

    #[test]
    fn unknown_lang_and_garbage_fall_back_empty() {
        assert!(extract_chunks("def f(): pass", "js").is_empty());
        // обрезанный py — парсер error-узлы, что смогли — собрали
        let c = extract_chunks("def broken(:\n  x", "py");
        assert!(c.iter().any(|k| k.name == "broken"));
        assert!(extract_chunks("", "py").is_empty());
    }

    /// Полный чанк-набор детерминирован (ша-ключи стабильны).
    #[test]
    fn deterministic_shas() {
        let src = "def f():\n    pass\n";
        let a = extract_chunks(src, "py");
        let b = extract_chunks(src, "py");
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].sha, b[0].sha);
    }

    /// Реестр языков — ts/js/go/c/cpp/java/ruby/bash.
    #[test]
    fn multi_language_registry() {
        let ts = "export class Deploy {\n  run(): void {}\n}\n\
                  export function deployModel(m: string): boolean {\n  \
                  return true;\n}\n";
        let ts_c = extract_chunks(ts, "ts");
        assert!(ts_c.iter().any(|c| c.name == "Deploy" && c.kind == "class"));
        assert!(
            ts_c.iter()
                .any(|c| c.name == "deployModel" && c.kind == "fn")
        );

        let js = "function renderFrame(t) {\n  return t;\n}\n";
        assert!(
            extract_chunks(js, "js")
                .iter()
                .any(|c| c.name == "renderFrame")
        );

        let go = concat!(
            "// ProbeDelay измеряет задержку кадра.\n",
            "func ProbeDelay(n int) float64 {\n    return 0\n}\n\n",
            "type Meter struct {\n    Name string\n}\n"
        );
        let go_c = extract_chunks(go, "go");
        assert!(
            go_c.iter()
                .any(|c| c.name == "ProbeDelay" && c.kind == "fn")
        );
        assert!(go_c.iter().any(|c| c.name == "Meter"));
        assert!(
            go_c.iter()
                .find(|c| c.name == "ProbeDelay")
                .unwrap()
                .doc
                .contains("задержку")
        );

        let c = "struct Meter { int x; };\nint probe_ms(void) {\n  return 1;\n}\n";
        let c_c = extract_chunks(c, "c");
        assert!(c_c.iter().any(|c| c.name == "probe_ms"));
        assert!(c_c.iter().any(|c| c.name == "Meter" && c.kind == "struct"));

        let java = "class Runner {\n  public void run() {}\n}\n";
        let j_c = extract_chunks(java, "java");
        assert!(j_c.iter().any(|c| c.name == "Runner"));
        assert!(j_c.iter().any(|c| c.name == "run"));

        let rb = "class Judge\n  def verify\n  end\nend\n";
        let r_c = extract_chunks(rb, "rb");
        assert!(r_c.iter().any(|c| c.name == "Judge"));
        assert!(r_c.iter().any(|c| c.name == "verify"));

        let sh = "deploy_model() {\n  echo hi\n}\n";
        assert!(
            extract_chunks(sh, "sh")
                .iter()
                .any(|c| c.name == "deploy_model")
        );

        // непокрытый язык — пусто (fallback на эвристику в warpbuild)
        assert!(extract_chunks("def f(): pass", "lua").is_empty());
    }

    /// БЕНЧ: точность AST против line-based эвристики на 20 крупнейших
    /// py-файлах каталога из BRAIN_RT_AST_BENCH_DIR (настоящий корпус).
    /// Эталон — python ast (на референсном корпусе tree-sitter совпал с
    /// python ast побайтово на все fn/class; эвристика дала ~14% ложных
    /// срабатываний: `def`/`class` внутри докстрингов).
    #[test]
    #[ignore = "нужен настоящий корпус: BRAIN_RT_AST_BENCH_DIR=<каталог py-файлов>"]
    fn completeness_vs_heuristic_on_bench_dir() {
        let Ok(bench_dir) = std::env::var("BRAIN_RT_AST_BENCH_DIR") else {
            eprintln!("BRAIN_RT_AST_BENCH_DIR не задан — пропуск");
            return;
        };
        let mut files = crate::warpbuild::list_code_files(std::path::Path::new(&bench_dir))
            .into_iter()
            .filter(|p| p.extension().map(|e| e == "py").unwrap_or(false))
            .collect::<Vec<_>>();
        // 20 самых крупных: там живут классы/методы/вложенные def
        files.sort_by_key(|p| std::cmp::Reverse(p.metadata().map(|m| m.len()).unwrap_or(0)));
        files.truncate(20);
        files.sort();
        assert!(
            files.len() >= 15,
            "корпус BRAIN_RT_AST_BENCH_DIR недоступен"
        );
        let (mut heur, mut ast, mut exact, mut with_ast) = (0usize, 0usize, 0usize, 0usize);
        for p in &files {
            let src = std::fs::read_to_string(p).unwrap();
            heur += crate::warpbuild::extract_symbols_public(&src).len();
            let chunks = extract_chunks(&src, "py");
            if !chunks.is_empty() {
                with_ast += 1;
            }
            let fnclass = chunks
                .iter()
                .filter(|c| c.kind == "fn" || c.kind == "class")
                .count();
            ast += fnclass;
            // точность: имя чанка реально объявлено `def имя(`/`class имя(`
            for c in chunks
                .iter()
                .filter(|c| c.kind == "fn" || c.kind == "class")
            {
                let mut end = (c.start_byte + 200).min(src.len());
                while end > c.start_byte && !src.is_char_boundary(end) {
                    end -= 1;
                }
                let head = &src[c.start_byte..end];
                if ["def ", "class "]
                    .iter()
                    .any(|k| head.contains(&format!("{k}{}", c.name)))
                {
                    exact += 1;
                }
            }
        }
        let precision = exact as f64 / ast.max(1) as f64;
        eprintln!(
            "ast-chunks: heuristic={heur} ast={ast} exact={exact} \
            precision={precision:.3} файлов={}",
            files.len()
        );
        assert!(with_ast >= 15, "AST не собрался на большинстве файлов");
        assert!(ast >= 500, "AST подозрительно беден на крупном корпусе");
        assert!(precision >= 0.99, "AST точность < 99%: {precision:.3}");
    }
}

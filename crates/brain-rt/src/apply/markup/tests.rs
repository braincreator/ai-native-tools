//! Ручные тесты JSON и JSONL: ожидаемый текст выписан буквально.

use serde_json::json;

use crate::apply::apply_markup;

fn run(text: &str, path: &str, program: serde_json::Value) -> String {
    apply_markup(text, path, program.as_array().unwrap())
        .unwrap_or_else(|e| panic!("an Ok was expected, got Err: {e}"))
        .new_text
}

fn err(text: &str, path: &str, program: serde_json::Value) -> String {
    apply_markup(text, path, program.as_array().unwrap())
        .err()
        .unwrap_or_else(|| panic!("an Err was expected, got Ok"))
        .message
}

const P2: &str = r#"{
  "root": {
    "children": [
      {
        "id": "a",
        "style": {
          "bg": "red"
        }
      },
      {
        "id": "b"
      }
    ],
    "title": "t"
  }
}
"#;

#[test]
fn json_pretty_2_set_leaf() {
    let got = run(
        P2,
        "s.json",
        json!([{"op": "set", "args": ["/root/children/0/style/bg", "blue"]}]),
    );
    assert_eq!(
        got,
        r#"{
  "root": {
    "children": [
      {
        "id": "a",
        "style": {
          "bg": "blue"
        }
      },
      {
        "id": "b"
      }
    ],
    "title": "t"
  }
}
"#
    );
}

#[test]
fn json_pretty_4_insert_last_dash() {
    let src = r#"{
    "root": {
        "children": [
            {
                "id": "a"
            }
        ]
    }
}
"#;
    assert_eq!(
        run(
            src,
            "s.json",
            json!([{"op": "insert", "args": ["/root/children/-", {"id": "c"}]}])
        ),
        r#"{
    "root": {
        "children": [
            {
                "id": "a"
            },
            {
                "id": "c"
            }
        ]
    }
}
"#
    );
    // единица отступа не зашита: 3 пробела определяются по файлу
    let src3 = "{\n   \"a\": [\n      1\n   ]\n}\n";
    assert_eq!(
        run(
            src3,
            "s.json",
            json!([{"op": "insert", "args": ["/a/-", 2]}])
        ),
        "{\n   \"a\": [\n      1,\n      2\n   ]\n}\n"
    );
}

#[test]
fn json_tabs() {
    let src = "{\n\t\"a\": 1,\n\t\"b\": [\n\t\t1\n\t]\n}\n";
    assert_eq!(
        run(src, "s.json", json!([{"op": "set", "args": ["/b/0", 2]}])),
        "{\n\t\"a\": 1,\n\t\"b\": [\n\t\t2\n\t]\n}\n"
    );
    assert_eq!(
        run(
            src,
            "s.json",
            json!([{"op": "insert", "args": ["/b/-", 2]}])
        ),
        "{\n\t\"a\": 1,\n\t\"b\": [\n\t\t1,\n\t\t2\n\t]\n}\n"
    );
}

#[test]
fn json_minified() {
    let src = "{\"a\":1,\"b\":[1,2]}";
    assert_eq!(
        run(src, "s.json", json!([{"op": "set", "args": ["/b/0", 9]}])),
        "{\"a\":1,\"b\":[9,2]}"
    );
    assert_eq!(
        run(
            src,
            "s.json",
            json!([{"op": "insert", "args": ["/b/-", 3]}])
        ),
        "{\"a\":1,\"b\":[1,2,3]}"
    );
    assert_eq!(
        run(
            src,
            "s.json",
            json!([{"op": "insert", "args": ["/b/0", 0]}])
        ),
        "{\"a\":1,\"b\":[0,1,2]}"
    );
    assert_eq!(
        run(
            src,
            "s.json",
            json!([{"op": "insert", "args": ["/c", "x"]}])
        ),
        "{\"a\":1,\"b\":[1,2],\"c\":\"x\"}"
    );
    assert_eq!(
        run(
            src,
            "s.json",
            json!([{"op": "insert", "args": ["/d", {"k": [true, null]}]}])
        ),
        "{\"a\":1,\"b\":[1,2],\"d\":{\"k\":[true,null]}}"
    );
    // минифицированно, но с пробелами — пробелы сохраняются
    let sp = "{ \"a\": 1, \"b\": [1, 2] }";
    assert_eq!(
        run(sp, "s.json", json!([{"op": "insert", "args": ["/b/-", 3]}])),
        "{ \"a\": 1, \"b\": [1, 2, 3] }"
    );
    assert_eq!(
        run(sp, "s.json", json!([{"op": "insert", "args": ["/c", "x"]}])),
        "{ \"a\": 1, \"b\": [1, 2], \"c\": \"x\" }"
    );
    // многострочное значение в минифицированном файле печатается в одну строку
    assert_eq!(
        run(
            sp,
            "s.json",
            json!([{"op": "set", "args": ["/a", {"x": [1, 2]}]}])
        ),
        "{ \"a\": {\"x\": [1, 2]}, \"b\": [1, 2] }"
    );
    // оба шага одной программой
    assert_eq!(
        run(
            sp,
            "s.json",
            json!([{"op": "insert", "args": ["/b/-", 3]}, {"op": "insert", "args": ["/c", "x"]}])
        ),
        "{ \"a\": 1, \"b\": [1, 2, 3], \"c\": \"x\" }"
    );
}

#[test]
fn json_empty_object_and_array_get_first() {
    // по стилю файла: pretty — с переносами и отступом
    assert_eq!(
        run(
            "{\n  \"a\": {}\n}\n",
            "s.json",
            json!([{"op": "insert", "args": ["/a/b", 1]}])
        ),
        "{\n  \"a\": {\n    \"b\": 1\n  }\n}\n"
    );
    assert_eq!(
        run(
            "{\n  \"a\": []\n}\n",
            "s.json",
            json!([{"op": "insert", "args": ["/a/-", 1]}])
        ),
        "{\n  \"a\": [\n    1\n  ]\n}\n"
    );
    // минифицированный — без
    assert_eq!(
        run(
            "{\"a\":{}}",
            "s.json",
            json!([{"op": "insert", "args": ["/a/b", 1]}])
        ),
        "{\"a\":{\"b\":1}}"
    );
    assert_eq!(
        run(
            "{\"a\":[]}",
            "s.json",
            json!([{"op": "insert", "args": ["/a/-", 1]}])
        ),
        "{\"a\":[1]}"
    );
    assert_eq!(
        run("{}", "s.json", json!([{"op": "insert", "args": ["/b", 1]}])),
        "{\"b\":1}"
    );
    assert_eq!(
        run(
            "{ }",
            "s.json",
            json!([{"op": "insert", "args": ["/b", 1]}])
        ),
        "{ \"b\":1 }"
    );
}

#[test]
fn json_remove_last_takes_comma_and_line() {
    assert_eq!(
        run(
            P2,
            "s.json",
            json!([{"op": "remove", "args": ["/root/children/1"]}])
        ),
        r#"{
  "root": {
    "children": [
      {
        "id": "a",
        "style": {
          "bg": "red"
        }
      }
    ],
    "title": "t"
  }
}
"#
    );
    // первый элемент: запятая после него
    assert_eq!(
        run(
            P2,
            "s.json",
            json!([{"op": "remove", "args": ["/root/children/0"]}])
        ),
        r#"{
  "root": {
    "children": [
      {
        "id": "b"
      }
    ],
    "title": "t"
  }
}
"#
    );
    // первый член объекта уходит вместе со своим ключом
    assert_eq!(
        run(
            "{\"a\": 1, \"b\": 2}",
            "s.json",
            json!([{"op": "remove", "args": ["/a"]}])
        ),
        "{\"b\": 2}"
    );
    assert_eq!(
        run(
            "{\n  \"a\": {\n    \"x\": 1\n  },\n  \"b\": 2\n}\n",
            "s.json",
            json!([{"op": "remove", "args": ["/a/x"]}])
        ),
        "{\n  \"a\": {},\n  \"b\": 2\n}\n"
    );
    // единственный — контейнер пустеет
    assert_eq!(
        run(
            "{\n  \"a\": {\n    \"b\": 1\n  }\n}\n",
            "s.json",
            json!([{"op": "remove", "args": ["/a/b"]}])
        ),
        "{\n  \"a\": {}\n}\n"
    );
    assert_eq!(
        run(
            "{\"a\": [1]}",
            "s.json",
            json!([{"op": "remove", "args": ["/a/0"]}])
        ),
        "{\"a\": []}"
    );
}

#[test]
fn json_insert_last_adds_comma() {
    assert_eq!(
        run(
            P2,
            "s.json",
            json!([{"op": "insert", "args": ["/root/children/-", {"id": "c"}]}])
        ),
        r#"{
  "root": {
    "children": [
      {
        "id": "a",
        "style": {
          "bg": "red"
        }
      },
      {
        "id": "b"
      },
      {
        "id": "c"
      }
    ],
    "title": "t"
  }
}
"#
    );
    // в середину, по индексу
    assert_eq!(
        run(
            P2,
            "s.json",
            json!([{"op": "insert", "args": ["/root/children/1", 0]}])
        ),
        r#"{
  "root": {
    "children": [
      {
        "id": "a",
        "style": {
          "bg": "red"
        }
      },
      0,
      {
        "id": "b"
      }
    ],
    "title": "t"
  }
}
"#
    );
}

#[test]
fn json_multiline_value_indent() {
    assert_eq!(
        run(
            P2,
            "s.json",
            json!([{"op": "set", "args": ["/root/children/1", {"id": "b", "style": {"bg": "green", "fg": "white"}}]}])
        ),
        r#"{
  "root": {
    "children": [
      {
        "id": "a",
        "style": {
          "bg": "red"
        }
      },
      {
        "id": "b",
        "style": {
          "bg": "green",
          "fg": "white"
        }
      }
    ],
    "title": "t"
  }
}
"#
    );
    // массив объектов в конце массива
    assert_eq!(
        run(
            P2,
            "s.json",
            json!([{"op": "insert", "args": ["/root/children/-", [{"x": 1}, {"x": 2}]]}])
        ),
        r#"{
  "root": {
    "children": [
      {
        "id": "a",
        "style": {
          "bg": "red"
        }
      },
      {
        "id": "b"
      },
      [
        {
          "x": 1
        },
        {
          "x": 2
        }
      ]
    ],
    "title": "t"
  }
}
"#
    );
}

#[test]
fn json_strings_escapes_unicode_numbers_untouched() {
    let src = "{\"a\\nb\": \"x\\u00e9\", \"c\": \"юникод\", \"d\": \"q\\\"q\", \"n1\": 1.0, \"n2\": 1e5, \"n3\": 0.10}";
    assert_eq!(
        run(
            src,
            "s.json",
            json!([{"op": "set", "args": ["/c", "стр\"ока\n"]}])
        ),
        "{\"a\\nb\": \"x\\u00e9\", \"c\": \"стр\\\"ока\\n\", \"d\": \"q\\\"q\", \"n1\": 1.0, \"n2\": 1e5, \"n3\": 0.10}"
    );
    // ключ с escape адресуется декодированно
    assert_eq!(
        run(src, "s.json", json!([{"op": "set", "args": ["/a\nb", 1]}])),
        "{\"a\\nb\": 1, \"c\": \"юникод\", \"d\": \"q\\\"q\", \"n1\": 1.0, \"n2\": 1e5, \"n3\": 0.10}"
    );
    // число вне правки не нормализуется
    assert_eq!(
        run(src, "s.json", json!([{"op": "set", "args": ["/n2", 2]}])),
        "{\"a\\nb\": \"x\\u00e9\", \"c\": \"юникод\", \"d\": \"q\\\"q\", \"n1\": 1.0, \"n2\": 2, \"n3\": 0.10}"
    );
    // новый ключ с юникодом и кавычкой
    assert_eq!(
        run(
            "{\"k\": 1}",
            "s.json",
            json!([{"op": "insert", "args": ["/ключ\"с\"кавычкой", "значение"]}])
        ),
        "{\"k\": 1, \"ключ\\\"с\\\"кавычкой\": \"значение\"}"
    );
}

#[test]
fn json_pointer_rfc6901_and_filters() {
    assert_eq!(
        run(
            "{\"a/b\": {\"c~d\": 1}}",
            "s.json",
            json!([{"op": "set", "args": ["/a~1b/c~0d", 2]}])
        ),
        "{\"a/b\": {\"c~d\": 2}}"
    );
    // фильтр «поле=значение» на массиве; у объекта такой шаг — буквальный ключ
    let src = "{\"items\": {\"id=5\": \"literal\"}, \"list\": [{\"id\": \"5\"}, {\"id\": \"6\"}]}";
    assert_eq!(
        run(
            src,
            "s.json",
            json!([{"op": "set", "args": ["/items/id=5", "changed"]}])
        ),
        "{\"items\": {\"id=5\": \"changed\"}, \"list\": [{\"id\": \"5\"}, {\"id\": \"6\"}]}"
    );
    assert_eq!(
        run(
            src,
            "s.json",
            json!([{"op": "set", "args": ["/list/id=6/id", "six"]}])
        ),
        "{\"items\": {\"id=5\": \"literal\"}, \"list\": [{\"id\": \"5\"}, {\"id\": \"six\"}]}"
    );
    assert_eq!(
        run(
            "{\"a\": {\"b=1\": 2}}",
            "s.json",
            json!([{"op": "set", "args": ["/a/b=1", 3]}])
        ),
        "{\"a\": {\"b=1\": 3}}"
    );
    // индекс с ведущим нулём — не индекс (RFC 6901)
    assert!(err("[1]", "s.json", json!([{"op": "set", "args": ["/00", 2]}])).contains("00"));
    assert!(err("{}", "s.json", json!([{"op": "set", "args": ["/a~2b", 2]}])).contains("~"));
}

#[test]
fn json_move_rename_root() {
    assert_eq!(
        run(
            P2,
            "s.json",
            json!([{"op": "move", "args": ["/root/children/0", "/root/children/-"]}])
        ),
        r#"{
  "root": {
    "children": [
      {
        "id": "b"
      },
      {
        "id": "a",
        "style": {
          "bg": "red"
        }
      }
    ],
    "title": "t"
  }
}
"#
    );
    // перенос в другую глубину: отступы перестраиваются
    assert_eq!(
        run(
            P2,
            "s.json",
            json!([{"op": "move", "args": ["/root/children/0/style", "/root/style"]}])
        ),
        r#"{
  "root": {
    "children": [
      {
        "id": "a"
      },
      {
        "id": "b"
      }
    ],
    "title": "t",
    "style": {
      "bg": "red"
    }
  }
}
"#
    );
    assert_eq!(
        run(
            P2,
            "s.json",
            json!([{"op": "rename_key", "args": ["/root/title", "name"]}])
        ),
        r#"{
  "root": {
    "children": [
      {
        "id": "a",
        "style": {
          "bg": "red"
        }
      },
      {
        "id": "b"
      }
    ],
    "name": "t"
  }
}
"#
    );
    assert_eq!(
        run(P2, "s.json", json!([{"op": "set", "args": ["", {"x": 1}]}])),
        "{\n  \"x\": 1\n}\n"
    );
}

#[test]
fn json_errors_name_the_path() {
    let e = err(
        P2,
        "s.json",
        json!([{"op": "set", "args": ["/root/children/5/style/bg", 1]}]),
    );
    assert!(e.contains("/root/children/5") && e.contains("set"), "{e}");
    let e = err(
        P2,
        "s.json",
        json!([{"op": "remove", "args": ["/root/nope"]}]),
    ); // missing trigger
    assert!(e.contains("/root/nope") && e.contains("remove"), "{e}");
    let e = err(
        P2,
        "s.json",
        json!([{"op": "set", "args": ["/root/title/x", 1]}]),
    );
    assert!(e.contains("scalar"), "{e}");
    assert!(
        err(
            P2,
            "s.json",
            json!([{"op": "set", "args": ["/root/new", 1]}])
        )
        .contains("set")
    );
    assert!(
        err(
            P2,
            "s.json",
            json!([{"op": "insert", "args": ["/root/title", 1]}])
        )
        .contains("already exists")
    );
    assert!(
        err(
            P2,
            "s.json",
            json!([{"op": "insert", "args": ["/root/children/7", 1]}])
        )
        .contains("7")
    );
    // переименование в тот же ключ — допустимо (ничего не меняется)
    assert_eq!(
        run(
            P2,
            "s.json",
            json!([{"op": "rename_key", "args": ["/root/children/0/id", "id"]}])
        ),
        P2
    );
    assert!(
        !err(
            P2,
            "s.json",
            json!([{"op": "rename_key", "args": ["/root/title", "children"]}])
        )
        .is_empty(),
        "dup key"
    );
    assert!(
        err(
            "{\"a\":1,}",
            "s.json",
            json!([{"op": "set", "args": ["/a", 2]}])
        )
        .contains("JSON")
    );
    assert!(
        err(
            "{\"a\":1} x",
            "s.json",
            json!([{"op": "set", "args": ["/a", 2]}])
        )
        .contains("garbage")
    );
    assert!(err("[1,]", "s.json", json!([{"op": "remove", "args": ["/0"]}])).contains("JSON"));
    assert!(
        err(
            "{\"a\":\"\x01\"}",
            "s.json",
            json!([{"op": "set", "args": ["/a", 2]}])
        )
        .contains("control character")
    );
    assert!(
        err(
            "{\"a\":\"\\ud800\"}",
            "s.json",
            json!([{"op": "set", "args": ["/a", 2]}])
        )
        .contains("surrogate")
    );
    assert!(
        err(
            "{\"a\":01}",
            "s.json",
            json!([{"op": "set", "args": ["/a", 2]}])
        )
        .contains("JSON")
    );
    // структурная операция на файле неизвестного расширения — Err
    assert!(
        err(
            P2,
            "s.txt",
            json!([{"op": "set", "args": ["/root/title", "x"]}])
        )
        .contains("unknown extension")
    );
    assert!(
        err(P2, "", json!([{"op": "set", "args": ["/root/title", "x"]}]))
            .contains("unknown extension")
    );
    // строчные примитивы на json работают как раньше
    assert_eq!(
        run(
            "{\"a\":1}",
            "s.json",
            json!([{"op": "add_line", "args": [0, "// x\n"]}])
        ),
        "// x\n{\"a\":1}"
    );
    assert_eq!(
        run(
            "{\n  \"a\": 1\n}\n",
            "s.json",
            json!([{"op": "remove_line", "args": [1]}])
        ),
        "{\n}\n"
    );
    // многошаговая программа с ошибкой в середине — Err
    let e = err(
        P2,
        "s.json",
        json!([{"op": "set", "args": ["/root/title", "T"]}, {"op": "remove", "args": ["/root/ghost"]}, {"op": "set", "args": ["/root/title", "U"]}]),
    );
    assert!(e.contains("/root/ghost"), "{e}");
}

#[test]
fn json_programs_counters_signature_changed() {
    let out = apply_markup(
        P2,
        "s.json",
        &[
            json!({"op": "set", "args": ["/root/title", "T"]}),
            json!({"op": "insert", "args": ["/root/children/-", {"id": "c"}]}),
        ],
    )
    .unwrap();
    // схема сигнатуры та же, что у строчных примитивов (объект → «?»)
    assert_eq!(out.signature, "set:s,s|insert:s,?");
    assert_eq!((out.add_lines, out.remove_lines), (3, 0));
    // диапазоны: вне них старый и новый текст совпадают байт-в-бит
    let (old, new) = (P2.as_bytes(), out.new_text.as_bytes());
    let (mut op, mut np) = (0usize, 0usize);
    for r in &out.changed {
        assert_eq!(&old[op..r[0]], &new[np..r[2]]);
        op = r[1];
        np = r[3];
    }
    assert_eq!(&old[op..], &new[np..]);
    assert_eq!(out.changed.len(), 2);
}

// ── JSONL ─────────────────────────────────────────────────────────────

const J: &str = "{\"id\": \"a\", \"n\": 1}\n{\"id\": \"b\", \"n\": 2}\n{\"id\": \"c\", \"n\": 3}\n";

#[test]
fn jsonl_ops() {
    // фильтр находит первую запись с полем; нетронутые строки — байт-в-бит
    assert_eq!(
        run(
            J,
            "s.jsonl",
            json!([{"op": "set_record", "args": ["id=b", "/n", 20]}])
        ),
        "{\"id\": \"a\", \"n\": 1}\n{\"id\": \"b\", \"n\": 20}\n{\"id\": \"c\", \"n\": 3}\n"
    );
    assert_eq!(
        run(
            J,
            "s.ndjson",
            json!([{"op": "set_record", "args": [0, "/n", 10]}])
        ),
        "{\"id\": \"a\", \"n\": 10}\n{\"id\": \"b\", \"n\": 2}\n{\"id\": \"c\", \"n\": 3}\n"
    );
    assert_eq!(
        run(
            J,
            "s.jsonl",
            json!([{"op": "set_record", "args": ["id=c", "/tag", "x"]} ])
        ),
        "{\"id\": \"a\", \"n\": 1}\n{\"id\": \"b\", \"n\": 2}\n{\"id\": \"c\", \"n\": 3, \"tag\": \"x\"}\n"
    );
    assert_eq!(
        run(
            "{\"id\": \"x\", \"name\": \"b\"}\n{\"id\": \"b\"}\n",
            "s.jsonl",
            json!([{"op": "set_record", "args": ["id=b", "/hit", 1]}])
        ),
        "{\"id\": \"x\", \"name\": \"b\"}\n{\"id\": \"b\", \"hit\": 1}\n"
    );
    assert_eq!(
        run(
            J,
            "s.jsonl",
            json!([{"op": "append_record", "args": [{"id": "d"}]}])
        ),
        "{\"id\": \"a\", \"n\": 1}\n{\"id\": \"b\", \"n\": 2}\n{\"id\": \"c\", \"n\": 3}\n{\"id\":\"d\"}\n"
    );
    assert_eq!(
        run(
            J,
            "s.jsonl",
            json!([{"op": "insert_record", "args": [1, {"id": "z"}]}])
        ),
        "{\"id\": \"a\", \"n\": 1}\n{\"id\":\"z\"}\n{\"id\": \"b\", \"n\": 2}\n{\"id\": \"c\", \"n\": 3}\n"
    );
    assert_eq!(
        run(
            J,
            "s.jsonl",
            json!([{"op": "remove_record", "args": ["id=a"]}])
        ),
        "{\"id\": \"b\", \"n\": 2}\n{\"id\": \"c\", \"n\": 3}\n"
    );
    assert_eq!(
        run(J, "s.jsonl", json!([{"op": "remove_record", "args": [2]}])),
        "{\"id\": \"a\", \"n\": 1}\n{\"id\": \"b\", \"n\": 2}\n"
    );
    // хвосты: без перевода, пустые строки в конце, пустой файл, \r\n
    assert_eq!(
        run(
            "{\"a\":1}\n{\"b\":2}",
            "s.jsonl",
            json!([{"op": "remove_record", "args": [1]}])
        ),
        "{\"a\":1}"
    );
    assert_eq!(
        run(
            "{\"a\":1}\n{\"b\":2}",
            "s.jsonl",
            json!([{"op": "remove_record", "args": [0]}])
        ),
        "{\"b\":2}"
    );
    assert_eq!(
        run(
            "{\"a\":1}\n\n",
            "s.jsonl",
            json!([{"op": "append_record", "args": [{"b": 2}]}])
        ),
        "{\"a\":1}\n{\"b\":2}\n\n"
    );
    assert_eq!(
        run(
            "{\"a\":1}",
            "s.jsonl",
            json!([{"op": "append_record", "args": [2]}])
        ),
        "{\"a\":1}\n2\n"
    );
    assert_eq!(
        run(
            "",
            "s.jsonl",
            json!([{"op": "append_record", "args": [{"a": 1}]}])
        ),
        "{\"a\":1}\n"
    );
    assert_eq!(
        run(
            "{\"a\":1}\r\n{\"b\":2}\r\n",
            "s.jsonl",
            json!([{"op": "set_record", "args": [1, "/b", 3]}])
        ),
        "{\"a\":1}\r\n{\"b\":3}\r\n"
    );
}

#[test]
fn jsonl_errors() {
    assert!(err(J, "s.jsonl", json!([{"op": "remove_record", "args": [5]}])).contains("5"));
    assert!(
        err(
            J,
            "s.jsonl",
            json!([{"op": "insert_record", "args": [4, 1]}])
        )
        .contains("4")
    );
    assert!(
        err(
            J,
            "s.jsonl",
            json!([{"op": "set_record", "args": ["id=zzz", "/n", 1]}])
        )
        .contains("id=zzz")
    );
    // последний шаг пути — новый ключ (upsert), а промежуточный обязан существовать
    assert!(
        err(
            J,
            "s.jsonl",
            json!([{"op": "set_record", "args": [1, "/ghost/x", 1]}])
        )
        .contains("/ghost")
    );
    assert!(
        err(
            "{\"a\":1}\n\n{\"b\":2}\n",
            "s.jsonl",
            json!([{"op": "set_record", "args": [1, "/b", 3]}])
        )
        .contains("empty line")
    );
    assert!(
        err(
            "{\"a\":1}\n{b:2}\n",
            "s.jsonl",
            json!([{"op": "set_record", "args": [0, "/a", 3]}])
        )
        .contains("JSON")
    );
    assert!(
        err(
            J,
            "s.jsonl",
            json!([{"op": "set_record", "args": ["index", "/n", 1]}])
        )
        .contains("sel")
    );
    // многошаговая программа с ошибкой в середине — Err
    assert!(err(J, "s.jsonl", json!([{"op": "set_record", "args": [0, "/n", 9]}, {"op": "remove_record", "args": [7]}])).contains("7"));
}

#[test]
fn jsonl_counters_changed() {
    let out = apply_markup(
        J,
        "s.jsonl",
        &[json!({"op": "append_record", "args": [{"id": "d"}]})],
    )
    .unwrap();
    assert_eq!((out.add_lines, out.remove_lines), (1, 0));
    let (n, m) = (J.len(), J.len() + "{\"id\":\"d\"}\n".len());
    assert_eq!(out.changed, vec![[n, n, n, m]]);
}

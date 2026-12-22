//! Ручные тесты HTML/XML и CSS: ожидаемый текст выписан буквально.

use serde_json::json;

use crate::apply::apply_markup;

fn run(text: &str, path: &str, program: serde_json::Value) -> String {
    apply_markup(text, path, program.as_array().unwrap())
        .unwrap_or_else(|e| panic!("ожидался Ok, получен Err: {e}"))
        .new_text
}

/// Программа из JSON-текста (для строк, которые нельзя писать внутри json!).
fn j(program: &str) -> serde_json::Value {
    serde_json::from_str(program).expect("тестовая программа — JSON")
}

fn err(text: &str, path: &str, program: serde_json::Value) -> String {
    apply_markup(text, path, program.as_array().unwrap())
        .err()
        .unwrap_or_else(|| panic!("ожидался Err, получен Ok"))
        .message
}

const H: &str = r#"<!DOCTYPE html>
<html>
<head>
  <title>T</title>
</head>
<body class="page">
  <div id="main" data-x='1'>
    <p class="a">one</p>
    <p class="a b">two</p>
    <!-- <div>commented</div> -->
    <img src="a.png" alt="">
    <script>var s = "</div>"; if (a < b) {}</script>
    <ul>
      <li>1</li>
    </ul>
  </div>
</body>
</html>
"#;

#[test]
fn html_attr_three_quote_kinds() {
    let src = r#"<a href="x" data-a='1' data-b=2>text</a>"#;
    assert_eq!(
        run(
            src,
            "a.html",
            json!([{"op": "set_attr", "args": ["a", "href", "y"]}])
        ),
        r#"<a href="y" data-a='1' data-b=2>text</a>"#
    );
    assert_eq!(
        run(
            src,
            "a.html",
            json!([{"op": "set_attr", "args": ["a", "data-a", "2"]}])
        ),
        r#"<a href="x" data-a='2' data-b=2>text</a>"#
    );
    assert_eq!(
        run(
            src,
            "a.html",
            json!([{"op": "set_attr", "args": ["a", "data-b", "3"]}])
        ),
        r#"<a href="x" data-a='1' data-b=3>text</a>"#
    );
    // значение с кавычкой и амперсандом экранируется под кавычку атрибута
    assert_eq!(
        run(
            src,
            "a.html",
            json!([{"op": "set_attr", "args": ["a", "href", "say \"hi\" & go"]} ])
        ),
        r#"<a href="say &quot;hi&quot; &amp; go" data-a='1' data-b=2>text</a>"#
    );
    assert_eq!(
        run(
            src,
            "a.html",
            json!([{"op": "set_attr", "args": ["a", "data-a", "it's"]} ])
        ),
        r#"<a href="x" data-a='it&#39;s' data-b=2>text</a>"#
    );
    // новое значение не помещается без кавычек — атрибут получает кавычки
    assert_eq!(
        run(
            src,
            "a.html",
            json!([{"op": "set_attr", "args": ["a", "data-b", "x y"]} ])
        ),
        r#"<a href="x" data-a='1' data-b="x y">text</a>"#
    );
    // новый атрибут, атрибут без значения, удаление
    assert_eq!(
        run(
            src,
            "a.html",
            json!([{"op": "set_attr", "args": ["a", "title", "t"]} ])
        ),
        r#"<a href="x" data-a='1' data-b=2 title="t">text</a>"#
    );
    assert_eq!(
        run(
            src,
            "a.html",
            json!([{"op": "remove_attr", "args": ["a", "data-a"]} ])
        ),
        r#"<a href="x" data-b=2>text</a>"#
    );
    assert_eq!(
        run(
            "<input disabled value=\"x\">",
            "a.html",
            json!([{"op": "set_attr", "args": ["input", "disabled", "1"]} ])
        ),
        r#"<input disabled="1" value="x">"#
    );
    assert_eq!(
        run(
            "<input disabled value=\"x\">",
            "a.html",
            json!([{"op": "remove_attr", "args": ["input", "disabled"]} ])
        ),
        r#"<input value="x">"#
    );
    // `<div >`: имеющиеся пробелы используются
    assert_eq!(
        run(
            "<div >",
            "a.html",
            json!([{"op": "set_attr", "args": ["div", "id", "x"]} ])
        ),
        r#"<div id="x">"#
    );
    // сущность в значении: селектор сравнивает декодированное значение
    assert_eq!(
        run(
            r#"<a href="?a=1&amp;b=2">x</a>"#,
            "a.html",
            json!([{"op": "set_attr", "args": ["a[href=\"?a=1&b=2\"]", "title", "t"]}])
        ),
        r#"<a href="?a=1&amp;b=2" title="t">x</a>"#
    );
}

#[test]
fn html_void_and_self_closing() {
    assert_eq!(
        run(
            r#"<img src="a.png">"#,
            "a.html",
            json!([{"op": "set_attr", "args": ["img", "src", "b.png"]}])
        ),
        r#"<img src="b.png">"#
    );
    assert_eq!(
        run(
            r#"<br>"#,
            "a.html",
            json!([{"op": "set_attr", "args": ["br", "id", "x"]}])
        ),
        r#"<br id="x">"#
    );
    assert_eq!(
        run(
            r#"<hr/>"#,
            "a.html",
            json!([{"op": "set_attr", "args": ["hr", "id", "x"]}])
        ),
        r#"<hr id="x"/>"#
    );
    assert!(
        err(
            r#"<br>"#,
            "a.html",
            json!([{"op": "insert_child", "args": ["br", -1, "<i>x</i>"]}])
        )
        .contains("void")
    );
    // XML: `<el/>` раскрывается в `<el>…</el>`
    assert_eq!(
        run(
            r#"<svg><rect width="1"/><text/></svg>"#,
            "a.svg",
            json!([{"op": "set_attr", "args": ["rect", "width", 2]}])
        ),
        r#"<svg><rect width="2"/><text/></svg>"#
    );
    assert_eq!(
        run(
            r#"<svg><text/></svg>"#,
            "a.svg",
            json!([{"op": "set_text", "args": ["text", "Hi <b>"]}])
        ),
        r#"<svg><text>Hi &lt;b&gt;</text></svg>"#
    );
    assert_eq!(
        run(
            r#"<svg><g/></svg>"#,
            "a.svg",
            json!([{"op": "insert_child", "args": ["g", -1, "<circle r=\"1\"/>"]} ])
        ),
        r#"<svg><g><circle r="1"/></g></svg>"#
    );
    // XML строгий: имена с учётом регистра
    assert!(
        err(
            r#"<svg><rect width="1"/></svg>"#,
            "a.svg",
            json!([{"op": "set_attr", "args": ["Rect", "width", 2]}])
        )
        .contains("Rect")
    );
    assert!(
        err(
            r#"<Doc><Item/></Doc>"#,
            "a.xml",
            json!([{"op": "set_text", "args": ["item", "x"]}])
        )
        .contains("item")
    );
}

#[test]
fn html_comment_rawtext_escaping() {
    // комментарий с <div> внутри не является элементом
    assert_eq!(
        run(
            H,
            "a.html",
            json!([{"op": "set_text", "args": ["p[1]", "two!"]}])
        ),
        H.replace(r#"<p class="a b">two</p>"#, r#"<p class="a b">two!</p>"#)
    );
    assert!(
        !err(
            H,
            "a.html",
            json!([{"op": "set_text", "args": ["div[1]", "x"]}])
        )
        .is_empty(),
        "comment is not a div"
    );
    // сырой текст script с </div> внутри — один текстовый узел
    assert_eq!(
        run(
            H,
            "a.html",
            json!([{"op": "set_attr", "args": ["script", "src", "x.js"]}])
        ),
        H.replace("    <script>", "    <script src=\"x.js\">")
    );
    // set_text на div заменяет всё содержимое — script не «спасает» </div>
    assert_eq!(
        run(
            "<div id=\"main\"><script>\"</div>\"</script></div>",
            "a.html",
            json!([{"op": "set_text", "args": ["#main", "gone"]}])
        ),
        r#"<div id="main">gone</div>"#
    );
    // экранирование текста; сырым элементам — как есть
    assert_eq!(
        run(
            "<p></p>",
            "a.html",
            json!([{"op": "set_text", "args": ["p", "a < b & \"c\""]} ])
        ),
        r#"<p>a &lt; b &amp; "c"</p>"#
    );
    assert_eq!(
        run(
            "<script></script>",
            "a.html",
            j(r#"[{"op": "set_text", "args": ["script", "if (a < b) { x(); }"]}]"#)
        ),
        r#"<script>if (a < b) { x(); }</script>"#
    );
    assert_eq!(
        run(
            "<textarea></textarea>",
            "a.html",
            json!([{"op": "set_text", "args": ["textarea", "1 < 2"]} ])
        ),
        r#"<textarea>1 &lt; 2</textarea>"#
    );
    assert_eq!(
        run(
            "<p></p>",
            "a.html",
            json!([{"op": "set_html", "args": ["p", "<b>bold</b> &amp; <i>i</i>"]}])
        ),
        r#"<p><b>bold</b> &amp; <i>i</i></p>"#
    );
}

#[test]
fn html_insert_into_empty_and_all_flag() {
    assert_eq!(
        run(
            "<ul></ul>",
            "a.html",
            json!([{"op": "insert_child", "args": ["ul", -1, "<li>a</li>"]}])
        ),
        r#"<ul><li>a</li></ul>"#
    );
    assert_eq!(
        run(
            "<ul>\n</ul>",
            "a.html",
            json!([{"op": "insert_child", "args": ["ul", -1, "<li>a</li>"]}])
        ),
        "<ul>\n  <li>a</li>\n</ul>"
    );
    let ul = "<ul>\n  <li>1</li>\n</ul>";
    assert_eq!(
        run(
            ul,
            "a.html",
            json!([{"op": "insert_child", "args": ["ul", -1, "<li>2</li>"]}])
        ),
        "<ul>\n  <li>1</li>\n  <li>2</li>\n</ul>"
    );
    assert_eq!(
        run(
            ul,
            "a.html",
            json!([{"op": "insert_child", "args": ["ul", 0, "<li>0</li>"]}])
        ),
        "<ul>\n  <li>0</li>\n  <li>1</li>\n</ul>"
    );
    assert_eq!(
        run(
            "<ul><li>1</li></ul>",
            "a.html",
            json!([{"op": "insert_child", "args": ["ul", -1, "<li>2</li>"]}])
        ),
        r#"<ul><li>1</li><li>2</li></ul>"#
    );
    assert!(
        err(
            ul,
            "a.html",
            json!([{"op": "insert_child", "args": ["ul", 5, "<li>2</li>"]}])
        )
        .contains("5")
    );
    // all: true на классе
    let two = r#"<div class="x"></div><span class="x y"></span>"#;
    assert_eq!(
        run(
            two,
            "a.html",
            json!([{"op": "add_class", "args": [".x", "z", true]}])
        ),
        r#"<div class="x z"></div><span class="x y z"></span>"#
    );
    assert_eq!(
        run(
            two,
            "a.html",
            json!([{"op": "add_class", "args": [".x", "z"]}])
        ),
        r#"<div class="x z"></div><span class="x y"></span>"#
    );
    assert_eq!(
        run(
            two,
            "a.html",
            json!([{"op": "remove_class", "args": [".x", "x", true]}])
        ),
        r#"<div class=""></div><span class="y"></span>"#
    );
    assert_eq!(
        run(
            two,
            "a.html",
            json!([{"op": "set_text", "args": [".x", "!", true]}])
        ),
        r#"<div class="x">!</div><span class="x y">!</span>"#
    );
    assert_eq!(
        run(
            r#"<p class="a b c"></p>"#,
            "a.html",
            json!([{"op": "remove_class", "args": ["p", "b"]}])
        ),
        r#"<p class="a c"></p>"#
    );
    assert_eq!(
        run(
            r#"<p class="a b c"></p>"#,
            "a.html",
            json!([{"op": "remove_class", "args": ["p", "a"]}])
        ),
        r#"<p class="b c"></p>"#
    );
    assert_eq!(
        run(
            r#"<p class="a b c"></p>"#,
            "a.html",
            json!([{"op": "remove_class", "args": ["p", "c"]}])
        ),
        r#"<p class="a b"></p>"#
    );
    assert_eq!(
        run(
            r#"<p class="a"></p>"#,
            "a.html",
            json!([{"op": "add_class", "args": ["p", "a"]}])
        ),
        r#"<p class="a"></p>"#
    );
    assert_eq!(
        run(
            r#"<p></p>"#,
            "a.html",
            json!([{"op": "add_class", "args": ["p", "a b"]}])
        ),
        r#"<p class="a b"></p>"#
    );
}

#[test]
fn html_selectors_and_structural_ops() {
    // комбинаторы «ребёнок» и «потомок», индекс среди подходящих, [attr=value]
    assert_eq!(
        run(
            H,
            "a.html",
            json!([{"op": "set_text", "args": ["div > p[0]", "ONE"]}])
        ),
        H.replace(r#"<p class="a">one</p>"#, r#"<p class="a">ONE</p>"#)
    );
    assert_eq!(
        run(
            H,
            "a.html",
            json!([{"op": "set_attr", "args": ["#main .a.b", "data-y", "2"]}])
        ),
        H.replace(
            r#"<p class="a b">two</p>"#,
            r#"<p class="a b" data-y="2">two</p>"#
        )
    );
    assert_eq!(
        run(
            H,
            "a.html",
            json!([{"op": "set_attr", "args": ["[data-x=1]", "data-x", "2"]}])
        ),
        H.replace(r#"data-x='1'"#, r#"data-x='2'"#)
    );
    assert_eq!(
        run(
            H,
            "a.html",
            json!([{"op": "set_attr", "args": ["body img", "loading", "lazy"]}])
        ),
        H.replace(
            r#"<img src="a.png" alt="">"#,
            r#"<img src="a.png" alt="" loading="lazy">"#
        )
    );
    assert_eq!(
        run(
            H,
            "a.html",
            json!([{"op": "remove_element", "args": ["script"]}])
        ),
        H.replace(
            "    <script>var s = \"</div>\"; if (a < b) {}</script>\n",
            ""
        )
    );
    assert_eq!(
        run(
            H,
            "a.html",
            json!([{"op": "wrap_element", "args": ["img", "<figure>", "</figure>"]}])
        ),
        H.replace(
            r#"<img src="a.png" alt="">"#,
            r#"<figure><img src="a.png" alt=""></figure>"#
        )
    );
    assert_eq!(
        run(
            H,
            "a.html",
            json!([{"op": "replace_element", "args": ["p[0]", "<h2>one</h2>"]}])
        ),
        H.replace(r#"<p class="a">one</p>"#, r#"<h2>one</h2>"#)
    );
    assert_eq!(
        run(
            H,
            "a.html",
            json!([{"op": "insert_before", "args": ["img", "<hr>"]}])
        ),
        H.replace(
            r#"    <img src="a.png" alt="">"#,
            r#"    <hr><img src="a.png" alt="">"#
        )
    );
    assert_eq!(
        run(
            H,
            "a.html",
            json!([{"op": "set_html", "args": ["ul", "<li>a</li><li>b</li>"]}])
        ),
        H.replace(
            "<ul>\n      <li>1</li>\n    </ul>",
            r#"<ul><li>a</li><li>b</li></ul>"#
        )
    );
    assert!(
        err(
            H,
            "a.html",
            json!([{"op": "set_text", "args": [".ghost", "x"]}])
        )
        .contains(".ghost")
    );
    assert!(
        err(
            H,
            "a.html",
            json!([{"op": "set_text", "args": ["p[7]", "x"]}])
        )
        .contains("7")
    );
    assert!(
        err(
            H,
            "a.html",
            json!([{"op": "set_text", "args": ["p > ", "x"]}])
        )
        .contains("selector")
    );
    // регистр имён в HTML не важен, исходная запись имён сохраняется
    assert_eq!(
        run(
            r#"<DIV CLASS="a"></DIV>"#,
            "a.html",
            json!([{"op": "add_class", "args": ["div", "b"]}])
        ),
        r#"<DIV CLASS="a b"></DIV>"#
    );
    assert_eq!(
        run(
            r#"<DIV CLASS="a"></DIV>"#,
            "a.html",
            json!([{"op": "remove_attr", "args": ["DIV", "CLASS"]}])
        ),
        r#"<DIV></DIV>"#
    );
    // необязательные закрывающие теги HTML закрываются неявно
    assert_eq!(
        run(
            "<ul><li>a<li>b</ul><p>one<p>two",
            "a.html",
            json!([{"op": "set_text", "args": ["li[1]", "B"]}])
        ),
        "<ul><li>a<li>B</ul><p>one<p>two"
    );
    assert_eq!(
        run(
            "<ul><li>a<li>b</ul><p>one<p>two",
            "a.html",
            json!([{"op": "remove_element", "args": ["li[1]"]}])
        ),
        "<ul><li>a</ul><p>one<p>two"
    );
    assert_eq!(
        run(
            "<table><tr><td>1<td>2</table>",
            "a.html",
            json!([{"op": "set_text", "args": ["td[1]", "x"]}])
        ),
        "<table><tr><td>1<td>x</table>"
    );
    // шаблоны Jinja / Handlebars — текст
    assert_eq!(
        run(
            "<div>{{ item.name }}</div>",
            "a.html",
            json!([{"op": "set_attr", "args": ["div", "id", "x"]}])
        ),
        r#"<div id="x">{{ item.name }}</div>"#
    );
    assert_eq!(
        run(
            "{% if x %}<div>{% endif %}",
            "a.html",
            json!([{"op": "add_class", "args": ["div", "on"]}])
        ),
        r#"{% if x %}<div class="on">{% endif %}"#
    );
    assert!(crate::apply::markup::l1("{% if x %}<div>{% endif %}", "a.html").is_ok());
}

#[test]
fn xml_strictness_and_balance() {
    // незакрытый элемент — Err
    let e = err(
        "<a><b></a>",
        "a.xml",
        json!([{"op": "set_text", "args": ["b", "x"]}]),
    ); // mismatched
    assert!(e.contains("XML") && e.contains("</b>"), "{e}");
    assert!(
        err(
            "<a><b></b>",
            "a.xml",
            json!([{"op": "set_text", "args": ["b", "x"]}])
        )
        .contains("is not closed")
    );
    assert!(
        err(
            "<a/><b/>",
            "a.xml",
            json!([{"op": "set_text", "args": ["a", "x"]}])
        )
        .contains("root element")
    );
    assert!(
        err(
            "<a x=1/>",
            "a.xml",
            json!([{"op": "set_text", "args": ["a", "x"]}])
        )
        .contains("quoted")
    );
    assert!(
        err(
            "<a x=\"1\" x=\"2\"/>",
            "a.xml",
            json!([{"op": "set_text", "args": ["a", "x"]}])
        )
        .contains("duplicate attribute")
    );
    assert!(
        err(
            "text<a/>",
            "a.xml",
            json!([{"op": "set_text", "args": ["a", "x"]}])
        )
        .contains("outside the root")
    );
    assert!(
        err(
            "<a>1 < 2</a>",
            "a.xml",
            json!([{"op": "set_text", "args": ["a", "x"]}])
        )
        .contains("&lt;")
    );
    // в XML сырых текстовых элементов нет: текст экранируется и в <script>
    assert_eq!(
        run(
            "<r><script>a &lt; b</script></r>",
            "a.xml",
            json!([{"op": "set_text", "args": ["script", "x < y"]}])
        ),
        "<r><script>x &lt; y</script></r>"
    );
    // объявление пространства имён в XML не удаляется, прочие атрибуты — можно
    assert!(
        err(
            "<a xmlns:x=\"u\"><x:b x:c=\"1\"/></a>",
            "a.xml",
            json!([{"op": "remove_attr", "args": ["a", "xmlns:x"]}])
        )
        .contains("xmlns")
    );
    assert_eq!(
        run(
            "<a xmlns:x=\"u\"><x:b x:c=\"1\"/></a>",
            "a.xml",
            json!([{"op": "remove_attr", "args": ["x:b", "x:c"]}])
        ),
        "<a xmlns:x=\"u\"><x:b/></a>"
    );
    // то же в HTML разбирается (как в браузере)
    assert!(crate::apply::markup::l1("<a x=1><b></a>", "a.html").is_ok());
    // вставляемая разметка проверяется на сбалансированность
    assert!(
        err(
            "<ul></ul>",
            "a.html",
            json!([{"op": "insert_child", "args": ["ul", -1, "<li>"]}] )
        )
        .contains("balanced")
    );
    assert!(
        err(
            "<ul></ul>",
            "a.html",
            json!([{"op": "insert_child", "args": ["ul", -1, "</ul>"]}] )
        )
        .contains("balanced")
    );
    assert!(
        err(
            "<p></p>",
            "a.html",
            json!([{"op": "wrap_element", "args": ["p", "<div>", "</span>"]}] )
        )
        .contains("balanced")
    );
    // CDATA, инструкция обработки, комментарий, doctype с внутренним подмножеством
    let x = "<?xml version=\"1.0\"?>\n<!-- c -->\n<!DOCTYPE r [<!ENTITY e \"x\">]>\n<r><![CDATA[a < b && c]]></r>\n";
    assert_eq!(
        run(x, "a.xml", json!([{"op": "set_text", "args": ["r", "y"]}])),
        "<?xml version=\"1.0\"?>\n<!-- c -->\n<!DOCTYPE r [<!ENTITY e \"x\">]>\n<r>y</r>\n"
    );
    // SVG с пространствами имён
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 8 8\"><g id=\"a\"><path d=\"M0 0h8v8z\" fill=\"#0f0\"/></g></svg>";
    assert_eq!(
        run(
            svg,
            "a.svg",
            json!([{"op": "set_attr", "args": ["g > path", "fill", "#f00"]}])
        ),
        svg.replace("#0f0", "#f00")
    );
    // HTML-файл, который движок не разбирает
    // лишний закрывающий тег в HTML-документе игнорируется, селектор всё равно честный
    assert!(
        err(
            "<div><span>x</div></span>",
            "a.html",
            json!([{"op": "set_text", "args": ["p", "x"]}])
        )
        .contains("\"p\"")
    );
    assert!(
        err(
            "<div class=\"x",
            "a.html",
            json!([{"op": "set_text", "args": ["p", "x"]}])
        )
        .contains("HTML")
    );
    // многошаговая программа с ошибкой в середине — Err
    assert!(err("<a x=\"1\"><b/></a>", "a.xml", json!([{"op": "set_attr", "args": ["a", "x", "2"]}, {"op": "remove_element", "args": ["ghost"]}, {"op": "set_attr", "args": ["a", "x", "3"]}])).contains("ghost"));
}

// ── CSS ───────────────────────────────────────────────────────────────

#[test]
fn css_pretty_minified_comment_important_custom() {
    // pretty и minified
    assert_eq!(
        run(
            ".a {\n  color: red;\n}\n",
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "color", "blue"]}])
        ),
        ".a {\n  color: blue;\n}\n"
    );
    assert_eq!(
        run(
            ".a{color:red}",
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "color", "blue"]}])
        ),
        ".a{color:blue}"
    );
    assert_eq!(
        run(
            ".a { color: red; }",
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "color", "blue"]}])
        ),
        ".a { color: blue; }"
    );
    assert_eq!(
        run(
            ".a { COLOR: red; }",
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "color", "blue"]}])
        ),
        ".a { COLOR: blue; }"
    );
    // комментарий между правилами сохранён
    assert_eq!(
        run(
            ".a { color: red; }\n/* note */\n.b { color: green; }\n",
            "s.css",
            json!([{"op": "set_decl", "args": [".b", "color", "blue"]}])
        ),
        ".a { color: red; }\n/* note */\n.b { color: blue; }\n"
    );
    // !important
    assert_eq!(
        run(
            ".a {\n  color: red !important;\n}\n",
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "color", "blue !important"]}])
        ),
        ".a {\n  color: blue !important;\n}\n"
    );
    // новое объявление — построчно, как в блоке
    assert_eq!(
        run(
            ".a {\n  color: red !important;\n}\n",
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "padding", 0]}])
        ),
        ".a {\n  color: red !important;\n  padding: 0;\n}\n"
    );
    assert_eq!(
        run(
            ".a{color:red}",
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "padding", 0]}])
        ),
        ".a{color:red;padding:0;}"
    );
    assert_eq!(
        run(
            ".a { color: red }",
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "padding", 0]}])
        ),
        ".a { color: red; padding: 0; }"
    );
    assert_eq!(
        run(
            ".a { }",
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "padding", 0]}])
        ),
        ".a { padding: 0; }"
    );
    assert_eq!(
        run(
            ".a {\n}\n",
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "padding", 0]}])
        ),
        ".a {\n  padding: 0;\n}\n"
    );
    // кастомное свойство (регистр важен)
    let root = ":root {\n  --x: 1px;\n}\n.a {\n  color: var(--x);\n}\n";
    assert_eq!(
        run(
            root,
            "s.css",
            json!([{"op": "set_decl", "args": [":root", "--x", "2px"]} ])
        ),
        ":root {\n  --x: 2px;\n}\n.a {\n  color: var(--x);\n}\n"
    );
    assert_eq!(
        run(
            root,
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "--y", "red"]} ])
        ),
        ":root {\n  --x: 1px;\n}\n.a {\n  color: var(--x);\n  --y: red;\n}\n"
    );
    // комментарий внутри блока между объявлениями сохранён
    assert_eq!(
        run(
            ".a {\n  color: red; /* c */\n  x: 1;\n}\n",
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "color", "blue"]}])
        ),
        ".a {\n  color: blue; /* c */\n  x: 1;\n}\n"
    );
}

#[test]
fn css_strings_and_nesting() {
    // строка с «;» и «{}» внутри
    assert_eq!(
        run(
            ".a { content: \"a;b{c}\"; }",
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "color", "red"]}])
        ),
        ".a { content: \"a;b{c}\"; color: red; }"
    );
    assert_eq!(
        run(
            ".a { content: \"a;b{c}\"; }",
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "content", "\"x};y\""]}])
        ),
        ".a { content: \"x};y\"; }"
    );
    assert_eq!(
        run(
            "a:not(.x > .y):hover { color: red; }",
            "s.css",
            json!([{"op": "set_decl", "args": ["a:not(.x > .y):hover", "color", "blue"]}])
        ),
        "a:not(.x > .y):hover { color: blue; }"
    );
    assert_eq!(
        run(
            "a[href=\"x:y\"] { color: red; }",
            "s.css",
            json!([{"op": "set_decl", "args": ["a[href=\"x:y\"]", "color", "blue"]}])
        ),
        "a[href=\"x:y\"] { color: blue; }"
    );
    // at-правило с вложенным правилом; контекст задаётся отдельно или «>» в адресе
    let m = "@media (min-width: 600px) {\n  .btn {\n    color: red;\n  }\n}\n.btn {\n  color: green;\n}\n";
    assert_eq!(
        run(
            m,
            "s.css",
            json!([{"op": "set_decl", "args": [".btn", "color", "blue", "@media (min-width: 600px)"]}])
        ),
        "@media (min-width: 600px) {\n  .btn {\n    color: blue;\n  }\n}\n.btn {\n  color: green;\n}\n"
    );
    assert_eq!(
        run(
            m,
            "s.css",
            json!([{"op": "set_decl", "args": ["@media (min-width:600px) > .btn", "color", "blue"]}])
        ),
        "@media (min-width: 600px) {\n  .btn {\n    color: blue;\n  }\n}\n.btn {\n  color: green;\n}\n"
    );
    // без контекста — первый в порядке документа; второй — по индексу среди одинаковых
    assert_eq!(
        run(
            m,
            "s.css",
            json!([{"op": "set_decl", "args": [".btn", "color", "blue"]}])
        ),
        "@media (min-width: 600px) {\n  .btn {\n    color: blue;\n  }\n}\n.btn {\n  color: green;\n}\n"
    );
    assert_eq!(
        run(
            m,
            "s.css",
            json!([{"op": "set_decl", "args": [".btn", "color", "blue", "", 1]}])
        ),
        "@media (min-width: 600px) {\n  .btn {\n    color: red;\n  }\n}\n.btn {\n  color: blue;\n}\n"
    );
    assert_eq!(
        run(
            m,
            "s.css",
            json!([{"op": "set_decl", "args": [".btn", "padding", 0, "@media (min-width: 600px)"]}])
        ),
        "@media (min-width: 600px) {\n  .btn {\n    color: red;\n    padding: 0;\n  }\n}\n.btn {\n  color: green;\n}\n"
    );
    // вложенность и minified at-правило
    assert_eq!(
        run(
            "@media print{.a{color:red}}",
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "color", "blue", "@media print"]}])
        ),
        "@media print{.a{color:blue}}"
    );
    assert!(err(m, "s.css", json!([{"op": "set_decl", "args": [".btn", "color", "blue", "@media (max-width: 600px)"]}])).contains("max-width"));
    // индекс среди одинаковых
    let two = ".a { color: red; }\n.a { color: green; }\n";
    assert_eq!(
        run(
            two,
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "color", "blue"]}])
        ),
        ".a { color: blue; }\n.a { color: green; }\n"
    );
    assert_eq!(
        run(
            two,
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "color", "blue", "", 1]}])
        ),
        ".a { color: red; }\n.a { color: blue; }\n"
    );
    assert!(
        err(
            two,
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "color", "blue", "", 2]}])
        )
        .contains("2")
    );
}

#[test]
fn css_rules() {
    // remove_decl убирает строку
    assert_eq!(
        run(
            ".a {\n  color: red;\n  x: 1;\n}\n",
            "s.css",
            json!([{"op": "remove_decl", "args": [".a", "x"]}])
        ),
        ".a {\n  color: red;\n}\n"
    );
    assert_eq!(
        run(
            ".a {\n  color: red;\n}\n",
            "s.css",
            json!([{"op": "remove_decl", "args": [".a", "color"]}])
        ),
        ".a {\n}\n"
    );
    assert_eq!(
        run(
            ".a { color: red; x: 1; }",
            "s.css",
            json!([{"op": "remove_decl", "args": [".a", "color"]}])
        ),
        ".a { x: 1; }"
    );
    assert!(
        err(
            ".a { color: red; }",
            "s.css",
            json!([{"op": "remove_decl", "args": [".a", "ghost"]}])
        )
        .contains("ghost")
    );
    // add_rule — в стиле документа
    assert_eq!(
        run(
            ".a { color: red; }\n",
            "s.css",
            json!([{"op": "add_rule", "args": [".b", "color: blue"]}])
        ),
        ".a { color: red; }\n.b {\n  color: blue;\n}\n"
    );
    assert_eq!(
        run(
            ".a{color:red}",
            "s.css",
            json!([{"op": "add_rule", "args": [".b", "color: blue"]}])
        ),
        ".a{color:red}.b{color:blue;}"
    );
    assert_eq!(
        run(
            ".a { color: red; }\n\n.b { color: green; }\n",
            "s.css",
            json!([{"op": "add_rule", "args": [".c", {"color": "blue", "padding": "4px"}]}])
        ),
        ".a { color: red; }\n\n.b { color: green; }\n\n.c {\n  color: blue;\n  padding: 4px;\n}\n"
    );
    assert!(
        run(
            ".a {\n    color: red;\n}\n",
            "s.css",
            json!([{"op": "add_rule", "args": [".b", "color: blue"]}])
        )
        .contains(".b {\n    color: blue;\n}")
    );
    // внутри at-правила
    let m = "@media (min-width: 600px) {\n  .btn {\n    color: red;\n  }\n}\n";
    assert_eq!(
        run(
            m,
            "s.css",
            json!([{"op": "add_rule", "args": [".new", "color: x", "@media (min-width: 600px)"]}])
        ),
        "@media (min-width: 600px) {\n  .btn {\n    color: red;\n  }\n  .new {\n    color: x;\n  }\n}\n"
    );
    assert_eq!(
        run(
            m,
            "s.css",
            json!([{"op": "add_rule", "args": [".new", "color: x", "@media (min-width: 600px)", 0]}])
        ),
        "@media (min-width: 600px) {\n  .new {\n    color: x;\n  }\n  .btn {\n    color: red;\n  }\n}\n"
    );
    assert_eq!(
        run(
            "@media print {\n}\n",
            "s.css",
            json!([{"op": "add_rule", "args": [".a", "color: red", "@media print"]}])
        ),
        "@media print {\n  .a {\n    color: red;\n  }\n}\n"
    );
    assert!(
        err(
            m,
            "s.css",
            json!([{"op": "add_rule", "args": [".new", "color: x", "@media print"]}])
        )
        .contains("@media print")
    );
    assert!(
        err(
            m,
            "s.css",
            json!([{"op": "add_rule", "args": [".new", "no-colon"]}])
        )
        .contains(":")
    );
    // remove_rule, replace_selector, append
    assert_eq!(
        run(
            m,
            "s.css",
            json!([{"op": "remove_rule", "args": [".btn", "@media (min-width: 600px)"]}])
        ),
        "@media (min-width: 600px) {\n}\n"
    );
    assert_eq!(
        run(
            m,
            "s.css",
            json!([{"op": "remove_rule", "args": ["@media (min-width: 600px)"]}])
        ),
        ""
    );
    assert_eq!(
        run(
            m,
            "s.css",
            json!([{"op": "replace_selector", "args": [".btn", ".button, .btn", "@media (min-width: 600px)"]}])
        ),
        "@media (min-width: 600px) {\n  .button, .btn {\n    color: red;\n  }\n}\n"
    );
    assert_eq!(
        run(
            ".a { color: red; }",
            "s.css",
            json!([{"op": "append", "args": [".b { color: blue; }"]}])
        ),
        ".a { color: red; }\n.b { color: blue; }"
    );
    assert!(
        err(
            ".a { color: red; }",
            "s.css",
            json!([{"op": "append", "args": [".b { color: blue"]}])
        )
        .contains("CSS")
    );
    assert!(
        err(
            ".a { color red; }",
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "color", "blue"]}])
        )
        .contains("CSS")
    );
    assert!(
        err(
            ".a { color: red;",
            "s.css",
            json!([{"op": "set_decl", "args": [".a", "color", "blue"]}])
        )
        .contains("CSS")
    );
    assert!(
        err(
            ".a { color: red; }",
            "s.css",
            json!([{"op": "remove_rule", "args": [".ghost"]}])
        )
        .contains(".ghost")
    );
    // многошаговая программа с ошибкой в середине — Err
    assert!(err(m, "s.css", json!([{"op": "set_decl", "args": [".btn", "color", "blue"]}, {"op": "remove_rule", "args": [".ghost"]}, {"op": "append", "args": ["x"]}])).contains(".ghost"));
}

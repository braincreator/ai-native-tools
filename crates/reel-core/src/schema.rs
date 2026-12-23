//! The JSON schema of the timeline file, and of the command results.

/// The JSON Schema of the whole timeline document, exactly as `reel schema`
/// prints it. Deterministic: the same build prints the same schema every
/// time.
pub fn timeline_schema() -> serde_json::Value {
    schemars::schema_for!(crate::raw::RawTimeline).to_value()
}

/// What `reel validate` reports: the output size, the frame rate, the length
/// of the video, and the running order of the scenes.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct ValidateResult {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration: f64,
    pub scenes: Vec<SceneInfo>,
}

/// One scene's place in the running order.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct SceneInfo {
    pub id: String,
    pub start: f64,
    pub duration: f64,
}

/// What `reel frame` reports: where the PNG went, its size, and the scene
/// that covers the rendered moment.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct FrameResult {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub scene: String,
    pub scene_time: f64,
}

/// What `reel contact-sheet` reports: where the PNG went, its size, and how
/// many frames the grid holds.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct ContactSheetResult {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub tiles: usize,
}

/// What `reel render` reports: where the MP4 went, the frame grid it was
/// written on, and how the scenes were served from the segment cache.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct RenderResult {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// The length of the encoded video: the frame count over the frame
    /// rate, which equals the timeline's length whenever the duration lands
    /// on the frame grid.
    pub duration: f64,
    /// How many frames the video holds: `round(duration × fps)` from the
    /// timeline, never fewer than one.
    pub frames: u64,
    /// How many scenes' segments came from the cache.
    pub cached: usize,
    /// How many scenes' segments were encoded by this render.
    pub encoded: usize,
}

/// The JSON Schema of the result of `reel validate`.
pub fn validate_result_schema() -> serde_json::Value {
    schemars::schema_for!(ValidateResult).to_value()
}

/// The JSON Schema of the result of `reel frame`.
pub fn frame_result_schema() -> serde_json::Value {
    schemars::schema_for!(FrameResult).to_value()
}

/// The JSON Schema of the result of `reel contact-sheet`.
pub fn contact_sheet_result_schema() -> serde_json::Value {
    schemars::schema_for!(ContactSheetResult).to_value()
}

/// The JSON Schema of the result of `reel render`.
pub fn render_result_schema() -> serde_json::Value {
    schemars::schema_for!(RenderResult).to_value()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_timeline_schema_names_its_top_level_tables() {
        let schema = timeline_schema();
        let props = schema["properties"].as_object().unwrap();
        for name in ["output", "vars", "fonts", "palette", "animations", "scenes"] {
            assert!(props.contains_key(name), "missing {name}");
        }
        assert_eq!(schema["required"], json!(["output", "scenes"]));
    }

    #[test]
    fn items_are_one_of_rect_or_text_or_image() {
        let schema = timeline_schema();
        let text = serde_json::to_string(&schema).unwrap();
        assert!(text.contains("\"rect\""));
        assert!(text.contains("\"text\""));
        assert!(text.contains("\"image\""));
        // The input layers: the schema an agent loads names them too.
        assert!(text.contains("\"terminal\""));
        assert!(text.contains("\"chart\""));
        assert!(text.contains("\"source\""));
    }

    #[test]
    fn the_schema_says_opacity_and_scale_take_no_percent() {
        let schema = timeline_schema();
        let text = serde_json::to_string(&schema).unwrap();
        // The keyframe object carries the rule, since one shared keyframe
        // schema serves every item type and animation.
        assert!(
            text.contains(
                "except opacity and scale, which take a plain number and reject the percent form"
            ),
            "the keyframe description must state the rule"
        );
        // So do the two properties themselves, on both item types.
        let items = &schema["$defs"]["RawItem"]["oneOf"];
        for (index, type_name) in [(0, "rect"), (1, "text")] {
            for name in ["opacity", "scale"] {
                let description = items[index]["properties"][name]["description"]
                    .as_str()
                    .unwrap_or_default();
                assert!(
                    description.to_lowercase().contains("percent"),
                    "{type_name}.{name} must document the rule, and its description is {description:?}"
                );
            }
        }
    }

    #[test]
    fn easing_names_are_listed() {
        let text = serde_json::to_string(&timeline_schema()).unwrap();
        for name in ["linear", "out_cubic", "in_out_expo", "out_back"] {
            assert!(text.contains(name), "missing {name}");
        }
    }

    #[test]
    fn the_schema_is_deterministic() {
        assert_eq!(timeline_schema(), timeline_schema());
    }

    #[test]
    fn the_containers_are_in_the_schema() {
        // The `type` key names row and column like any other item type, and
        // the container's table carries its children.
        let text = serde_json::to_string(&timeline_schema()).unwrap();
        assert!(text.contains("\"row\""), "row is missing");
        assert!(text.contains("\"column\""), "column is missing");
        assert!(text.contains("\"items\""), "the children key is missing");
        let document: toml::Value = toml::from_str(CONTAINER_EXAMPLE).unwrap();
        let value = serde_json::to_value(&document).unwrap();
        assert_eq!(check(&timeline_schema(), &value), Ok(()));
    }

    #[test]
    fn a_rooted_item_without_x_fails_its_own_schema() {
        // A rooted item is placed by x and y, and the resolver reports one
        // without them (`INPUT_TYPE` at its type line), so the schema asks
        // for them: the two stages must agree. The children of a container
        // keep the plain item schema — the container places them, and one
        // that names a position is the resolver's `INPUT_LAYOUT`.
        let text = format!(
            "{CONTAINER_EXAMPLE}\n  [[scenes.items]]\n  type = \"rect\"\n  y = 0\n  w = 10\n  h = 10\n  fill = \"#fff\"\n"
        );
        let document: toml::Value = toml::from_str(&text).unwrap();
        let value = serde_json::to_value(&document).unwrap();
        assert!(
            check(&timeline_schema(), &value).is_err(),
            "a rooted rect without x passed the schema"
        );
        // The same rect with x passes: the requirement is about presence,
        // not about the value.
        let text = text.replace("  y = 0\n", "  x = 0\n  y = 0\n");
        let document: toml::Value = toml::from_str(&text).unwrap();
        let value = serde_json::to_value(&document).unwrap();
        assert_eq!(check(&timeline_schema(), &value), Ok(()));
    }

    /// The container of the design (12.3), on its own: a row with a given
    /// width, a gap, a two-number padding, an align, a fill, a radius, and
    /// two children with no position of their own.
    const CONTAINER_EXAMPLE: &str = r##"
[output]
width = 1920
height = 1080
fps = 30

[vars]
product = "reel"

[fonts]
sans_bold = "fonts/Inter-Bold.ttf"

[[scenes]]
id = "intro"
duration = 3.0

  [[scenes.items]]
  type = "row"
  x = 80
  y = 600
  w = "80%"
  gap = 16
  padding = [24, 32]
  align = "center"
  fill = "#111111"
  radius = 16

  [[scenes.items.items]]
  type = "image"
  path = "img/logo.png"
  h = 48
  fit = "contain"

  [[scenes.items.items]]
  type = "text"
  text = "${product}"
  font = "sans_bold"
  size = 48
  color = "#f0f0f5"
"##;

    /// The rules the schema cannot express belong to resolve, and the two
    /// stages must agree on which is which. A child of a container may
    /// carry no position of its own, but the children keep the plain item
    /// schema — so a document with a child that sets `x` passes the schema,
    /// and resolve is what rejects it (`INPUT_LAYOUT`). A key no table
    /// defines (`fit` on a container, which has no such key) is something
    /// the schema can express, and rejects.
    #[test]
    fn a_child_with_a_position_passes_the_schema_and_fails_resolve() {
        let text = CONTAINER_EXAMPLE;
        let value = serde_json::to_value(toml::from_str::<toml::Value>(text).unwrap()).unwrap();
        assert_eq!(check(&timeline_schema(), &value), Ok(()));
        let child_with_x = text.replace(
            "  [[scenes.items.items]]\n  type = \"image\"\n  path = \"img/logo.png\"\n  h = 48",
            "  [[scenes.items.items]]\n  type = \"image\"\n  path = \"img/logo.png\"\n  x = 0\n  h = 48",
        );
        let value =
            serde_json::to_value(toml::from_str::<toml::Value>(&child_with_x).unwrap()).unwrap();
        assert_eq!(
            check(&timeline_schema(), &value),
            Ok(()),
            "the schema cannot express that a child carries no position"
        );
        let raw: crate::raw::RawTimeline = crate::error::parse(&child_with_x).unwrap();
        let errors = crate::resolved::resolve(&raw, &child_with_x).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_LAYOUT");
    }

    #[test]
    fn a_container_with_a_fit_key_fails_the_schema() {
        let text = CONTAINER_EXAMPLE.replace(
            "  type = \"row\"\n  x = 80",
            "  type = \"row\"\n  fit = \"fill\"\n  x = 80",
        );
        let value = serde_json::to_value(toml::from_str::<toml::Value>(&text).unwrap()).unwrap();
        assert!(
            check(&timeline_schema(), &value).is_err(),
            "fit is no key of a container, and the schema says so"
        );
        // Parse rejects the same document, at parse time.
        let errors = crate::error::parse::<crate::raw::RawTimeline>(&text).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_UNKNOWN_KEY");
    }

    #[test]
    fn the_result_schemas_name_their_fields() {
        let validate = validate_result_schema();
        let properties = validate["properties"].as_object().unwrap();
        for name in ["width", "height", "fps", "duration", "scenes"] {
            assert!(properties.contains_key(name), "missing {name}");
        }
        let scene = validate["$defs"]["SceneInfo"]["properties"]
            .as_object()
            .unwrap();
        for name in ["id", "start", "duration"] {
            assert!(scene.contains_key(name), "missing {name}");
        }
        let frame = frame_result_schema();
        let frame_properties = frame["properties"].as_object().unwrap();
        for name in ["path", "width", "height", "scene", "scene_time"] {
            assert!(frame_properties.contains_key(name), "missing {name}");
        }
        let sheet = contact_sheet_result_schema();
        let sheet_properties = sheet["properties"].as_object().unwrap();
        for name in ["path", "width", "height", "tiles"] {
            assert!(sheet_properties.contains_key(name), "missing {name}");
        }
        let render = render_result_schema();
        let render_properties = render["properties"].as_object().unwrap();
        for name in [
            "path", "width", "height", "fps", "duration", "frames", "cached", "encoded",
        ] {
            assert!(render_properties.contains_key(name), "missing {name}");
        }
        assert_eq!(validate_result_schema(), validate_result_schema());
        assert_eq!(frame_result_schema(), frame_result_schema());
        assert_eq!(contact_sheet_result_schema(), contact_sheet_result_schema());
        assert_eq!(render_result_schema(), render_result_schema());
    }

    #[test]
    fn the_document_from_the_spec_passes_its_own_schema() {
        // The full example of the design, image layer and image scene
        // background included: both arrived in stage 2 and the schema grew
        // with them.
        let document: toml::Value = toml::from_str(SPEC_EXAMPLE).unwrap();
        let value = serde_json::to_value(&document).unwrap();
        assert_eq!(check(&timeline_schema(), &value), Ok(()));
    }

    /// A fit the schema does not name is rejected: `fit` is an enum of
    /// stretch, contain and cover.
    #[test]
    fn an_image_fit_the_schema_does_not_name_fails_the_schema() {
        let text = r#"
[output]
width = 10
height = 10
fps = 30

[[scenes]]
id = "a"
duration = 1.0

  [[scenes.items]]
  type = "image"
  path = "img/logo.png"
  x = 0
  y = 0
  h = 8
  fit = "fill"
"#;
        let value = serde_json::to_value(toml::from_str::<toml::Value>(text).unwrap()).unwrap();
        assert!(check(&timeline_schema(), &value).is_err());
    }

    #[test]
    fn wrong_documents_fail_the_schema() {
        let cases: [(&str, &str); 4] = [
            (
                "fps",
                "[output]\nwidth = 10\nheight = 10\nfps = \"30\"\n[[scenes]]\nid = \"a\"\nduration = 1.0\n",
            ),
            (
                "circle",
                "[output]\nwidth = 10\nheight = 10\nfps = 30\n[fonts]\nsans = \"a.ttf\"\n[[scenes]]\nid = \"a\"\nduration = 1.0\n[[scenes.items]]\ntype = \"circle\"\nx = 0\ny = 0\nw = 1\nh = 1\nfill = \"#fff\"\n",
            ),
            (
                "half",
                "[output]\nwidth = 10\nheight = 10\nfps = 30\n[fonts]\nsans = \"a.ttf\"\n[[scenes]]\nid = \"a\"\nduration = 1.0\n[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = \"half\"\nh = 1\nfill = \"#fff\"\n",
            ),
            // A keyframe's additional properties have no `properties` table to
            // be exempted from, so the boolean value of `x` must be checked
            // against the additionalProperties schema and rejected.
            (
                "keyframe-boolean",
                "[output]\nwidth = 10\nheight = 10\nfps = 30\n[[scenes]]\nid = \"a\"\nduration = 1.0\n[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 1\nh = 1\nfill = \"#fff\"\n[[scenes.items.keys]]\nt = 0.0\nx = true\n",
            ),
        ];
        for (name, text) in cases {
            let value = serde_json::to_value(toml::from_str::<toml::Value>(text).unwrap()).unwrap();
            assert!(
                check(&timeline_schema(), &value).is_err(),
                "{name} passed the schema"
            );
        }
    }

    /// The timeline from the design, section 3, copied verbatim: the image
    /// item and the image scene background included.
    const SPEC_EXAMPLE: &str = r##"
[output]
width = 1920
height = 1080
fps = 30

[vars]
product = "reel"
version = "0.1.0"

[fonts]
sans = "fonts/Inter-Regular.ttf"
sans_bold = "fonts/Inter-Bold.ttf"
mono = "fonts/JetBrainsMono-Regular.ttf"
emoji = "fonts/NotoColorEmoji.ttf"

[palette]
background = "#0f1116"
ink = "#f0f0f5"
accent = [30, 144, 255]

[animations.fade_in]
keys = [{ t = 0.0, opacity = 0.0 }, { t = 0.4, opacity = 1.0, ease = "out_cubic" }]

[animations.slide_up]
keys = [{ t = 0.0, y = "60%" }, { t = 0.5, y = "50%" }]

[[scenes]]
id = "intro"
duration = 3.0
background = "background"

  [[scenes.items]]
  type = "text"
  text = "${product} ${version}"
  font = "sans_bold"
  fallback = ["emoji"]
  size = 96
  color = "ink"
  x = "50%"
  y = "50%"
  anchor = "center"
  animate = "fade_in"

  [[scenes.items]]
  type = "rect"
  x = 80
  y = 80
  w = 640
  h = 260
  radius = 24
  fill = { colors = ["accent", "#0a2a55"], direction = "down" }
  stroke = { color = "ink", width = 3 }

  [[scenes.items.keys]]
  t = 0.5
  x = 80

  [[scenes.items.keys]]
  t = 1.0
  x = 160
  ease = "out_quad"

[[scenes]]
id = "outro"
duration = 2.0
background = { image = "img/backdrop.png", fit = "cover" }

  [[scenes.items]]
  type = "image"
  path = "img/logo.png"
  w = "20%"
  fit = "contain"
  x = "50%"
  y = "50%"
  anchor = "center"
"##;

    /// A small recursive validator, enough for the schema this module
    /// produces: it resolves `$ref` of the form `#/$defs/<name>` against the
    /// schema root and supports `anyOf`, `oneOf`, `enum`, `const`, `type`
    /// (with `integer` accepting a number without a fraction), `properties`,
    /// `required`, `additionalProperties`, `items`, `minItems`, `maxItems`
    /// and `pattern`. The one `pattern` in the schema matches values ending
    /// in `%`, so a plain suffix check stands in for a regex engine.
    /// Keywords the schema does not use (`format`, `minimum` and friends) are
    /// ignored, as JSON Schema says an unknown keyword must be.
    fn check(schema: &serde_json::Value, value: &serde_json::Value) -> Result<(), String> {
        check_against(schema, value, schema)
    }

    /// `root` is the whole schema, so `$ref` can reach `$defs` from anywhere.
    fn check_against(
        schema: &serde_json::Value,
        value: &serde_json::Value,
        root: &serde_json::Value,
    ) -> Result<(), String> {
        if let Some(reference) = schema.get("$ref").and_then(serde_json::Value::as_str) {
            let name = reference
                .strip_prefix("#/$defs/")
                .ok_or_else(|| format!("unsupported $ref {reference}"))?;
            let target = root
                .get("$defs")
                .and_then(|defs| defs.get(name))
                .ok_or_else(|| format!("the schema has no $defs entry \"{name}\""))?;
            return check_against(target, value, root);
        }
        for keyword in ["anyOf", "oneOf"] {
            if let Some(branches) = schema.get(keyword).and_then(serde_json::Value::as_array) {
                let matches = branches
                    .iter()
                    .filter(|branch| check_against(branch, value, root).is_ok())
                    .count();
                let enough = match keyword {
                    "anyOf" => matches >= 1,
                    _ => matches == 1,
                };
                if !enough {
                    return Err(format!(
                        "the value matches {matches} of {} {keyword} branches",
                        branches.len()
                    ));
                }
            }
        }
        if let Some(choices) = schema.get("enum").and_then(serde_json::Value::as_array) {
            if !choices.contains(value) {
                return Err(format!("the value is not one of {choices:?}"));
            }
        }
        if let Some(expected) = schema.get("const") {
            if expected != value {
                return Err(format!("the value must be exactly {expected}"));
            }
        }
        if let Some(expected) = schema.get("type") {
            check_type(expected, value)?;
        }
        if let Some(properties) = schema
            .get("properties")
            .and_then(serde_json::Value::as_object)
        {
            if let Some(object) = value.as_object() {
                for (name, property_schema) in properties {
                    if let Some(property_value) = object.get(name) {
                        check_against(property_schema, property_value, root)
                            .map_err(|error| format!("property \"{name}\": {error}"))?;
                    }
                }
            }
        }
        if let Some(required) = schema.get("required").and_then(serde_json::Value::as_array) {
            let object = value.as_object().ok_or("the value is not an object")?;
            for name in required {
                let name = name.as_str().ok_or("required holds a non-string")?;
                if !object.contains_key(name) {
                    return Err(format!("the object is missing \"{name}\""));
                }
            }
        }
        if let Some(additional) = schema.get("additionalProperties") {
            if let Some(object) = value.as_object() {
                // Keys named by `properties` are exempt; a table without
                // `properties` (a keyframe, for one) checks every value
                // against the additionalProperties schema.
                let properties = schema
                    .get("properties")
                    .and_then(serde_json::Value::as_object);
                for (name, property_value) in object {
                    if properties.is_some_and(|properties| properties.contains_key(name)) {
                        continue;
                    }
                    match additional {
                        serde_json::Value::Bool(false) => {
                            return Err(format!("\"{name}\" is not a key this table defines"));
                        }
                        additional_schema => {
                            check_against(additional_schema, property_value, root)
                                .map_err(|error| format!("property \"{name}\": {error}"))?;
                        }
                    }
                }
            }
        }
        if let Some(item_schema) = schema.get("items") {
            if let Some(array) = value.as_array() {
                for (index, item) in array.iter().enumerate() {
                    check_against(item_schema, item, root)
                        .map_err(|error| format!("item {index}: {error}"))?;
                }
            }
        }
        if let Some(minimum) = schema.get("minItems").and_then(serde_json::Value::as_u64) {
            let length = value.as_array().ok_or("the value is not an array")?.len() as u64;
            if length < minimum {
                return Err(format!("the array holds {length}, fewer than {minimum}"));
            }
        }
        if let Some(maximum) = schema.get("maxItems").and_then(serde_json::Value::as_u64) {
            let length = value.as_array().ok_or("the value is not an array")?.len() as u64;
            if length > maximum {
                return Err(format!("the array holds {length}, more than {maximum}"));
            }
        }
        if schema.get("pattern").is_some() {
            let text = value.as_str().ok_or("the value is not a string")?;
            if !text.ends_with('%') {
                return Err("the string does not end with %".to_owned());
            }
        }
        Ok(())
    }

    /// `expected` is the string form of `type` or an array of such strings.
    fn check_type(expected: &serde_json::Value, value: &serde_json::Value) -> Result<(), String> {
        let names: Vec<&str> = match expected {
            serde_json::Value::String(name) => vec![name.as_str()],
            serde_json::Value::Array(names) => {
                names.iter().filter_map(serde_json::Value::as_str).collect()
            }
            _ => return Err("type is not a string or an array of strings".to_owned()),
        };
        for name in &names {
            if !matches!(
                *name,
                "object" | "array" | "string" | "boolean" | "null" | "number" | "integer"
            ) {
                return Err(format!("the schema uses the unsupported type \"{name}\""));
            }
        }
        let holds = names.iter().any(|name| match *name {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            "number" => value.is_number(),
            // A number without a fraction: TOML writes 3 and 3.0 alike.
            "integer" => value.is_number() && value.as_f64().is_some_and(|n| n.fract() == 0.0),
            _ => false,
        });
        if holds {
            Ok(())
        } else {
            Err(format!("the value is not of type {names:?}"))
        }
    }
}

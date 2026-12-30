use super::*;

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/openapi.json");

/// Failure text for a stale `openapi.json`.
const REGENERATE: &str = "regenerate with: cargo test -p mergefloor-claims-api -- --ignored write_openapi";

/// Keywords that exist in 3.1 only.
const NOT_3_0: &[&str] = &[
    "const",
    "examples",
    "prefixItems",
    "$defs",
    "$schema",
    "$id",
    "jsonSchemaDialect",
    "webhooks",
    "contentMediaType",
    "contentEncoding",
    "dependentSchemas",
    "dependentRequired",
    "unevaluatedProperties",
    "unevaluatedItems",
    "if",
    "then",
    "else",
];

/// What a JSON value is in the document. A keyword counts only in a schema.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Other,
    Schema,
    /// A map whose keys are names (`properties`, `components.schemas`). Its keys are never keywords.
    NameMap,
}

/// Lists every 3.1-only part of a document. Empty when the document is 3.0.
fn not_3_0(v: &Value) -> Vec<String> {
    let mut found = Vec::new();
    scan(v, "$", Place::Other, &mut found);
    found
}

/// The place of the value under `key`, given the place of its object.
fn child_place(parent: Place, key: &str) -> Place {
    if parent == Place::NameMap {
        return Place::Schema;
    }
    match key {
        "properties" | "schemas" => Place::NameMap,
        "schema" | "items" | "additionalProperties" | "not" | "allOf" | "anyOf" | "oneOf" => Place::Schema,
        _ => Place::Other,
    }
}

fn scan(v: &Value, at: &str, place: Place, found: &mut Vec<String>) {
    match v {
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                scan(x, &format!("{at}[{i}]"), place, found);
            }
        }
        Value::Object(o) => {
            if o.contains_key("$ref") && o.len() > 1 {
                found.push(format!("{at}: $ref with siblings"));
            }
            if o.get("type") == Some(&json!("null")) {
                found.push(format!("{at}: type null"));
            }
            if o.get("type").is_some_and(Value::is_array) {
                found.push(format!("{at}: type list"));
            }
            // 3.0 ignores `nullable` when the same schema has no `type`.
            if o.get("nullable") == Some(&json!(true)) && !o.contains_key("type") {
                found.push(format!("{at}: nullable without type"));
            }
            for (k, x) in o {
                let path = format!("{at}.{k}");
                // `examples` is legal in a media type, a parameter and a header. A name in a map is not a keyword.
                let keyword = NOT_3_0.contains(&k.as_str()) && (k != "examples" || place == Place::Schema);
                // These names are legal in other places, so only the full path decides.
                if (keyword && place != Place::NameMap)
                    || ["$.info.summary", "$.info.license.identifier"].contains(&&*path)
                {
                    found.push(format!("{at}.{k}"));
                }
                if (k == "exclusiveMinimum" || k == "exclusiveMaximum") && x.is_number() {
                    found.push(format!("{at}.{k}: numeric"));
                }
                scan(x, &path, child_place(place, k), found);
            }
        }
        _ => {}
    }
}

fn converted(mut v: Value) -> Value {
    to_3_0(&mut v);
    v
}

/// Each operation as (`method path`, operation).
fn operations(doc: &Value) -> Vec<(String, &Value)> {
    let mut all = Vec::new();
    for (path, item) in doc["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            all.push((format!("{method} {path}"), op));
        }
    }
    all
}

#[test]
fn type_list_with_null_becomes_nullable() {
    assert_eq!(converted(json!({"type": ["string", "null"]})), json!({"type": "string", "nullable": true}));
}

#[test]
#[should_panic(expected = "type list without null")]
fn type_list_without_null_fails() {
    converted(json!({"type": ["string", "integer"]}));
}

#[test]
fn ref_with_siblings_moves_into_all_of() {
    let v = converted(json!({"$ref": "#/components/schemas/Claim", "description": "A claim."}));
    assert_eq!(v, json!({"allOf": [{"$ref": "#/components/schemas/Claim"}], "description": "A claim."}));
}

#[test]
fn scan_reports_each_3_1_only_part() {
    for keyword in NOT_3_0 {
        assert_eq!(not_3_0(&json!({"schema": {*keyword: {}}})), [format!("$.schema.{keyword}")]);
    }
    for (part, report) in [
        (json!({"exclusiveMinimum": 0}), "$.schema.exclusiveMinimum: numeric"),
        (json!({"exclusiveMaximum": 9}), "$.schema.exclusiveMaximum: numeric"),
        (json!({"type": "null"}), "$.schema: type null"),
        (json!({"type": ["string", "null"]}), "$.schema: type list"),
        (json!({"$ref": "#/x", "description": "x"}), "$.schema: $ref with siblings"),
        (json!({"allOf": [], "nullable": true}), "$.schema: nullable without type"),
    ] {
        assert_eq!(not_3_0(&json!({"schema": part})), [report]);
    }
    assert_eq!(not_3_0(&json!({"info": {"summary": "x"}})), ["$.info.summary"]);
    assert_eq!(not_3_0(&json!({"info": {"license": {"identifier": "x"}}})), ["$.info.license.identifier"]);
}

#[test]
fn scan_accepts_a_summary_on_an_operation() {
    assert!(not_3_0(&json!({"paths": {"/x": {"get": {"summary": "x"}}}})).is_empty());
}

#[test]
fn scan_accepts_examples_in_a_media_type() {
    let media = json!({"content": {"application/json": {"schema": {"type": "string"}, "examples": {}}}});
    assert!(not_3_0(&json!({"requestBody": media})).is_empty());
}

#[test]
fn scan_accepts_a_property_named_const() {
    let doc =
        json!({"components": {"schemas": {"X": {"type": "object", "properties": {"const": {"type": "string"}}}}}});
    assert!(not_3_0(&doc).is_empty());
}

#[test]
fn document_has_no_3_1_only_part() {
    assert_eq!(not_3_0(&openapi_3_0()), [""; 0]);
}

#[test]
fn operations_have_the_planned_ids_answers_and_owner_rule() {
    let doc = openapi_3_0();
    let mut found: Vec<_> = operations(&doc)
        .into_iter()
        .map(|(route, op)| {
            let codes: Vec<_> = op["responses"].as_object().unwrap().keys().map(String::as_str).collect();
            let owner = match op["parameters"].as_array().map(Vec::as_slice) {
                None => "none",
                Some([p]) if p["name"] == "owner" && p["in"] == "query" => {
                    if p["required"] == true {
                        "required"
                    } else {
                        "optional"
                    }
                }
                Some(other) => panic!("{route}: unplanned parameters {other:?}"),
            };
            format!("{} | {route} | {} | {owner}", op["operationId"].as_str().unwrap(), codes.join(" "))
        })
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            "check_push | post /v1/pushes/check | 200 400 401 403 404 502 | none",
            "claim | post /v1/claims | 201 400 401 403 404 409 502 | none",
            "list_claims | get /v1/claims | 200 400 401 403 404 502 | required",
            "list_repos | get /v1/repos | 200 400 401 403 404 502 | optional",
            "release | post /v1/claims/release | 204 400 401 403 404 409 502 | none",
            "renew | post /v1/claims/renew | 200 400 401 403 404 409 502 | none",
            "set_repo | put /v1/repos | 200 400 401 403 404 502 | none",
            "status | post /v1/claims/status | 200 400 401 403 404 502 | none",
        ]
    );
}

#[test]
fn each_answer_has_a_description_and_no_404_names_a_token() {
    let doc = openapi_3_0();
    for (route, op) in operations(&doc) {
        for (code, answer) in op["responses"].as_object().unwrap() {
            let text = answer["description"].as_str().unwrap_or_default();
            assert!(!text.is_empty(), "{route} {code} has no description");
            // An unknown token never gives 404. An earlier version of the text said that it does.
            assert!(code != "404" || !text.contains("token"), "{route} 404 names a token");
        }
    }
}

#[test]
fn only_a_new_claim_answers_with_a_token() {
    let doc = openapi_3_0();
    let mut creators = Vec::new();
    for (route, op) in operations(&doc) {
        for (code, answer) in op["responses"].as_object().unwrap() {
            if answer.to_string().contains("ClaimCreated") {
                creators.push(format!("{route} {code}"));
            }
        }
    }
    assert_eq!(creators, ["post /v1/claims 201"]);
    let schemas = &doc["components"]["schemas"];
    assert!(schemas["Claim"]["properties"].get("token").is_none());
    assert!(schemas["ClaimCreated"]["properties"].get("token").is_some());
}

#[test]
fn an_absent_claim_is_left_out_and_never_null() {
    let doc = openapi_3_0();
    for name in ["Problem", "PushAnswer", "Status"] {
        let schema = &doc["components"]["schemas"][name];
        assert!(schema["properties"]["claim"].to_string().contains("#/components/schemas/Claim"), "{name}");
        assert!(schema["properties"]["claim"].get("nullable").is_none(), "{name}");
        assert!(!schema["required"].as_array().unwrap().contains(&json!("claim")), "{name}");
    }
    let none = crate::Status { state: crate::ClaimState::None, claim: None };
    assert_eq!(serde_json::to_value(none).unwrap(), json!({"state": "none"}));
}

#[test]
fn state_and_holder_have_their_limits() {
    let doc = openapi_3_0();
    let schemas = &doc["components"]["schemas"];
    assert_eq!(schemas["ClaimState"]["enum"], json!(["mine", "other", "none"]));
    assert_eq!(schemas["Status"]["properties"]["state"], json!({"$ref": "#/components/schemas/ClaimState"}));
    assert_eq!(schemas["ClaimRequest"]["properties"]["holder"]["maxLength"], 100);
    assert_eq!(schemas["ClaimRequest"]["properties"]["holder"]["minLength"], 1);
}

#[test]
fn error_code_has_the_ten_names_and_problem_uses_it() {
    let doc = openapi_3_0();
    let schemas = &doc["components"]["schemas"];
    assert_eq!(
        schemas["ErrorCode"]["enum"],
        json!([
            "bad_input",
            "unauthorized",
            "account_not_allowed",
            "no_push_permission",
            "no_admin_permission",
            "not_found",
            "claim_live",
            "claim_ended",
            "claim_other",
            "upstream_failed"
        ])
    );
    assert!(schemas["Problem"]["properties"]["code"].to_string().contains("#/components/schemas/ErrorCode"));
}

#[test]
fn committed_file_is_3_0_and_matches_the_types() {
    let text = std::fs::read_to_string(FILE).unwrap_or_else(|e| panic!("cannot read the file: {e}. {REGENERATE}"));
    let committed: Value = serde_json::from_str(&text).expect("openapi.json is JSON");
    let patch = committed["openapi"].as_str().and_then(|v| v.strip_prefix("3.0."));
    assert!(
        patch.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())),
        "the version is {}, but progenitor reads only 3.0.x",
        committed["openapi"]
    );
    assert!(committed == openapi_3_0(), "openapi.json is stale. {REGENERATE}");
}

#[test]
#[ignore = "writes openapi.json"]
fn write_openapi() {
    let mut text = serde_json::to_string_pretty(&openapi_3_0()).unwrap();
    text.push('\n');
    std::fs::write(FILE, text).unwrap();
}

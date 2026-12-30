//! The `OpenAPI` document. `utoipa` 6 writes 3.1 only, so this module converts it to `3.0.3`.

use serde_json::{Value, json};
use utoipa::OpenApi;

use crate::operations;

#[derive(OpenApi)]
#[openapi(
    info(
        title = "MergeFloor claims",
        version = "1",
        description = "One session holds a pull request.",
        // Set here, because the default from Cargo.toml has the 3.1-only `identifier`.
        license(name = "FSL-1.1-ALv2", url = "https://fsl.software")
    ),
    paths(
        operations::claim,
        operations::renew,
        operations::release,
        operations::status,
        operations::list_claims,
        operations::check_push,
        operations::list_repos,
        operations::set_repo,
    )
)]
struct Api;

/// The `OpenAPI` `3.0.3` document of the claims service.
///
/// # Panics
///
/// Panics if utoipa output has a shape the converter does not handle.
#[must_use]
pub fn openapi_3_0() -> Value {
    let mut v = serde_json::to_value(Api::openapi()).expect("utoipa output is JSON");
    v["openapi"] = "3.0.3".into();
    to_3_0(&mut v);
    v
}

/// Rewrites 3.1 shapes to 3.0 shapes. Walks the whole tree.
fn to_3_0(v: &mut Value) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(to_3_0),
        Value::Object(o) => {
            o.values_mut().for_each(to_3_0);
            if let Some(Value::Array(t)) = o.get("type").cloned() {
                let rest: Vec<_> = t.iter().filter(|x| *x != "null").cloned().collect();
                assert!(rest.len() < t.len(), "type list without null: {t:?}");
                assert_eq!(rest.len(), 1, "3.0 allows one type per schema: {t:?}");
                o.insert("type".into(), rest[0].clone());
                o.insert("nullable".into(), true.into());
            }
            // 3.0 ignores the keys beside a $ref, so move the $ref into allOf.
            if o.len() > 1
                && let Some(r) = o.remove("$ref")
            {
                o.insert("allOf".into(), json!([{"$ref": r}]));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;

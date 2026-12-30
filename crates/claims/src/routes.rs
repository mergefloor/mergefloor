//! The route tables. The public host serves `PUBLIC`. Only the service binding serves `INTERNAL`.

/// Routes of the public host. Every `/v1` route is in the `OpenAPI` document.
pub const PUBLIC: &[(&str, &str)] = &[
    ("POST", "/v1/claims"),
    ("GET", "/v1/claims"),
    ("POST", "/v1/claims/renew"),
    ("POST", "/v1/claims/release"),
    ("POST", "/v1/claims/status"),
    ("POST", "/v1/pushes/check"),
    ("GET", "/v1/repos"),
    ("PUT", "/v1/repos"),
    ("GET", "/health"),
    ("GET", "/openapi.json"),
];

/// Routes of the internal host, for the login page.
pub const INTERNAL: &[(&str, &str)] =
    &[("POST", "/keys"), ("GET", "/keys"), ("DELETE", "/keys/{id}"), ("GET", "/repos"), ("GET", "/claims")];

/// True for a path that matches a route pattern. `{id}` matches one non-empty segment.
#[must_use]
pub fn matches(pattern: &str, path: &str) -> bool {
    let (mut p, mut q) = (pattern.split('/'), path.split('/'));
    loop {
        match (p.next(), q.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if a == b || (a.starts_with('{') && !b.is_empty()) => {}
            _ => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The keys of a path item that are HTTP methods. Others, such as `parameters`, are not.
    const HTTP_METHODS: [&str; 8] = ["get", "put", "post", "delete", "patch", "head", "options", "trace"];

    #[test]
    fn every_v1_route_is_in_the_openapi_document() {
        let doc = mergefloor_claims_api::openapi_3_0();
        let mut documented: Vec<(String, String)> = Vec::new();
        for (path, item) in doc["paths"].as_object().into_iter().flatten() {
            if !path.starts_with("/v1") {
                continue;
            }
            for method in
                item.as_object().into_iter().flat_map(|m| m.keys()).filter(|m| HTTP_METHODS.contains(&m.as_str()))
            {
                documented.push((method.to_uppercase(), path.clone()));
            }
        }
        let mut routed: Vec<(String, String)> = PUBLIC
            .iter()
            .filter(|(_, path)| path.starts_with("/v1"))
            .map(|(m, p)| ((*m).to_owned(), (*p).to_owned()))
            .collect();
        documented.sort();
        routed.sort();
        assert_eq!(routed, documented);
    }

    #[test]
    fn route_patterns_match_one_segment_for_ids() {
        assert!(matches("/keys/{id}", "/keys/12"));
        assert!(!matches("/keys/{id}", "/keys"));
        assert!(!matches("/keys/{id}", "/keys/"));
        assert!(!matches("/keys/{id}", "/keys/12/extra"));
        assert!(!matches("/keys", "/keys/12"));
        assert!(matches("/v1/claims", "/v1/claims"));
    }

    #[test]
    fn internal_routes_are_not_on_the_public_table() {
        for (method, path) in INTERNAL {
            assert!(!PUBLIC.iter().any(|(m, p)| m == method && p == path), "{method} {path}");
        }
    }
}

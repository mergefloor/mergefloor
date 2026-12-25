//! The protection that each `MergeFloor` web server has.

use axum::{
    Router,
    http::{HeaderName, HeaderValue, header},
};
use tower_http::{csrf::CsrfLayer, set_header::SetResponseHeaderLayer};

const POLICY: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
    frame-ancestors 'none'; base-uri 'none'; form-action 'self'";
const HEADERS: [(HeaderName, &str); 4] = [
    (header::CONTENT_SECURITY_POLICY, POLICY),
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (header::REFERRER_POLICY, "strict-origin-when-cross-origin"),
    (header::X_FRAME_OPTIONS, "DENY"),
];

/// Stops changes that another site sends, and adds the security headers to each answer.
pub fn protect(router: Router) -> Router {
    HEADERS.into_iter().fold(router.layer(CsrfLayer::new()), |router, (name, value)| {
        router.layer(SetResponseHeaderLayer::overriding(name, HeaderValue::from_static(value)))
    })
}

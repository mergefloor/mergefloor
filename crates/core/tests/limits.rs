use mergefloor_core::{
    error::LimitError,
    limits::{Limits, read_limits},
};
use serde_json::json;

#[test]
fn reads_the_limits_of_known_values() {
    let input = json!({ "total.open": 0, "lead.current.p95": 3.6e6, "factory.stations.ci.medianWaitMs": 1.5 });
    let limits = read_limits(&input).unwrap();
    assert_eq!(limits["total.open"], 0.0);
    assert_eq!(limits["factory.stations.ci.medianWaitMs"], 1.5);
    assert_eq!(limits.len(), 3);
    assert_eq!(read_limits(&json!({})), Ok(Limits::new()));
}

#[test]
fn refuses_other_values_and_other_paths() {
    assert_eq!(read_limits(&json!([])), Err(LimitError::NoMap));
    for path in ["total.current.merged", "factory.stations.unknown.count", "factory.stations.ci.name", "nope"] {
        assert_eq!(read_limits(&json!({ path: 1 })), Err(LimitError::UnknownPath(path.into())));
    }
    for max in [json!(-1), json!("5"), json!(null)] {
        assert_eq!(read_limits(&json!({ "total.open": max })), Err(LimitError::NoNumber("total.open".into())));
    }
}

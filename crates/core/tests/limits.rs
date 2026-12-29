use mergefloor_core::{
    error::{LimitError, ReadError},
    store::{
        Store, Write,
        limits::{Limits, read_limits},
    },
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

#[test]
fn tells_when_the_saved_limits_are_not_readable() {
    let saved = |body: &str| Store::load([("limits:".into(), body.into())], []).unwrap().limits("");
    assert_eq!(saved(r#"{"total.open":5}"#).unwrap(), Limits::from([("total.open".into(), 5.0)]));
    assert!(matches!(saved("[]"), Err(ReadError::Format(_))));
    assert!(matches!(saved("{"), Err(ReadError::NoJson)));
    assert_eq!(Store::default().limits("").unwrap(), Limits::new());
}

#[test]
fn tells_when_the_saved_areas_are_not_readable() {
    let store = Store::load([("areas:".into(), "{}".into())], []).unwrap();
    assert!(matches!(store.try_areas(""), Err(ReadError::Format(_))));
    assert!(store.areas("").is_empty());
}

/// An older version does not know the row of the limits. It must keep the row, so a person can go back and forth.
#[test]
fn a_version_that_does_not_know_a_row_keeps_it() {
    let mut store = Store::load([("unknown:".into(), "{}".into())], []).unwrap();
    store.set_areas("", &[]);
    store.set_repos([("a/b".into(), Vec::new())]);
    let writes = store.take_writes();
    assert!(!writes.is_empty());
    let touches =
        |write: &Write| matches!(write, Write::PutDoc { key, .. } | Write::DeleteDoc { key } if key == "unknown:");
    assert!(!writes.iter().any(touches));
}

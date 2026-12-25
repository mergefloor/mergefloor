use mergefloor_core::{
    path::read_path,
    stats::{median, percentile},
};
use serde_json::{Value, json};

#[test]
fn the_median_of_an_even_count_is_the_mean_of_the_middle_values() {
    assert_eq!([vec![], vec![3, 1, 2], vec![4, 1, 2, 3]].map(median), [None, Some(2.0), Some(2.5)]);
}

#[test]
fn a_percentile_is_a_real_value() {
    let hundred: Vec<_> = (1..=100).collect();
    assert_eq!([50, 95, 99].map(|p| percentile(&hundred, p)), [Some(50), Some(95), Some(99)]);
    assert_eq!([50, 95, 99].map(|p| percentile(&[3, 7], p)), [Some(3), Some(7), Some(7)]);
    assert_eq!(percentile(&[], 95), None);
}

#[test]
fn a_path_reads_names_list_positions_and_named_items() {
    let data = json!({
        "lead": { "p95": 5 },
        "repos": [{ "name": "my-org/web.app", "open": 3 }, { "name": "Docs and site", "open": 0 }],
        "none": null,
    });
    let read = |path| read_path(&data, path);
    assert_eq!(read("lead.p95"), Some(&json!(5)));
    assert_eq!(read("repos[my-org/web.app].open"), Some(&json!(3)));
    assert_eq!(read("repos[Docs and site].open"), Some(&json!(0)));
    assert_eq!(read("repos[1].open"), Some(&json!(0)));
    assert_eq!(read("none"), Some(&Value::Null));
    for path in ["nope", "lead.p95.x", "repos[x].open", "none.x", "repos.length", "repos[9]", "repos[+1]"] {
        assert_eq!(read(path), None, "{path}");
    }
}

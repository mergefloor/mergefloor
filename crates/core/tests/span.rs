use mergefloor_core::{
    Millis,
    span::{DAY, HOUR, MINUTE, Span, SpanQuery},
};

const NOW: Millis = 10_000 * DAY;

fn last(length: &str) -> SpanQuery<'_> {
    SpanQuery { last: Some(length), ..SpanQuery::default() }
}

#[test]
fn reads_presets_and_the_last_n() {
    let read = |query| Span::read(query, NOW).unwrap();
    assert_eq!(read(SpanQuery { window: Some("24h"), ..SpanQuery::default() }).bucket_label, "hour");
    assert_eq!(read(SpanQuery::default()).start, NOW - 7 * DAY);
    let six_hours = (6 * HOUR).to_string();
    let span = read(last(&six_hours));
    assert_eq!((span.start, span.end), (NOW - 6 * HOUR, NOW));
}

#[test]
fn an_exact_end_is_never_in_the_future() {
    let end = |from: Millis, to: Option<Millis>| {
        let (from, to) = (from.to_string(), to.map(|to| to.to_string()));
        Span::read(SpanQuery { from: Some(&from), to: to.as_deref(), ..SpanQuery::default() }, NOW).map(|span| span.end)
    };
    assert_eq!(end(NOW - 3 * DAY, Some(NOW - DAY)), Ok(NOW - DAY));
    assert_eq!(end(NOW - DAY, None), Ok(NOW));
    assert_eq!(end(NOW - DAY, Some(NOW + DAY)), Ok(NOW));
    assert!(end(NOW, Some(NOW - DAY)).is_err());
}

#[test]
fn refuses_spans_that_are_not_valid() {
    assert!(Span::read(SpanQuery { window: Some("2h"), ..SpanQuery::default() }, NOW).is_err());
    for length in ["x", "", "NaN", "1000", &(400 * DAY).to_string(), "1e300", "-1e300"] {
        assert!(Span::read(last(length), NOW).is_err(), "{length}");
    }
}

#[test]
fn all_lengths_give_a_chart_with_60_bars_or_fewer() {
    for length in [5 * MINUTE, HOUR, 7 * HOUR, 2 * DAY, 45 * DAY, 366 * DAY] {
        let count = Span::new(NOW - length, NOW).bucket_count();
        assert!((5..=60).contains(&count), "{length}: {count}");
    }
}

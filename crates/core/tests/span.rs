use mergefloor_core::{
    Millis,
    error::SpanError,
    span::{DAY, HOUR, MINUTE, Span, SpanQuery, hours, is_in},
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

#[test]
fn errors_say_what_is_wrong() {
    let read = |query| Span::read(query, NOW).unwrap_err();
    assert_eq!(read(SpanQuery { window: Some("2h"), ..SpanQuery::default() }).to_string(), "Unknown window 2h");
    assert_eq!(read(last("x")), SpanError::NotValid);
    assert_eq!(read(last("1000")), SpanError::TooShort);
    assert_eq!(read(last(&(400 * DAY).to_string())), SpanError::TooOld);
}

#[test]
fn a_period_holds_its_end_and_not_its_start() {
    let span = Span::new(NOW - DAY, NOW);
    assert!(!span.holds(NOW - DAY) && span.holds(NOW - DAY + 1) && span.holds(NOW) && !span.holds(NOW + 1));
    assert!(is_in(5, 4, 5) && !is_in(4, 4, 5));
    assert_eq!(span.previous_start(), NOW - 2 * DAY);
    assert!((hours(span.length()) - 24.0).abs() < f64::EPSILON);
}

#[test]
fn a_time_goes_to_a_bucket_inside_the_chart() {
    let span = Span::new(NOW - DAY, NOW);
    assert_eq!(span.bucket_at(NOW - 2 * DAY), 0);
    assert_eq!(span.bucket_at(NOW - DAY), 0);
    assert_eq!(span.bucket_at(NOW), span.bucket_count() - 1);
    let empty = Span::new(NOW, NOW);
    assert_eq!((empty.bucket_count(), empty.bucket_at(NOW)), (0, 0));
}

#[test]
fn points_run_from_the_start_to_the_end() {
    let span = Span::new(NOW - DAY, NOW);
    let points = span.points(4);
    assert_eq!((points.len(), points[0], points[4]), (5, span.start as f64, span.end as f64));
    assert_eq!(span.points(0), vec![span.start as f64]);
}

#[test]
fn empty_text_is_zero_as_in_the_old_server() {
    let from = |text| SpanQuery { from: Some(text), ..SpanQuery::default() };
    assert_eq!(Span::read(from(""), NOW).unwrap_err(), SpanError::TooOld);
    assert_eq!(Span::read(last(" "), NOW).unwrap_err(), SpanError::TooShort);
}

//! Reads one part of an answer, for example `lead.current.p95` or `repos[my-org/web].current`.

use serde_json::Value;

enum Step<'a> {
    /// A position in a list, or the `name` of an item.
    Item(&'a str),
    Key(&'a str),
}

fn steps(path: &str) -> Vec<Step<'_>> {
    let mut steps = Vec::new();
    let mut rest = path;
    while let Some(first) = rest.chars().next() {
        if let Some((item, after)) = rest.strip_prefix('[').and_then(|text| text.split_once(']')) {
            steps.push(Step::Item(item));
            rest = after;
        } else if matches!(first, '.' | '[' | ']') {
            rest = &rest[1..];
        } else {
            let end = rest.find(['.', '[', ']']).unwrap_or(rest.len());
            steps.push(Step::Key(&rest[..end]));
            rest = &rest[end..];
        }
    }
    steps
}

/// None means that nothing is there.
#[must_use]
pub fn read_path<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    steps(path).into_iter().try_fold(value, |found, step| match (step, found) {
        (Step::Item(name), Value::Array(items)) => items.iter().find(|item| item["name"] == name).or_else(|| {
            name.bytes()
                .all(|byte| byte.is_ascii_digit())
                .then(|| name.parse::<usize>().ok())
                .flatten()
                .and_then(|position| items.get(position))
        }),
        (Step::Item(name) | Step::Key(name), _) => found.get(name),
    })
}

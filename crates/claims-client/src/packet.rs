//! Reads the command list at the start of a `git-receive-pack` request.

/// The command list may not grow past this many bytes before its flush packet.
pub const MAX_COMMANDS: usize = 1024 * 1024;

/// Why a request body cannot be read as a push.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The command list is too long: the server answers 413.
    TooLarge,
    /// The body is malformed or uses a push certificate: the server answers 400.
    Malformed,
}

/// The commands of one push and the capabilities the client asked for.
#[derive(Debug, PartialEq, Eq)]
pub struct Push {
    pub refs: Vec<String>,
    /// The client asked for `report-status`, so the server must answer with a report.
    pub report: bool,
    /// The client asked for `side-band-64k`, so the report must use band 1.
    pub side_band: bool,
}

/// What the bytes received so far tell about the command list.
#[derive(Debug, PartialEq, Eq)]
pub enum Scan {
    /// The flush packet has not arrived yet. Read more bytes and scan again.
    NeedMore,
    /// The command list is complete. Bytes after the flush packet are the pack.
    Done(Push),
    /// The list cannot be a push that the proxy accepts.
    Refused(Refusal),
}

/// Scans the command list at the start of `body`. Safe to call again with more bytes.
#[must_use]
pub fn scan(body: &[u8]) -> Scan {
    let mut refs = Vec::new();
    let mut caps = Vec::new();
    let mut at = 0;
    loop {
        let Some(head) = body.get(at..at + 4) else {
            return Scan::NeedMore;
        };
        let Ok(len) = std::str::from_utf8(head).map_err(drop).and_then(|t| usize::from_str_radix(t, 16).map_err(drop))
        else {
            return Scan::Refused(Refusal::Malformed);
        };
        if len == 0 {
            let report = caps.iter().any(|c: &String| c.starts_with("report-status"));
            let side_band = caps.iter().any(|c| c == "side-band-64k");
            return Scan::Done(Push { refs, report, side_band });
        }
        if len < 4 {
            return Scan::Refused(Refusal::Malformed);
        }
        if at + len > MAX_COMMANDS {
            return Scan::Refused(Refusal::TooLarge);
        }
        let Some(frame) = body.get(at + 4..at + len) else {
            return Scan::NeedMore;
        };
        let line = frame.strip_suffix(b"\n").unwrap_or(frame);
        if line.starts_with(b"push-cert") {
            return Scan::Refused(Refusal::Malformed);
        }
        // A shallow clone sends its boundary commits first. They are not refs.
        if let Some(sha) = line.strip_prefix(b"shallow ") {
            if !is_hex(sha) {
                return Scan::Refused(Refusal::Malformed);
            }
            at += len;
            continue;
        }
        let mut sections = line.split(|&b| b == 0);
        let command = sections.next().unwrap_or_default();
        if let Some(list) = sections.next() {
            caps = String::from_utf8_lossy(list).split_whitespace().map(String::from).collect();
        }
        let mut parts = command.splitn(3, |&b| b == b' ');
        let (Some(old), Some(new), Some(name)) = (parts.next(), parts.next(), parts.next()) else {
            return Scan::Refused(Refusal::Malformed);
        };
        if !is_hex(old) || !is_hex(new) || name.is_empty() {
            return Scan::Refused(Refusal::Malformed);
        }
        let Ok(name) = String::from_utf8(name.to_vec()) else {
            return Scan::Refused(Refusal::Malformed);
        };
        refs.push(name);
        at += len;
    }
}

fn is_hex(bytes: &[u8]) -> bool {
    matches!(bytes.len(), 40 | 64) && bytes.iter().all(u8::is_ascii_hexdigit)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "0000000000000000000000000000000000000000";
    const NEW: &str = "1111111111111111111111111111111111111111";

    fn pkt(text: &str) -> String {
        format!("{:04x}{text}", text.len() + 4)
    }

    #[test]
    fn reads_every_ref_before_the_flush() {
        let body = format!(
            "{}{}0000PACK",
            pkt(&format!("{OLD} {NEW} refs/heads/main\0report-status side-band-64k\n")),
            pkt(&format!("{OLD} {NEW} refs/tags/v1\n")),
        );
        let Scan::Done(push) = scan(body.as_bytes()) else { panic!("complete list expected") };
        assert_eq!(push.refs, ["refs/heads/main", "refs/tags/v1"]);
        assert!(push.report && push.side_band);
    }

    #[test]
    fn asks_for_more_until_the_flush_arrives() {
        let whole = format!("{}0000", pkt(&format!("{OLD} {NEW} refs/heads/main\n")));
        for cut in 0..whole.len() {
            assert_eq!(scan(&whole.as_bytes()[..cut]), Scan::NeedMore, "cut at {cut}");
        }
        assert!(matches!(scan(whole.as_bytes()), Scan::Done(_)));
    }

    #[test]
    fn refuses_push_certificates() {
        let body = format!("{}0000", pkt("push-cert\0report-status\n"));
        assert_eq!(scan(body.as_bytes()), Scan::Refused(Refusal::Malformed));
    }

    #[test]
    fn refuses_a_bad_command_line() {
        let body = format!("{}0000", pkt("not a command\n"));
        assert_eq!(scan(body.as_bytes()), Scan::Refused(Refusal::Malformed));
    }

    #[test]
    fn refuses_more_than_one_mebibyte_before_the_flush() {
        let line = pkt(&format!("{OLD} {NEW} refs/heads/x\n"));
        let body = line.repeat(MAX_COMMANDS / line.len() + 1);
        assert_eq!(scan(body.as_bytes()), Scan::Refused(Refusal::TooLarge));
    }

    #[test]
    fn a_shallow_line_is_not_a_ref_and_the_capabilities_still_count() {
        let body = format!(
            "{}{}0000",
            pkt(&format!("shallow {OLD}\n")),
            pkt(&format!("{OLD} {NEW} refs/heads/main\0report-status side-band-64k\n")),
        );
        let Scan::Done(push) = scan(body.as_bytes()) else { panic!("complete list expected") };
        assert_eq!(push.refs, ["refs/heads/main"]);
        assert!(push.report && push.side_band);
    }

    #[test]
    fn refuses_a_shallow_line_that_is_not_a_sha() {
        let body = format!("{}0000", pkt("shallow not-a-sha\n"));
        assert_eq!(scan(body.as_bytes()), Scan::Refused(Refusal::Malformed));
    }
}

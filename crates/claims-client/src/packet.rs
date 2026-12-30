//! Reads the command list at the start of a `git-receive-pack` request.

use gix_packetline::PacketLineRef;
use gix_packetline::decode::{Stream, streaming};

use crate::error::WithCause;

/// The command list may not grow past this many bytes before its flush packet.
pub const MAX_COMMANDS: usize = 1024 * 1024;

/// Why a request body cannot be read as a push.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The command list is too long.
    TooLarge,
    /// The push is signed: it starts with a push certificate.
    Certificate,
    /// A ref name is not UTF-8.
    RefName,
    /// The command list does not have the form that git sends.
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

/// Scans the command list of one push, chunk by chunk. Each frame is decoded once.
#[derive(Default)]
pub struct Scanner {
    /// Bytes not yet decoded. At most one incomplete frame stays here.
    pending: Vec<u8>,
    /// Pending length that must be reached before decoding again.
    wanted: usize,
    /// Bytes decoded so far.
    done: usize,
    refs: Vec<String>,
    caps: Vec<String>,
}

impl Scanner {
    /// Adds `chunk` to the list and reports what the list says now.
    pub fn scan(&mut self, chunk: &[u8]) -> Scan {
        self.pending.extend_from_slice(chunk);
        if self.pending.len() < self.wanted {
            return Scan::NeedMore;
        }
        loop {
            let stream = match streaming(&self.pending) {
                Ok(stream) => stream,
                Err(cause) => {
                    tracing::warn!(error = %cause.with_cause(), "could not decode a packet of a push");
                    return Scan::Refused(Refusal::Malformed);
                }
            };
            match stream {
                Stream::Incomplete { bytes_needed } => {
                    self.wanted = self.pending.len() + bytes_needed.max(1);
                    return if self.done + self.wanted > MAX_COMMANDS {
                        Scan::Refused(Refusal::TooLarge)
                    } else {
                        Scan::NeedMore
                    };
                }
                Stream::Complete { line, bytes_consumed } => {
                    if self.done + bytes_consumed > MAX_COMMANDS {
                        return Scan::Refused(Refusal::TooLarge);
                    }
                    match step(line, &mut self.refs, &mut self.caps) {
                        Ok(None) => {}
                        Ok(Some(push)) => return Scan::Done(push),
                        Err(refusal) => return Scan::Refused(refusal),
                    }
                    self.pending.drain(..bytes_consumed);
                    self.done += bytes_consumed;
                    self.wanted = 0;
                }
            }
        }
    }
}

/// Reads one decoded packet. `Ok(Some)` is the flush packet that ends the list.
fn step(line: PacketLineRef<'_>, refs: &mut Vec<String>, caps: &mut Vec<String>) -> Result<Option<Push>, Refusal> {
    match line {
        PacketLineRef::Flush => {
            let report = caps.iter().any(|c| c.starts_with("report-status"));
            let side_band = caps.iter().any(|c| c == "side-band-64k");
            Ok(Some(Push { refs: std::mem::take(refs), report, side_band }))
        }
        PacketLineRef::Data(data) => command(data, refs, caps).map(|()| None),
        PacketLineRef::Delimiter | PacketLineRef::ResponseEnd => Err(Refusal::Malformed),
    }
}

/// Reads one command line: `old new ref`, with the capabilities after a NUL. Git sends them on the first
/// line. A list on a later line only adds to them, as in `git receive-pack`.
fn command(data: &[u8], refs: &mut Vec<String>, caps: &mut Vec<String>) -> Result<(), Refusal> {
    let line = data.strip_suffix(b"\n").unwrap_or(data);
    if line.starts_with(b"push-cert") {
        return Err(Refusal::Certificate);
    }
    // A shallow clone sends its boundary commits first. They are not refs.
    if let Some(sha) = line.strip_prefix(b"shallow ") {
        return if is_hex(sha) { Ok(()) } else { Err(Refusal::Malformed) };
    }
    let mut sections = line.split(|&b| b == 0);
    let command = sections.next().unwrap_or_default();
    if let Some(list) = sections.next() {
        caps.extend(String::from_utf8_lossy(list).split_whitespace().map(String::from));
    }
    let mut parts = command.splitn(3, |&b| b == b' ');
    let (Some(old), Some(new), Some(name)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(Refusal::Malformed);
    };
    // Git allows none of these bytes in a ref name.
    let is_bad = |b: &u8| b.is_ascii_control() || b" ~^:?*[\\".contains(b);
    if !is_hex(old) || !is_hex(new) || name.is_empty() || name.iter().any(is_bad) {
        return Err(Refusal::Malformed);
    }
    let name = String::from_utf8(name.to_vec()).map_err(|cause| {
        tracing::warn!(error = %cause.with_cause(), "a ref name of a push is not UTF-8");
        Refusal::RefName
    })?;
    refs.push(name);
    Ok(())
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

    fn scan_all(body: &[u8]) -> Scan {
        Scanner::default().scan(body)
    }

    #[test]
    fn reads_every_ref_before_the_flush() {
        let body = format!(
            "{}{}0000PACK",
            pkt(&format!("{OLD} {NEW} refs/heads/main\0report-status side-band-64k\n")),
            pkt(&format!("{OLD} {NEW} refs/tags/v1\n")),
        );
        let Scan::Done(push) = scan_all(body.as_bytes()) else { panic!("complete list expected") };
        assert_eq!(push.refs, ["refs/heads/main", "refs/tags/v1"]);
        assert!(push.report && push.side_band);
    }

    #[test]
    fn asks_for_more_until_the_flush_arrives() {
        let whole = format!("{}0000", pkt(&format!("{OLD} {NEW} refs/heads/main\n")));
        for cut in 0..whole.len() {
            assert_eq!(scan_all(&whole.as_bytes()[..cut]), Scan::NeedMore, "cut at {cut}");
        }
        assert!(matches!(scan_all(whole.as_bytes()), Scan::Done(_)));
    }

    #[test]
    fn byte_by_byte_gives_the_same_result_as_the_whole_list() {
        let whole = format!(
            "{}{}0000PACK",
            pkt(&format!("{OLD} {NEW} refs/heads/main\0report-status\n")),
            pkt(&format!("{OLD} {NEW} refs/tags/v1\n")),
        );
        let mut scanner = Scanner::default();
        let mut last = Scan::NeedMore;
        for byte in whole.as_bytes() {
            last = scanner.scan(std::slice::from_ref(byte));
            if last != Scan::NeedMore {
                break;
            }
        }
        assert_eq!(last, scan_all(whole.as_bytes()));
        assert!(matches!(last, Scan::Done(ref push) if push.refs.len() == 2 && push.report));
    }

    #[test]
    fn refuses_push_certificates() {
        let body = format!("{}0000", pkt("push-cert\0report-status\n"));
        assert_eq!(scan_all(body.as_bytes()), Scan::Refused(Refusal::Certificate));
    }

    #[test]
    fn refuses_a_ref_name_that_is_not_utf_8() {
        let mut body = format!("{}0000", pkt(&format!("{OLD} {NEW} refs/heads/a?b\n"))).into_bytes();
        let bad = body.iter().position(|b| *b == b'?').unwrap();
        body[bad] = 0xff;
        assert_eq!(scan_all(&body), Scan::Refused(Refusal::RefName));
    }

    #[test]
    fn refuses_a_bad_command_line() {
        let body = format!("{}0000", pkt("not a command\n"));
        assert_eq!(scan_all(body.as_bytes()), Scan::Refused(Refusal::Malformed));
    }

    #[test]
    fn refuses_a_ref_name_with_a_byte_that_git_does_not_allow() {
        for bad in [' ', '\t', '\r', '\x1b', '\x7f', '~', '^', ':', '?', '*', '[', '\\'] {
            let body = format!("{}0000", pkt(&format!("{OLD} {NEW} refs/heads/a{bad}b\n")));
            assert_eq!(scan_all(body.as_bytes()), Scan::Refused(Refusal::Malformed), "{bad:?}");
        }
    }

    #[test]
    fn refuses_more_than_one_mebibyte_before_the_flush() {
        let line = pkt(&format!("{OLD} {NEW} refs/heads/x\n"));
        let body = line.repeat(MAX_COMMANDS / line.len() + 1);
        assert_eq!(scan_all(body.as_bytes()), Scan::Refused(Refusal::TooLarge));
    }

    #[test]
    fn a_shallow_line_is_not_a_ref_and_the_capabilities_still_count() {
        let body = format!(
            "{}{}0000",
            pkt(&format!("shallow {OLD}\n")),
            pkt(&format!("{OLD} {NEW} refs/heads/main\0report-status side-band-64k\n")),
        );
        let Scan::Done(push) = scan_all(body.as_bytes()) else { panic!("complete list expected") };
        assert_eq!(push.refs, ["refs/heads/main"]);
        assert!(push.report && push.side_band);
    }

    #[test]
    fn a_later_list_keeps_the_earlier_capabilities() {
        let body = format!(
            "{}{}0000",
            pkt(&format!("{OLD} {NEW} refs/heads/main\0report-status side-band-64k\n")),
            pkt(&format!("{OLD} {NEW} refs/tags/v1\0\n")),
        );
        let Scan::Done(push) = scan_all(body.as_bytes()) else { panic!("complete list expected") };
        assert!(push.report && push.side_band);
    }

    #[test]
    fn refuses_a_shallow_line_that_is_not_a_sha() {
        let body = format!("{}0000", pkt("shallow not-a-sha\n"));
        assert_eq!(scan_all(body.as_bytes()), Scan::Refused(Refusal::Malformed));
    }
}

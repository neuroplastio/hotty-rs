//! The counts a program answers its paced surfaces with (SDK.md §4.9, SPEC
//! §9.10).

use std::collections::{BTreeMap, BTreeSet};

use crate::commands::ready;
use crate::control::Control;
use crate::encode::PREFIX;
use crate::messages::{Event, Message};
use crate::msgpack::MAX_INT;

/// A command's `ack` (SPEC §9.10): how many of its surface's events, or of
/// the terminal's stream's, the program is done with. `None` where it has
/// none, or one that is not a whole number from 0 to 2^53 − 1 in decimal,
/// which a host answers `EINVAL`. A relay reads it to translate it for its
/// own hop (SDK.md §4.5).
pub fn ack_of(message: &Message) -> Option<u64> {
    parse_ack(message.get("ack")?)
}

pub(crate) fn parse_ack(v: &str) -> Option<u64> {
    if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) || (v.len() > 1 && v.starts_with('0'))
    {
        return None;
    }
    v.parse::<u64>().ok().filter(|&n| n <= MAX_INT as u64)
}

/// The control with its `ack` set to `n`: one already there gives way, and
/// the new one goes after every other key but `o` and `m`. A relay sets it
/// for each hop, with the count of what its own host sent (SPEC §15).
pub fn with_ack(control: &Control, n: u64) -> Control {
    let mut pairs: Vec<(&str, &str)> = control.iter().filter(|(k, _)| *k != "ack").collect();
    let mut at = pairs.len();
    while at > 0 && matches!(pairs[at - 1].0, "o" | "m") {
        at -= 1;
    }
    let n = n.to_string();
    pairs.insert(at, ("ack", n.as_str()));
    pairs.into_iter().collect()
}

/// The counts a program answers its paced surfaces with (SDK.md §4.9): for
/// each surface, how many of its events the program has read, and one count
/// for the terminal's stream, the events with no surface.
///
/// The SDK layer keeps one for the program: a [`Link`](crate::link::Link)
/// counts each event as it hands it on ([`Acks::read`]), and stamps what it
/// sends ([`Acks::stamp`]), so every command answers what the program has
/// read, and [`Acks::ready`] answers where nothing else went. In a 0.10
/// session it stamps nothing ([`Acks::set_version`]).
#[derive(Clone, Debug, Default)]
pub struct Acks {
    old: bool,
    // By surface; "" is the terminal's stream, which no surface name is.
    counts: BTreeMap<String, u64>,
    sent: BTreeMap<String, u64>,
    paced: BTreeSet<String>,
}

impl Acks {
    /// Counts for a session of this SDK's [`VERSION`](crate::VERSION), all
    /// at 0.
    pub fn new() -> Acks {
        Acks::default()
    }

    /// The version the session speaks, the capabilities' `v` (SPEC §4):
    /// before 0.11 nothing is paced, so [`Acks::stamp`] stamps nothing and
    /// [`Acks::ready`] sends nothing. A version that is not `major.minor`
    /// is taken as one before.
    pub fn set_version(&mut self, v: &str) {
        self.old = !version_at_least(v, (0, 11));
    }

    /// Counts one event the program is handed, under its surface or the
    /// stream, before any handler runs: an event the program then drops is
    /// read.
    pub fn read(&mut self, event: &Event) {
        let key = event.surface.clone().unwrap_or_default();
        *self.counts.entry(key).or_default() += 1;
    }

    /// How many events of a surface, or with `""` of the stream, the
    /// program has read since the count started.
    pub fn count(&self, surface: &str) -> u64 {
        self.counts.get(surface).copied().unwrap_or(0)
    }

    /// Starts a surface's count again: its document was sent again after
    /// the host lost it (SDK.md §4.3), and the host takes it as new.
    pub fn reset(&mut self, surface: &str) {
        self.forget(surface);
    }

    /// Starts the stream's count again, at a new answer to the query: a
    /// late answer, or a terminal that attaches.
    pub fn reset_stream(&mut self) {
        self.counts.remove("");
        self.sent.remove("");
    }

    fn forget(&mut self, surface: &str) {
        self.counts.remove(surface);
        self.sent.remove(surface);
        self.paced.remove(surface);
    }

    fn forget_all(&mut self) {
        self.counts.retain(|k, _| k.is_empty());
        self.sent.retain(|k, _| k.is_empty());
        self.paced.retain(String::is_empty);
    }

    /// `out`, what the program writes, with `ack` on each command, in its
    /// control, on a chunked command's first chunk, after every other key
    /// and before `o` and `m`: a command that names a surface gets that
    /// surface's count, one with none, but the query, the stream's. An
    /// `ack` already there stays. Bytes that are not hotty's pass as they
    /// are.
    ///
    /// On the way it notes what the commands do to the counts: a placement's
    /// `pace` and an `a=edit`'s say what is paced, and a `Del` of a surface,
    /// a `DelAll` and a full reset (RIS) forget the surfaces they remove,
    /// whose next `Doc` starts them from 0.
    pub fn stamp(&mut self, out: &str) -> String {
        let b = self.stamp_bytes(out.as_bytes());
        String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
    }

    /// [`Acks::stamp`] for bytes, which need not be UTF-8.
    pub fn stamp_bytes(&mut self, out: &[u8]) -> Vec<u8> {
        let mut res = Vec::with_capacity(out.len() + 16);
        let mut i = 0;
        while let Some(p) = out[i..].iter().position(|&b| b == 0x1b) {
            let j = i + p;
            res.extend_from_slice(&out[i..j]);
            let rest = &out[j..];
            if rest.starts_with(b"\x1bc") {
                self.forget_all();
                res.extend_from_slice(b"\x1bc");
                i = j + 2;
                continue;
            }
            if let Some((ctl_end, end)) = command_at(rest) {
                let ctl = &rest[PREFIX.len()..ctl_end];
                res.extend_from_slice(PREFIX.as_bytes());
                match std::str::from_utf8(ctl).ok().and_then(|c| self.note(c)) {
                    Some(stamped) => res.extend_from_slice(stamped.as_bytes()),
                    None => res.extend_from_slice(ctl),
                }
                res.extend_from_slice(&rest[ctl_end..end]);
                i = j + end;
                continue;
            }
            res.push(0x1b);
            i = j + 1;
        }
        res.extend_from_slice(&out[i..]);
        res
    }

    // Notes what the command with control `ctl` does to the counts, and
    // returns its control stamped, or None to leave it as it is.
    fn note(&mut self, ctl: &str) -> Option<String> {
        let segs: Vec<&str> = if ctl.is_empty() {
            Vec::new()
        } else {
            ctl.split(':').collect()
        };
        let get = |key: &str| {
            segs.iter().find_map(|s| {
                let (k, v) = s.split_once('=').unwrap_or((s, ""));
                (k == key).then_some(v)
            })
        };
        let a = get("a")?;
        if a == "q" {
            return None;
        }
        let key = get("s").unwrap_or_default().to_string();
        match (a, get("pace")) {
            ("place", Some(p @ ("0" | "1"))) if !key.is_empty() => self.pace(&key, p == "1"),
            ("edit", p) if key.is_empty() => self.pace("", p == Some("1")),
            _ => {}
        }
        let mut out = None;
        if let Some(v) = get("ack") {
            if let Some(n) = parse_ack(v) {
                self.sent.insert(key.clone(), n);
            }
        } else if !self.old {
            let n = self.count(&key);
            self.sent.insert(key.clone(), n);
            let mut at = segs.len();
            while at > 0 && matches!(segs[at - 1].split('=').next(), Some("o" | "m")) {
                at -= 1;
            }
            let ack = format!("ack={n}");
            let mut stamped = segs.clone();
            stamped.insert(at, &ack);
            out = Some(stamped.join(":"));
        }
        if a == "del" && !key.is_empty() {
            self.forget(&key);
        } else if a == "del" && get("id").is_none() {
            self.forget_all();
        }
        out
    }

    fn pace(&mut self, key: &str, on: bool) {
        if on {
            self.paced.insert(key.to_string());
        } else {
            self.paced.remove(key);
        }
    }

    /// The [`ready`] commands due, stamped: one for each paced surface, and
    /// for the stream where it is paced, whose count rose since the last
    /// `ack` that went there, the stream first. Empty when none is, and in
    /// a 0.10 session. What is paced, the Acks learns from the placements
    /// and `a=edit`s it stamps.
    pub fn ready(&mut self) -> String {
        if self.old {
            return String::new();
        }
        let due: String = self
            .paced
            .iter()
            .filter(|k| self.count(k) > self.sent.get(*k).copied().unwrap_or(0))
            .map(|k| ready(k).to_string())
            .collect();
        self.stamp(&due)
    }
}

// A whole hotty command at the start of `b`: where its control ends, and
// where the sequence does, after its terminator. None for anything else, or
// a command cut short.
fn command_at(b: &[u8]) -> Option<(usize, usize)> {
    let start = PREFIX.len();
    if !b.starts_with(PREFIX.as_bytes()) {
        return None;
    }
    let ctl_end = start
        + b[start..]
            .iter()
            .position(|&c| matches!(c, b';' | 0x07 | 0x1b))?;
    let t = ctl_end
        + b[ctl_end..]
            .iter()
            .position(|&c| matches!(c, 0x07 | 0x1b))?;
    match b[t] {
        0x07 => Some((ctl_end, t + 1)),
        _ if b.get(t + 1) == Some(&b'\\') => Some((ctl_end, t + 2)),
        _ => None,
    }
}

// Whether `v`, `major.minor`, is `at` or later, each compared as a number.
pub(crate) fn version_at_least(v: &str, at: (u64, u64)) -> bool {
    let Some((major, minor)) = v.split_once('.') else {
        return false;
    };
    match (major.parse::<u64>(), minor.parse::<u64>()) {
        (Ok(major), Ok(minor)) => (major, minor) >= at,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_ack_goes_before_o_and_m_and_replaces_one_there() {
        let c = Control::from([("a", "doc"), ("s", "x"), ("ack", "1"), ("o", "z")]);
        assert_eq!(with_ack(&c, 7).to_string(), "a=doc:s=x:ack=7:o=z");
        assert_eq!(
            with_ack(&Control::from([("a", "ready")]), 0).to_string(),
            "a=ready:ack=0"
        );
    }

    #[test]
    fn ack_of_takes_whole_numbers_only() {
        let m = |v: &str| Message::new(Control::from([("a", "ready"), ("ack", v)]), []);
        assert_eq!(ack_of(&m("12")), Some(12));
        assert_eq!(ack_of(&m("-1")), None);
        assert_eq!(ack_of(&m("07")), None);
        assert_eq!(ack_of(&m("0")), Some(0));
        assert_eq!(ack_of(&m("")), None);
        assert_eq!(ack_of(&m("9007199254740992")), None);
        assert_eq!(ack_of(&Message::default()), None);
    }

    #[test]
    fn ready_answers_paced_surfaces_whose_count_rose() {
        let mut a = Acks::new();
        a.stamp("\x1b]7279;a=place:s=x:c=4:r=1:pace=1\x1b\\");
        a.stamp("\x1b]7279;a=edit:take=:pace=1\x1b\\");
        assert_eq!(a.ready(), "");
        let ev = |s: Option<&str>| Event {
            surface: s.map(str::to_string),
            ..Event::default()
        };
        a.read(&ev(Some("x")));
        a.read(&ev(Some("y")));
        a.read(&ev(None));
        assert_eq!(
            a.ready(),
            "\x1b]7279;a=ready:q=2:ack=1\x1b\\\x1b]7279;a=ready:s=x:q=2:ack=1\x1b\\"
        );
        assert_eq!(a.ready(), "");
        a.set_version("0.10");
        a.read(&ev(Some("x")));
        assert_eq!(a.ready(), "");
    }
}

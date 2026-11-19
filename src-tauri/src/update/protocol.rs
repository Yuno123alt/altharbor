//! Authenticated messages between the watchdog and the new AltHarbor it started.
//!
//! - Carried on the child's inherited stdin/stdout pipes: no name another process could open.
//! - The watchdog makes a 32-byte random key and a run id per start and writes them to the
//!   child's stdin once (`Session::line`). They are never on a command line, in the environment, a
//!   file or a log.
//! - Each message carries the run id, its direction, a sequence number that must go up by exactly
//!   one, and an HMAC-SHA256 over all of it. A message that fails any of these, repeats, skips or
//!   comes after the verdict is refused, so nothing can fake or replay health.

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::crypto::{ct_eq, hex, hmac_sha256, unhex};

const CONTEXT: &str = "altharbor-update-msg-v1";
const MAX_LINE: usize = 1024;
const MAX_DETAIL: usize = 200;

pub struct Session {
    key: Zeroizing<[u8; 32]>,
    pub run: String,
}

impl Session {
    pub fn new(run: &str) -> Session {
        Session { key: Zeroizing::new(crate::vault::master::random_bytes::<32>()), run: run.to_owned() }
    }

    /// What the watchdog writes to the child's stdin first: `<key hex> <run>`.
    pub fn line(&self) -> Zeroizing<String> {
        Zeroizing::new(format!("{} {}\n", hex(self.key.as_ref()), self.run))
    }

    pub fn from_line(line: &str) -> Option<Session> {
        let (k, run) = line.trim().split_once(' ')?;
        let key = Zeroizing::new(unhex::<32>(k)?);
        valid_run(run).then(|| Session { key, run: run.to_owned() })
    }

    pub fn sender(&self, from: Dir) -> Sender {
        Sender { key: self.key.clone(), run: self.run.clone(), from, seq: 0 }
    }

    pub fn receiver(&self, from: Dir) -> Receiver {
        Receiver { key: self.key.clone(), run: self.run.clone(), from, next: 1, closed: false }
    }
}

fn valid_run(run: &str) -> bool {
    !run.is_empty() && run.len() <= 64 && run.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn valid_detail(d: &str) -> bool {
    d.len() <= MAX_DETAIL && d.bytes().all(|b| b.is_ascii_alphanumeric() || b" -_.:()".contains(&b))
}

/// Who sent a message: a message can't be reflected back as the other side's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    Child,
    Watchdog,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// Start-up got further (a heartbeat).
    Progress,
    /// Healthy: the lock, the database and the UI are up.
    Ready,
    /// Start-up failed (for example a migration).
    Error,
    /// The user closed the window during start-up: not a failure.
    QuitByUser,
    /// From the watchdog: health confirmed, the hold may lift.
    Confirmed,
}

impl Kind {
    fn ends(self) -> bool {
        !matches!(self, Kind::Progress)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    run: String,
    seq: u64,
    kind: Kind,
    detail: String,
    mac: String,
}

fn mac(key: &[u8], from: Dir, run: &str, seq: u64, kind: Kind, detail: &str) -> [u8; 32] {
    let dir = match from {
        Dir::Child => "child",
        Dir::Watchdog => "watchdog",
    };
    let kind = serde_json::to_string(&kind).unwrap_or_default();
    hmac_sha256(key, format!("{CONTEXT}\n{dir}\n{run}\n{seq}\n{kind}\n{detail}").as_bytes())
}

pub struct Sender {
    key: Zeroizing<[u8; 32]>,
    run: String,
    from: Dir,
    seq: u64,
}

impl Sender {
    /// One message as a line (with its newline). Details are short ASCII facts, never account data.
    pub fn line(&mut self, kind: Kind, detail: &str) -> String {
        self.seq += 1;
        let detail: String = detail.chars().filter(|c| c.is_ascii_alphanumeric() || " -_.:()".contains(*c)).take(MAX_DETAIL).collect();
        let m = mac(self.key.as_ref(), self.from, &self.run, self.seq, kind, &detail);
        let w = Wire { run: self.run.clone(), seq: self.seq, kind, detail, mac: hex(&m) };
        serde_json::to_string(&w).unwrap_or_default() + "\n"
    }
}

#[derive(Debug, PartialEq)]
pub enum Refused {
    Malformed,
    WrongRun,
    BadMac,
    OutOfOrder,
    AfterVerdict,
    WrongDirection,
}

#[derive(Debug, PartialEq)]
pub struct Msg {
    pub kind: Kind,
    pub detail: String,
}

pub struct Receiver {
    key: Zeroizing<[u8; 32]>,
    run: String,
    from: Dir,
    next: u64,
    closed: bool,
}

impl Receiver {
    pub fn accept(&mut self, line: &str) -> Result<Msg, Refused> {
        if self.closed {
            return Err(Refused::AfterVerdict);
        }
        if line.len() > MAX_LINE {
            return Err(Refused::Malformed);
        }
        let w: Wire = serde_json::from_str(line.trim()).map_err(|_| Refused::Malformed)?;
        if !valid_detail(&w.detail) {
            return Err(Refused::Malformed);
        }
        if w.run != self.run {
            return Err(Refused::WrongRun);
        }
        let got = unhex::<32>(&w.mac).ok_or(Refused::Malformed)?;
        if !ct_eq(&got, &mac(self.key.as_ref(), self.from, &w.run, w.seq, w.kind, &w.detail)) {
            return Err(Refused::BadMac);
        }
        // Only now that it's authentic: from the right side, in order.
        let from_child = !matches!(w.kind, Kind::Confirmed);
        if from_child != (self.from == Dir::Child) {
            return Err(Refused::WrongDirection);
        }
        if w.seq != self.next {
            return Err(Refused::OutOfOrder);
        }
        self.next += 1;
        if w.kind.ends() {
            self.closed = true;
        }
        Ok(Msg { kind: w.kind, detail: w.detail })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_valid_sequence_is_accepted() {
        let s = Session::new("run-1");
        let child = Session::from_line(&s.line()).unwrap();
        let mut tx = child.sender(Dir::Child);
        let mut rx = s.receiver(Dir::Child);
        assert_eq!(rx.accept(&tx.line(Kind::Progress, "db")).unwrap(), Msg { kind: Kind::Progress, detail: "db".into() });
        assert_eq!(rx.accept(&tx.line(Kind::Progress, "ui")).unwrap().kind, Kind::Progress);
        assert_eq!(rx.accept(&tx.line(Kind::Ready, "")).unwrap().kind, Kind::Ready);
        // The watchdog's confirmation, the other way.
        let mut wtx = s.sender(Dir::Watchdog);
        let mut crx = child.receiver(Dir::Watchdog);
        assert_eq!(crx.accept(&wtx.line(Kind::Confirmed, "")).unwrap().kind, Kind::Confirmed);
    }

    #[test]
    fn forged_replayed_reordered_and_late_messages_are_refused() {
        let s = Session::new("run-1");
        let child = Session::from_line(&s.line()).unwrap();
        let mut tx = child.sender(Dir::Child);

        // A forged MAC (another key) for "ready".
        let mut forger = Session::new("run-1").sender(Dir::Child);
        let mut rx = s.receiver(Dir::Child);
        assert_eq!(rx.accept(&forger.line(Kind::Ready, "")), Err(Refused::BadMac));
        // A changed field after signing.
        let l = tx.line(Kind::Progress, "db");
        assert_eq!(rx.accept(&l.replace("progress", "ready")), Err(Refused::BadMac));
        // Wrong run id.
        let mut other_run = Session { key: s.key.clone(), run: "run-2".into() }.sender(Dir::Child);
        assert_eq!(rx.accept(&other_run.line(Kind::Ready, "")), Err(Refused::WrongRun));
        // In order: 1 accepted, then its replay refused, then a skip refused.
        assert!(rx.accept(&l).is_ok());
        assert_eq!(rx.accept(&l), Err(Refused::OutOfOrder), "replay");
        let _two = tx.line(Kind::Progress, "x");
        assert_eq!(rx.accept(&tx.line(Kind::Progress, "y")), Err(Refused::OutOfOrder), "skipped 2");
        // A watchdog message reflected as the child's.
        let mut w = s.sender(Dir::Watchdog);
        assert_eq!(rx.accept(&w.line(Kind::Confirmed, "")), Err(Refused::BadMac));
        // Garbage, oversize and non-ASCII details.
        assert_eq!(rx.accept("running 1 test"), Err(Refused::Malformed));
        assert_eq!(rx.accept(&"x".repeat(5000)), Err(Refused::Malformed));
        // After the verdict nothing counts.
        let mut rx2 = s.receiver(Dir::Child);
        let mut tx2 = child.sender(Dir::Child);
        assert!(rx2.accept(&tx2.line(Kind::Error, "migration failed")).is_ok());
        assert_eq!(rx2.accept(&tx2.line(Kind::Ready, "")), Err(Refused::AfterVerdict));
        // Session lines: malformed ones never make a session.
        assert!(Session::from_line("zz run").is_none());
        assert!(Session::from_line(&format!("{} bad/run", "00".repeat(32))).is_none());
    }
}

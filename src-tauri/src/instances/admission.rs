//! Admission: the one check every launch path goes through before a client starts (`admit`), and the
//! startup hold. The pressure monitor it asks is `super::pressure`.

use std::time::Duration;

use crate::App;

/// Where a launch comes from: decides what a closed launch gate does to it (`admit`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// The Launch button (`commands::launch`).
    Manual,
    /// A favourite with one account, from the tray.
    Tray,
    /// `commands::instance_move`'s relaunch, after its old client was closed.
    Move,
    /// A batch (`launcher::bulk`), the staged benchmark's included.
    Bulk,
    /// An auto-rejoin or restart (`instances::rejoin`), after its old client was closed.
    Rejoin,
}

impl Entry {
    /// Waits for room instead of being refused. A person who pressed Launch is told why at once and
    /// can try again; a batch, and a relaunch whose old client is already closed, wait (cancellable)
    /// so nothing is lost.
    pub fn waits(self) -> bool {
        matches!(self, Entry::Bulk | Entry::Move | Entry::Rejoin)
    }
}

/// What the launch gate let a launch do (`admit`).
#[derive(Debug, PartialEq, Eq)]
pub enum Room {
    /// Open at the first look.
    Free,
    /// Open after a pause: the caller takes a fresh cooldown and looks again.
    Waited,
    /// Closed, and this entry doesn't wait: the reason.
    Refused(String),
    /// Cancelled (Stop all, a batch's Cancel, Close all) before the gate opened.
    Cancelled,
}

/// How often a paused launch looks at the gate and its cancel flag again.
pub const ADMIT_TICK: Duration = Duration::from_millis(500);

/// The launch gate at the moment of a launch, after its cooldown (`commands::launch_tracked`): the one
/// check every launch path goes through, against the one shared monitor (`Monitor::launch_gate`).
/// Open: `Free`. Closed: `Refused` with the reason, or (`entry.waits()`) a wait until it opens, looking
/// every `tick`, telling `paused` the reason once. `cancelled` is asked before every look. No client is
/// ever closed to make room, and nothing is held here: the caller decides what it keeps while waiting.
pub async fn admit(entry: Entry, gate: impl Fn() -> Option<String>, cancelled: impl Fn() -> bool, mut paused: impl FnMut(&str), tick: Duration) -> Room {
    let mut waited = false;
    loop {
        if cancelled() {
            return Room::Cancelled;
        }
        let Some(why) = gate() else {
            return if waited { Room::Waited } else { Room::Free };
        };
        if !entry.waits() {
            return Room::Refused(why);
        }
        if !waited {
            waited = true;
            paused(&why);
        }
        tokio::time::sleep(tick).await;
    }
}

/// What a refused launch (Launch button, tray, a move) says. Such a launch is over: nothing retries it,
/// so the text must not promise that it goes on (only batches and rejoins wait).
pub fn refused_message(why: &str) -> String {
    tr!("Not started: {why} This launch won't retry by itself. Launch again once this eases.", why = why)
}

/// Startup delay (Settings > Launching): for `delay_min` minutes after Windows starts, launches AltHarbor
/// makes on its own (batches, auto-rejoin and restart, a move's relaunch) wait. A person who pressed Launch
/// or used the tray is never refused for it. `uptime_ms`: how long Windows has run. None: go.
pub fn startup_hold(entry: Entry, delay_min: u32, uptime_ms: i64) -> Option<String> {
    let left_ms = i64::from(delay_min) * 60_000 - uptime_ms;
    if !entry.waits() || delay_min == 0 || left_ms <= 0 {
        return None;
    }
    let left = (left_ms + 59_999) / 60_000;
    Some(tr!("Windows started a short while ago, and AltHarbor waits {delay} min after that before launching by itself (Startup delay in Settings): {left} min to go.", delay = delay_min, left = left))
}

/// `startup_hold` for now, with the delay from the settings and Windows' real uptime.
pub fn startup_hold_now(s: &App, entry: Entry) -> Option<String> {
    let delay = s.db.settings().map(|v| v.startup_delay_min).unwrap_or(0);
    if delay == 0 {
        return None;
    }
    let now = crate::commands::now_ms();
    startup_hold(entry, delay, now - super::qos::boot_ms(now))
}

/// Why a launch may not start now. Callers keep their own error kind and wording around it
/// (`Wait` or `Invalid`, rejoin's "resources are under pressure: ..."); this only names the reason.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Public networks aren't allowed (`network::blocked`).
    Network(String),
    /// Roblox's installer is running.
    Installing,
    /// AltHarbor's own update is installing or being confirmed (`update::hold`).
    SelfUpdate(String),
    /// The resource gate is closed (`Monitor::launch_gate`).
    Pressure(String),
    /// Windows started a short while ago (`startup_hold`).
    Startup(String),
}

impl Refusal {
    /// The reason in words, as shown to the person.
    pub fn message(&self) -> String {
        match self {
            Refusal::Installing => crate::commands::installing(),
            Refusal::Network(why) | Refusal::SelfUpdate(why) | Refusal::Pressure(why) | Refusal::Startup(why) => why.clone(),
        }
    }

    /// `message`, for a launch that is over: a closed gate gets `refused_message` (it won't retry).
    pub fn not_started(&self) -> String {
        match self {
            Refusal::Pressure(why) | Refusal::Startup(why) => refused_message(why),
            other => other.message(),
        }
    }
}

/// The two holds on launching: Roblox's installer, then AltHarbor's own update. Looked at right after a
/// launch, batch or rejoin has registered with `Bulk` (`begin_*`), so an install starting now sees it.
pub fn holds(s: &App) -> Option<Refusal> {
    holds_of(s.update.installing(), crate::update::hold::refusal())
}

/// The resource gate, then the startup hold (`entry` decides whether that one applies): the order every
/// entry point uses. The startup hold reads the settings, so it is asked only when the gate is open.
pub fn gate(s: &App, entry: Entry) -> Option<Refusal> {
    gate_of(s.pressure.launch_gate(), || startup_hold_now(s, entry))
}

/// Everything that can refuse a launch before anything is closed or taken: public networks, the holds,
/// then the gate. For a launch that closes its old client first (a move).
pub fn precheck(s: &App, entry: Entry) -> Option<Refusal> {
    crate::network::blocked(s).map(Refusal::Network).or_else(|| holds(s)).or_else(|| gate(s, entry))
}

fn holds_of(installing: bool, own: Option<String>) -> Option<Refusal> {
    if installing { Some(Refusal::Installing) } else { own.map(Refusal::SelfUpdate) }
}

fn gate_of(pressure: Option<String>, startup: impl FnOnce() -> Option<String>) -> Option<Refusal> {
    pressure.map(Refusal::Pressure).or_else(|| startup().map(Refusal::Startup))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[test]
    fn startup_delay_holds_only_waiting_launches_until_windows_has_run_long_enough() {
        const MIN: i64 = 60_000;
        // Off: nothing is held.
        assert_eq!(startup_hold(Entry::Bulk, 0, 0), None);
        // On, and Windows started 2 minutes ago, with a 10 minute delay: automatic launches wait 8 more.
        let why = startup_hold(Entry::Bulk, 10, 2 * MIN).expect("a batch waits");
        assert!(why.contains("8 min"), "{why}");
        assert!(startup_hold(Entry::Rejoin, 10, 2 * MIN).is_some(), "a rejoin or restart waits too");
        assert!(startup_hold(Entry::Move, 10, 2 * MIN).is_some(), "so does a move's relaunch");
        // A person who pressed Launch (or the tray) is never refused for it.
        assert_eq!(startup_hold(Entry::Manual, 10, 2 * MIN), None);
        assert_eq!(startup_hold(Entry::Tray, 10, 2 * MIN), None);
        // Part of a minute still counts as a minute left; the exact end opens it.
        assert!(startup_hold(Entry::Bulk, 10, 10 * MIN - 1).expect("1 ms short").contains("1 min"));
        assert_eq!(startup_hold(Entry::Bulk, 10, 10 * MIN), None);
        assert_eq!(startup_hold(Entry::Bulk, 10, 3 * 60 * MIN), None, "long after the start: open");
    }



    const T: Duration = Duration::from_millis(1);
    const WHY: &str = "Only 900 MB of memory available (launches wait below 3072 MB).";

    /// A gate that answers from a script, one answer per look, then stays at its last answer.
    fn scripted(answers: &[Option<&str>]) -> (impl Fn() -> Option<String> + use<>, std::rc::Rc<Cell<usize>>) {
        let answers: Vec<Option<String>> = answers.iter().map(|a| a.map(str::to_owned)).collect();
        let looks = std::rc::Rc::new(Cell::new(0));
        let n = looks.clone();
        (
            move || {
                let i = n.get();
                n.set(i + 1);
                answers[i.min(answers.len() - 1)].clone()
            },
            looks,
        )
    }

    #[test]
    fn every_entry_has_a_gate_rule() {
        // Launches a person starts are refused with the reason; batches (the benchmark runs one) and
        // relaunches whose old client is already closed wait.
        for (entry, waits) in [(Entry::Manual, false), (Entry::Tray, false), (Entry::Move, true), (Entry::Bulk, true), (Entry::Rejoin, true)] {
            assert_eq!(entry.waits(), waits, "{entry:?}");
        }
    }

    #[test]
    fn every_launch_path_goes_through_the_gate_with_its_entry() {
        // The compiler makes every launch_tracked call pass a gate; this checks which entry each path
        // names, and that nothing starts a client around launch_tracked (where admit runs).
        let code = |src: &str| src.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("
");
        let files = [
            ("commands.rs", code(crate::commands::SOURCE), &["Entry::Manual", "Entry::Move"][..], 2),
            ("tray.rs", code(include_str!("../tray.rs")), &["Entry::Tray"][..], 1),
            ("rejoin.rs", code(include_str!("rejoin.rs")), &["Entry::Rejoin"][..], 1),
            ("bulk.rs", code(crate::launcher::bulk::SOURCE), &["Entry::Bulk"][..], 1),
            // The benchmark launches only through batches (bulk::start).
            ("bench.rs", code(include_str!("../launcher/bench.rs")), &["bulk::start"][..], 0),
        ];
        for (name, src, entries, calls) in &files {
            assert_eq!(src.matches("launch_tracked(&").count() + src.matches("launch_tracked(app").count(), *calls, "{name}: launch_tracked calls");
            for e in *entries {
                assert!(src.contains(e), "{name} names {e}");
            }
            let raw = src.matches("launcher::launch(").count() + src.matches("super::launch(").count();
            assert_eq!(raw, usize::from(*name == "commands.rs"), "{name}: clients start only inside launch_tracked");
        }
        // In launch_tracked the gate is looked at after the cooldown and before the client starts.
        let lt = &files[0].1[files[0].1.find("pub(crate) async fn launch_tracked(").unwrap()..];
        let (cooldown, admit, start) = (lt.find("s.bulk.cooldown(").unwrap(), lt.find("admission::admit(").unwrap(), lt.find("crate::launcher::launch(").unwrap());
        assert!(cooldown < admit && admit < start, "cooldown, then the gate, then the launch");
    }

    #[tokio::test]
    async fn an_open_gate_lets_every_entry_through_at_once() {
        for entry in [Entry::Manual, Entry::Tray, Entry::Move, Entry::Bulk, Entry::Rejoin] {
            let paused = Cell::new(0);
            let (gate, looks) = scripted(&[None]);
            assert_eq!(admit(entry, gate, || false, |_| paused.set(paused.get() + 1), T).await, Room::Free, "{entry:?}");
            assert_eq!((looks.get(), paused.get()), (1, 0), "{entry:?}: one look, no pause");
        }
    }

    #[tokio::test]
    async fn manual_and_tray_launches_are_refused_with_the_reason_without_waiting() {
        for entry in [Entry::Manual, Entry::Tray] {
            let paused = Cell::new(0);
            let (gate, looks) = scripted(&[Some(WHY)]);
            assert_eq!(admit(entry, gate, || false, |_| paused.set(paused.get() + 1), T).await, Room::Refused(WHY.into()), "{entry:?}");
            assert_eq!((looks.get(), paused.get()), (1, 0), "{entry:?}: no wait, no pause notice");
        }
        assert!(refused_message(WHY).contains(WHY), "the user is told why");
        assert!(!refused_message(WHY).contains("by themselves"), "a refused launch doesn't promise to resume");
    }

    #[tokio::test]
    async fn pressure_that_appeared_during_the_cooldown_makes_a_batch_wait_until_it_clears() {
        // launch_tracked looks after its cooldown: the gate closed meanwhile, opens on the 4th look.
        let reasons = RefCell::new(Vec::new());
        let (gate, looks) = scripted(&[Some(WHY), Some(WHY), Some(WHY), None]);
        let room = admit(Entry::Bulk, gate, || false, |why| reasons.borrow_mut().push(why.to_owned()), T).await;
        assert_eq!(room, Room::Waited, "waited, so the caller takes a fresh cooldown and looks again");
        assert_eq!(looks.get(), 4);
        assert_eq!(*reasons.borrow(), vec![WHY.to_owned()], "the pause is explained once, with its reason");
    }

    #[tokio::test]
    async fn pressure_returning_after_a_pause_is_caught_by_the_next_look() {
        // After Waited the caller cools down again and admits again: the gate closed once more meanwhile.
        let (gate, _) = scripted(&[Some(WHY), None]);
        assert_eq!(admit(Entry::Bulk, gate, || false, |_| {}, T).await, Room::Waited);
        let paused = Cell::new(0);
        let (gate, _) = scripted(&[Some("CPU at 97 % (launches wait above 92 %)."), None]);
        assert_eq!(admit(Entry::Bulk, gate, || false, |_| paused.set(paused.get() + 1), T).await, Room::Waited);
        assert_eq!(paused.get(), 1, "the second pause is announced too");
    }

    #[tokio::test]
    async fn cancelling_ends_a_wait_and_nothing_launches() {
        // Cancel (or Stop all) arrives on the 3rd look while the gate stays closed.
        let asked = Cell::new(0);
        let cancelled = || {
            asked.set(asked.get() + 1);
            asked.get() >= 3
        };
        let (gate, looks) = scripted(&[Some(WHY)]);
        assert_eq!(admit(Entry::Bulk, gate, cancelled, |_| {}, T).await, Room::Cancelled);
        assert_eq!(looks.get(), 2, "no look at the gate after the cancel");
    }

    #[tokio::test]
    async fn a_cancel_wins_even_when_the_gate_is_open() {
        // Stop all pressed during the cooldown: no launch, whatever the gate says.
        let (gate, looks) = scripted(&[None]);
        assert_eq!(admit(Entry::Manual, gate, || true, |_| {}, T).await, Room::Cancelled);
        assert_eq!(looks.get(), 0);
    }

    #[tokio::test]
    async fn a_recovery_relaunch_waits_for_room_and_can_be_called_off() {
        // A rejoin or restart whose old client is closed waits rather than being dropped or refused...
        let (gate, _) = scripted(&[Some(WHY), Some(WHY), None]);
        assert_eq!(admit(Entry::Rejoin, gate, || false, |_| {}, T).await, Room::Waited);
        // ...and Close all (the relaunch no longer wanted) ends that wait.
        let wanted = Cell::new(true);
        let (gate, _) = scripted(&[Some(WHY)]);
        let room = admit(Entry::Rejoin, gate, || !wanted.get(), |_| wanted.set(false), T).await;
        assert_eq!(room, Room::Cancelled);
        // Moving an account (its client already closed) waits the same way.
        let (gate, _) = scripted(&[Some(WHY), None]);
        assert_eq!(admit(Entry::Move, gate, || false, |_| {}, T).await, Room::Waited);
    }

    #[test]
    fn the_installer_hold_is_named_before_the_update_hold() {
        assert_eq!(holds_of(false, None), None);
        assert_eq!(holds_of(true, None), Some(Refusal::Installing));
        assert_eq!(holds_of(false, Some("updating".into())), Some(Refusal::SelfUpdate("updating".into())));
        assert_eq!(holds_of(true, Some("updating".into())), Some(Refusal::Installing), "both: the installer first");
    }

    #[test]
    fn the_gate_names_pressure_before_the_startup_hold_and_asks_the_startup_hold_only_when_open() {
        let asked = Cell::new(0);
        let startup = |why: Option<&str>| {
            asked.set(asked.get() + 1);
            why.map(str::to_owned)
        };
        assert_eq!(gate_of(Some("memory".into()), || startup(Some("boot"))), Some(Refusal::Pressure("memory".into())), "both closed: pressure first");
        assert_eq!(asked.get(), 0, "a closed gate never reads the settings for the startup hold");
        assert_eq!(gate_of(None, || startup(Some("boot"))), Some(Refusal::Startup("boot".into())));
        assert_eq!(gate_of(None, || startup(None)), None);
        assert_eq!(asked.get(), 2);
    }

    #[test]
    fn a_closed_gate_that_will_not_retry_says_so_and_the_other_reasons_do_not() {
        assert!(Refusal::Pressure(WHY.into()).not_started().contains("won't retry"));
        assert!(Refusal::Startup("boot".into()).not_started().contains("won't retry"));
        assert_eq!(Refusal::SelfUpdate("updating".into()).not_started(), "updating");
        assert_eq!(Refusal::Network("public".into()).message(), "public");
        assert_eq!(Refusal::Installing.message(), crate::commands::installing());
    }
}

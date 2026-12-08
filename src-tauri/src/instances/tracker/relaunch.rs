//! Relaunches after a crash.

use super::*;

impl Tracker {
    /// Still a rejoin case (`wants_rejoin`), checked again after the launch delay: false once
    /// the user closed it, it reconnected, responds again or was cleared.
    pub fn still_wants_rejoin(&self, id: &str) -> bool {
        self.entries().iter().any(|e| e.inst.id == id && !e.closing && e.cause().is_some())
    }

    /// Still to be relaunched, after a check that took a while: `still_wants_rejoin` (`closed`: AltHarbor
    /// closed it for this, so only that it isn't cleared), unless Close all stopped the relaunch or
    /// the account was launched since it began.
    pub fn relaunch_wanted(&self, id: &str, closed: bool) -> bool {
        let entries = self.entries();
        let Some(me) = entries.iter().find(|e| e.inst.id == id) else { return false };
        let Some(began) = me.relaunching else { return false };
        (closed || (!me.closing && me.cause().is_some()))
            && !entries.iter().any(|e| e.inst.id != id && e.inst.account_id == me.inst.account_id && e.inst.started_at > began)
    }

    /// A relaunch of this client starts (`now`: Unix ms); false if one is at work already.
    pub fn begin_relaunch(&self, id: &str, now: i64) -> bool {
        self.entries().iter_mut().find(|e| e.inst.id == id).is_some_and(|e| {
            e.inst.relaunching = true;
            e.relaunching.replace(e.relaunching.unwrap_or(now)).is_none()
        })
    }

    /// Why this client's relaunch has to wait (None: it no longer does); the UI shows it.
    /// The relaunch of `id` waits for another launch to finish (`why` says so): shown as a wait,
    /// not as a problem.
    pub fn set_relaunch_waiting(&self, id: &str, why: String) {
        self.set_relaunch_problem(id, Some(why));
        if let Some(e) = self.entries().iter_mut().find(|e| e.inst.id == id) {
            e.inst.relaunch_waiting = true;
        }
    }

    pub fn set_relaunch_problem(&self, id: &str, why: Option<String>) {
        if let Some(e) = self.entries().iter_mut().find(|e| e.inst.id == id && e.relaunching.is_some()) {
            e.inst.relaunch_problem = why;
            e.inst.relaunch_waiting = false;
        }
    }

    /// Not stopped by Close all or a clear (it is over when its task ends).
    pub fn is_relaunching(&self, id: &str) -> bool {
        self.entries().iter().any(|e| e.inst.id == id && e.relaunching.is_some())
    }

    pub fn end_relaunch(&self, id: &str) {
        if let Some(e) = self.entries().iter_mut().find(|e| e.inst.id == id) {
            e.stop_relaunch();
        }
    }

    /// What is wrong with the client now, if it is still a rejoin case.
    pub fn cause_of(&self, id: &str) -> Option<CrashKind> {
        self.entries().iter().find(|e| e.inst.id == id).and_then(Entry::cause)
    }

    /// Close all: no relaunch still waiting goes ahead, and an ended client handed out but not yet
    /// picked up counts as closed by the user.
    pub fn cancel_relaunches(&self) {
        for e in self.entries().iter_mut() {
            e.stop_relaunch();
            e.closing |= e.inst.state == InstanceState::Exited;
        }
    }

    /// Clients still open that are only waiting to be closed and relaunched.
    pub fn relaunches_open(&self) -> usize {
        self.entries().iter().filter(|e| e.relaunching.is_some() && !e.closing && e.inst.state != InstanceState::Exited && e.cause().is_some()).count()
    }
}

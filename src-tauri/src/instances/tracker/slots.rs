//! Window slots: which account has which place in the grid.

use super::*;

impl Tracker {
    pub(super) fn slots(&self) -> MutexGuard<'_, Vec<i64>> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Layout slots for `accounts`, in their order (`reserve`). `batch`: a batch takes its slots up
    /// front, so they follow the list, not which client loads first; until `end_batch_slots` its
    /// accounts count as running, so nothing launched meanwhile takes or trims their slots.
    pub fn reserve_slots(&self, accounts: &[i64], batch: bool) {
        let pending = {
            let mut p = self.slots_pending.lock().unwrap_or_else(|e| e.into_inner());
            if batch {
                *p = accounts.to_vec();
            }
            p.clone()
        };
        let live = self.slot_holders(pending);
        reserve(&mut self.slots(), accounts, &|a| live.contains(&a));
    }

    /// Accounts whose slot stays theirs: running ones, ones with a rejoin or restart on its way
    /// (it keeps the slot for the new client), and `pending` (a batch's, still starting).
    fn slot_holders(&self, pending: Vec<i64>) -> Vec<i64> {
        let mut live: Vec<i64> = self
            .entries()
            .iter()
            .filter(|e| e.inst.state != InstanceState::Exited || e.relaunching.is_some())
            .map(|e| e.inst.account_id)
            .collect();
        live.extend(pending);
        live
    }

    /// What a batch of `accounts` would make the slots (account id by slot), without changing
    /// them, and which accounts have a client (not a running batch's still to start): for the layout preview.
    pub fn preview_slots(&self, accounts: &[i64]) -> (Vec<i64>, Vec<i64>) {
        let live = self.slot_holders(self.pending_slots());
        let mut slots = self.slots().clone();
        reserve(&mut slots, accounts, &|a| live.contains(&a));
        (slots, self.slot_holders(Vec::new()))
    }

    /// A running batch's accounts, whose slots are kept while they start.
    pub fn pending_slots(&self) -> Vec<i64> {
        self.slots_pending.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The batch is over: its accounts that didn't start give their slots up (trimmed at the end).
    pub fn end_batch_slots(&self) {
        self.slots_pending.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.reserve_slots(&[], false);
    }

    /// The slots in this order from now on (the Dashboard's Tile laid them out so). `fit`: as the
    /// Fit grid; else the next Fit arrival lays every window out again.
    pub fn set_slots(&self, accounts: Vec<i64>, fit: bool) {
        self.fit_n.store(if fit { accounts.len() } else { 0 }, Ordering::Relaxed);
        *self.slots() = accounts;
    }

    /// `account`'s layout slot (reserved now if it has none) and how many slots there are.
    pub fn slot_of(&self, account: i64) -> (usize, usize) {
        if !self.slots().contains(&account) {
            self.reserve_slots(&[account], false);
        }
        let s = self.slots();
        (s.iter().position(|&a| a == account).unwrap_or(s.len()), s.len())
    }

    /// Running clients already in a game (or disconnected from one: they keep their slot), past their
    /// launch steps, that hold a layout slot: (instance id, pid, slot, account id). Loading ones get
    /// placed when they arrive.
    pub fn slotted(&self) -> Vec<(String, u32, usize, i64)> {
        let slots = self.slots().clone();
        self.entries()
            .iter()
            .filter(|e| matches!(e.inst.state, InstanceState::InGame | InstanceState::Disconnected) && e.window_seen)
            .filter_map(|e| Some((e.inst.id.clone(), client_of(e)?.0, slots.iter().position(|&a| a == e.inst.account_id)?, e.inst.account_id)))
            .collect()
    }
}

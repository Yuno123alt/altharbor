//! Resource pressure (AltHarbor): one shared monitor loop that reads the PC as a whole, the
//! manager itself (its own process and its WebView2 subprocesses, kept apart from Roblox), and
//! decides whether launches should wait.
//!
//! - System: available physical memory, commit charge against the commit limit (RAM + page
//!   file: what running out of looks like "out of memory" even with RAM free), CPU over all
//!   cores, and hard page-ins per second (`\Memory\Pages Input/sec`) as the paging signal.
//! - Manager: private working set, working set, private bytes (commit) and CPU of this process
//!   and, separately, of its descendant processes (WebView2). CPU is always "% of all logical
//!   processors", the same scale the per-client figures use, so they add up.
//! - Gate: a launch waits while a limit has been crossed for `sustain_samples` readings in a
//!   row; it opens again after `clear_samples` readings back under. One spike never pauses a
//!   batch, and one good reading never resumes it.
//! - Advice: how many more clients the measured per-client footprint leaves room for, after
//!   the configured headroom. A working set lowered by trimming is not counted as memory freed:
//!   the advice uses each client's private bytes (commit) for the commit limit too.
//!
//! History is a ring of at most `HISTORY` samples; nothing grows without bound. Nothing here
//! opens a process with more than PROCESS_QUERY_LIMITED_INFORMATION, nor reads its memory.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use ts_rs::TS;
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterValue,
    PdhOpenQueryW,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};
use windows::core::{Owned, PCWSTR, w};

use crate::App;

/// How often the shared loop samples.
pub const INTERVAL: Duration = Duration::from_secs(2);
/// Samples kept: 30 minutes at `INTERVAL`.
pub const HISTORY: usize = 900;
const MB: f64 = 1024.0 * 1024.0;
/// Key of the policy beside the settings.
const POLICY_KEY: &str = "pressure_policy";

/// When launches wait, and how much room the advice keeps free. All user-configurable.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct PressurePolicy {
    /// Launches wait while less physical memory than this is available.
    pub min_available_mb: u32,
    /// Launches wait while commit charge is above this share of the commit limit.
    pub max_commit_pct: f64,
    /// Launches wait while the whole PC's CPU is above this.
    pub max_cpu_pct: f64,
    /// Launches wait while hard page-ins per second stay above this (0: not checked).
    pub max_pages_in_per_s: f64,
    /// Readings in a row over a limit before launches wait.
    pub sustain_samples: u32,
    /// Readings in a row back under before they go on.
    pub clear_samples: u32,
    /// Memory the capacity advice leaves free.
    pub headroom_mb: u32,
}

impl Default for PressurePolicy {
    fn default() -> Self {
        Self {
            min_available_mb: 3072,
            max_commit_pct: 90.0,
            max_cpu_pct: 92.0,
            max_pages_in_per_s: 2000.0,
            sustain_samples: 3,
            clear_samples: 3,
            headroom_mb: 4096,
        }
    }
}

impl PressurePolicy {
    /// Out-of-range values are refused, not clamped, so the user sees what they set.
    pub fn check(&self) -> Result<(), String> {
        if !(256..=65_536).contains(&self.min_available_mb) {
            return Err("Minimum available memory must be 256 to 65536 MB.".into());
        }
        if !(50.0..=99.0).contains(&self.max_commit_pct) {
            return Err("Maximum commit must be 50 to 99 %.".into());
        }
        if !(30.0..=100.0).contains(&self.max_cpu_pct) {
            return Err("Maximum CPU must be 30 to 100 %.".into());
        }
        if !(0.0..=100_000.0).contains(&self.max_pages_in_per_s) {
            return Err("Maximum page-ins must be 0 to 100000 per second.".into());
        }
        if !(1..=60).contains(&self.sustain_samples) || !(1..=60).contains(&self.clear_samples) {
            return Err("Sample counts must be 1 to 60.".into());
        }
        if self.headroom_mb > 65_536 {
            return Err("Headroom must be at most 65536 MB.".into());
        }
        Ok(())
    }
}

/// The PC as a whole.
#[derive(Serialize, TS, Clone, Copy, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SystemReading {
    pub available_mb: f64,
    pub total_mb: f64,
    /// Commit charge (all processes' committed memory).
    pub commit_used_mb: f64,
    /// Commit limit: RAM plus the page file as it is now.
    pub commit_limit_mb: f64,
    /// All logical processors, 0-100; None on the first reading.
    pub cpu_pct: Option<f64>,
    /// Hard page faults read from disk per second; None where the counter is missing.
    pub pages_in_per_s: Option<f64>,
}

impl SystemReading {
    pub fn commit_pct(&self) -> f64 {
        if self.commit_limit_mb > 0.0 { self.commit_used_mb / self.commit_limit_mb * 100.0 } else { 0.0 }
    }
}

/// One group of processes (the manager's own, or its WebView2 children).
#[derive(Serialize, TS, Clone, Copy, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProcessGroup {
    pub processes: u32,
    /// Task Manager's Memory column.
    pub private_working_set_mb: f64,
    /// Working set including shared pages.
    pub working_set_mb: f64,
    /// Private bytes: Task Manager's Commit size.
    pub private_bytes_mb: f64,
    /// % of all logical processors; None until two readings exist.
    pub cpu_pct: Option<f64>,
}

#[derive(Serialize, TS, Clone, Copy, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ManagerUsage {
    /// This process.
    pub main: ProcessGroup,
    /// Its descendants (WebView2 browser, renderer, GPU and utility processes).
    pub webview: ProcessGroup,
}

/// What Roblox clients the manager follows use, summed.
#[derive(Serialize, TS, Clone, Copy, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ClientsUsage {
    pub clients: u32,
    pub private_working_set_mb: f64,
    pub working_set_mb: f64,
    pub private_bytes_mb: f64,
    pub cpu_pct: f64,
}

/// One point of the bounded history.
#[derive(Serialize, TS, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PressureSample {
    pub at_ms: i64,
    pub system: SystemReading,
    pub manager: ManagerUsage,
    pub clients: ClientsUsage,
    /// How late this tick ran, a responsiveness signal for the manager's runtime.
    pub loop_lag_ms: u32,
    pub gated: bool,
}

#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CapacityAdvice {
    /// Clients measured.
    pub running: u32,
    /// Average per running client.
    pub per_client_working_set_mb: f64,
    pub per_client_private_bytes_mb: f64,
    pub per_client_cpu_pct: f64,
    /// More clients the memory left after headroom has room for.
    pub more_by_memory: u32,
    /// More the commit limit has room for (up to `max_commit_pct`).
    pub more_by_commit: u32,
    /// More the CPU has room for (up to `max_cpu_pct`); None while CPU is unknown.
    pub more_by_cpu: Option<u32>,
    /// The smallest of the above, added to `running`. An estimate, not a guarantee.
    pub suggested_total: u32,
    pub limited_by: String,
}

#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PressureStatus {
    pub latest: Option<PressureSample>,
    /// Why launches wait now; None: they don't.
    pub gate: Option<String>,
    /// Which limit `gate` is about; None with `gate`.
    pub gate_limit: Option<LaunchLimit>,
    pub policy: PressurePolicy,
    /// None until a client runs (nothing measured yet).
    pub advice: Option<CapacityAdvice>,
    /// Oldest first, at most `HISTORY`.
    pub history: Vec<PressureSample>,
}

/// One of the policy's launch limits.
#[derive(Serialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum LaunchLimit {
    Memory,
    Commit,
    Cpu,
    PagesIn,
}

/// The first limit `r` crosses, and why (pure).
pub fn over_limit(r: &SystemReading, p: &PressurePolicy) -> Option<(LaunchLimit, String)> {
    if r.total_mb > 0.0 && r.available_mb < p.min_available_mb as f64 {
        return Some((LaunchLimit::Memory, tr!(
            "Only {available} MB of memory available (launches wait below {floor} MB).",
            available = format!("{:.0}", r.available_mb),
            floor = p.min_available_mb
        )));
    }
    if r.commit_pct() > p.max_commit_pct {
        return Some((LaunchLimit::Commit, tr!(
            "Commit charge at {pct} % of the limit ({used} of {limit} MB; launches wait above {max} %).",
            pct = format!("{:.0}", r.commit_pct()),
            used = format!("{:.0}", r.commit_used_mb),
            limit = format!("{:.0}", r.commit_limit_mb),
            max = format!("{:.0}", p.max_commit_pct)
        )));
    }
    if let Some(cpu) = r.cpu_pct.filter(|&c| c > p.max_cpu_pct) {
        return Some((LaunchLimit::Cpu, tr!("CPU at {cpu} % (launches wait above {max} %).", cpu = format!("{cpu:.0}"), max = format!("{:.0}", p.max_cpu_pct))));
    }
    if p.max_pages_in_per_s > 0.0
        && let Some(pages) = r.pages_in_per_s.filter(|&x| x > p.max_pages_in_per_s)
    {
        return Some((LaunchLimit::PagesIn, tr!(
            "Windows is paging heavily: {pages} pages read from disk per second (launches wait above {max}).",
            pages = format!("{pages:.0}"),
            max = format!("{:.0}", p.max_pages_in_per_s)
        )));
    }
    None
}

/// Sustained-pressure hysteresis (pure).
#[derive(Default, Debug, Clone)]
pub struct Gate {
    over: u32,
    under: u32,
    closed: Option<(LaunchLimit, String)>,
}

impl Gate {
    pub fn update(&mut self, r: &SystemReading, p: &PressurePolicy) -> Option<&str> {
        match over_limit(r, p) {
            Some(why) => {
                self.under = 0;
                self.over = self.over.saturating_add(1);
                if self.over >= p.sustain_samples.max(1) {
                    // Keep the newest reason: the numbers in it move.
                    self.closed = Some(why);
                } else if self.closed.is_some() {
                    self.closed = Some(why);
                }
            }
            None => {
                self.over = 0;
                self.under = self.under.saturating_add(1);
                if self.under >= p.clear_samples.max(1) {
                    self.closed = None;
                }
            }
        }
        self.reason()
    }

    pub fn reason(&self) -> Option<&str> {
        self.closed.as_ref().map(|(_, why)| why.as_str())
    }

    pub fn limit(&self) -> Option<LaunchLimit> {
        self.closed.as_ref().map(|&(l, _)| l)
    }
}

/// Room for more clients from measurements (pure). None with no client measured.
pub fn advise(sys: &SystemReading, clients: &ClientsUsage, p: &PressurePolicy) -> Option<CapacityAdvice> {
    if clients.clients == 0 {
        return None;
    }
    let n = clients.clients as f64;
    let ws = clients.working_set_mb / n;
    let private = clients.private_bytes_mb / n;
    let cpu = clients.cpu_pct / n;
    let room = |free: f64, each: f64| if each > 0.0 && free > 0.0 { (free / each).floor() as u32 } else { 0 };
    // Physical memory: what is available now, minus the headroom and the launch gate's floor.
    let mem_free = sys.available_mb - p.headroom_mb as f64 - p.min_available_mb as f64;
    // Per client the larger of its working set and commit: a trimmed working set isn't freed memory.
    let more_by_memory = room(mem_free, ws.max(private * 0.5).max(1.0));
    let commit_free = sys.commit_limit_mb * p.max_commit_pct / 100.0 - sys.commit_used_mb;
    let more_by_commit = room(commit_free, private.max(1.0));
    let more_by_cpu = sys.cpu_pct.map(|c| room(p.max_cpu_pct - c, cpu.max(0.5)));
    let (mut more, mut limited_by) = (more_by_memory, "memory");
    if more_by_commit < more {
        (more, limited_by) = (more_by_commit, "commit");
    }
    if let Some(c) = more_by_cpu.filter(|&c| c < more) {
        (more, limited_by) = (c, "CPU");
    }
    Some(CapacityAdvice {
        running: clients.clients,
        per_client_working_set_mb: ws,
        per_client_private_bytes_mb: private,
        per_client_cpu_pct: cpu,
        more_by_memory,
        more_by_commit,
        more_by_cpu,
        suggested_total: clients.clients + more,
        limited_by: limited_by.into(),
    })
}

/// Pushes into a bounded ring (pure helper).
pub fn push_bounded<T>(ring: &mut VecDeque<T>, item: T, cap: usize) {
    while ring.len() >= cap.max(1) {
        ring.pop_front();
    }
    ring.push_back(item);
}

struct PagesCounter {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

// SAFETY: PDH handles may be used from any thread; access is serialized by the Monitor's mutex.
unsafe impl Send for PagesCounter {}

impl Drop for PagesCounter {
    fn drop(&mut self) {
        // SAFETY: opened in `open`, closed once.
        unsafe { PdhCloseQuery(self.query) };
    }
}

impl PagesCounter {
    fn open() -> Option<PagesCounter> {
        let (mut query, mut counter) = (PDH_HQUERY::default(), PDH_HCOUNTER::default());
        // SAFETY: out-pointers are locals; the path is a NUL-terminated literal.
        let status = unsafe {
            let mut s = PdhOpenQueryW(PCWSTR::null(), 0, &mut query);
            if s == 0 {
                s = PdhAddEnglishCounterW(query, w!(r"\Memory\Pages Input/sec"), 0, &mut counter);
            }
            s
        };
        if status != 0 {
            log::info!("pressure: page-in counter unavailable (PDH {status:#x})");
            if !query.is_invalid() {
                // SAFETY: opened above.
                unsafe { PdhCloseQuery(query) };
            }
            return None;
        }
        // A rate: the first collection only sets the baseline.
        // SAFETY: the query is open.
        unsafe { PdhCollectQueryData(query) };
        Some(PagesCounter { query, counter })
    }

    fn read(&self) -> Option<f64> {
        // SAFETY: the query is ours and open; `v` is a local.
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            let mut v = PDH_FMT_COUNTERVALUE::default();
            if PdhGetFormattedCounterValue(self.counter, PDH_FMT_DOUBLE, None, &mut v) != 0 {
                return None;
            }
            Some(v.Anonymous.doubleValue)
        }
    }
}

/// Physical memory and commit (bytes → MB).
fn memory_status() -> Option<(f64, f64, f64, f64)> {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: a local MEMORYSTATUSEX whose dwLength says its size.
    unsafe { GlobalMemoryStatusEx(&mut m) }.inspect_err(|e| log::debug!("pressure: memory status unreadable: {e}")).ok()?;
    // ullTotalPageFile / ullAvailPageFile are the commit limit and what is left of it.
    let limit = m.ullTotalPageFile as f64 / MB;
    let used = m.ullTotalPageFile.saturating_sub(m.ullAvailPageFile) as f64 / MB;
    Some((m.ullAvailPhys as f64 / MB, m.ullTotalPhys as f64 / MB, used, limit))
}

/// (pid, parent pid) of every process (a Toolhelp snapshot: no process handles).
fn process_tree() -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    // SAFETY: the snapshot handle is owned and closed on drop; the entry is a local with its size set.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let snap = Owned::new(snap);
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(*snap, &mut e).is_ok() {
            loop {
                out.push((e.th32ProcessID, e.th32ParentProcessID));
                if Process32NextW(*snap, &mut e).is_err() {
                    break;
                }
            }
        }
    }
    out
}

/// Descendants of `root` (pure). `started` gives a process's start time: a child must not be
/// older than its parent, or its parent pid was reused by an unrelated process.
pub fn descendants(tree: &[(u32, u32)], root: u32, started: impl Fn(u32) -> Option<u64>) -> Vec<u32> {
    let mut out = Vec::new();
    let mut frontier = vec![root];
    while let Some(parent) = frontier.pop() {
        let parent_t0 = started(parent);
        for &(pid, ppid) in tree {
            if ppid != parent || pid == parent || pid == root || out.contains(&pid) {
                continue;
            }
            match (parent_t0, started(pid)) {
                (Some(p), Some(c)) if c >= p => {}
                _ => continue,
            }
            out.push(pid);
            frontier.push(pid);
        }
    }
    out
}

fn start_of(pid: u32) -> Option<u64> {
    let h = super::process::open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE)?;
    super::process::started(*h)
}

struct State {
    gate: Gate,
    history: VecDeque<PressureSample>,
    pages: Option<Option<PagesCounter>>,
    /// Previous CPU ticks per (pid, start time), for the manager's processes.
    cpu: HashMap<(u32, u64), (u64, Instant)>,
    policy: Option<PressurePolicy>,
}

pub struct Monitor {
    state: Mutex<State>,
}

impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}

impl Monitor {
    pub fn new() -> Monitor {
        Monitor { state: Mutex::new(State { gate: Gate::default(), history: VecDeque::new(), pages: None, cpu: HashMap::new(), policy: None }) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Why launches should wait now; None: go.
    pub fn launch_gate(&self) -> Option<String> {
        self.lock().gate.reason().map(str::to_owned)
    }

    pub fn status(&self, policy: PressurePolicy) -> PressureStatus {
        let st = self.lock();
        let latest = st.history.back().copied();
        let advice = latest.and_then(|l| advise(&l.system, &l.clients, &policy));
        PressureStatus { latest, gate: st.gate.reason().map(str::to_owned), gate_limit: st.gate.limit(), policy, advice, history: st.history.iter().copied().collect() }
    }

    /// Readings of the manager's own process group.
    fn group(&self, st: &mut State, pids: &[u32], cores: f64, now: Instant) -> ProcessGroup {
        let mut g = ProcessGroup::default();
        let mut cpu = 0.0;
        let mut cpu_known = false;
        for &pid in pids {
            let Some(t0) = start_of(pid) else { continue };
            let Some(r) = super::metrics::read(pid, t0) else { continue };
            g.processes += 1;
            g.private_working_set_mb += r.memory as f64 / MB;
            g.working_set_mb += r.working_set as f64 / MB;
            g.private_bytes_mb += r.private as f64 / MB;
            if let Some((ticks, at)) = st.cpu.insert((pid, t0), (r.cpu, now)) {
                let secs = now.duration_since(at).as_secs_f64();
                if secs > 0.0 {
                    cpu += r.cpu.saturating_sub(ticks) as f64 / 1e7 / secs / cores * 100.0;
                    cpu_known = true;
                }
            }
        }
        g.cpu_pct = cpu_known.then_some(cpu.min(100.0));
        g
    }

    /// One tick of the shared loop.
    pub fn tick(&self, app: &AppHandle, lag: Duration) {
        let s = app.state::<App>();
        let policy = self.policy(&s);
        let cpu_pct = s.metrics.system().and_then(|u| u.cpu_pct);
        let clients = s.tracker.clients();
        let metrics = s.metrics.sample(&clients);
        let mut usage = ClientsUsage { clients: metrics.len() as u32, ..Default::default() };
        for m in &metrics {
            usage.private_working_set_mb += m.memory_mb;
            usage.working_set_mb += m.working_set_mb;
            usage.private_bytes_mb += m.private_mb;
            usage.cpu_pct += m.cpu_pct.unwrap_or(0.0);
        }
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        let me = std::process::id();
        let kids = descendants(&process_tree(), me, start_of);
        let mut st = self.lock();
        let pages = st.pages.get_or_insert_with(PagesCounter::open).as_ref().and_then(PagesCounter::read);
        let Some((available_mb, total_mb, commit_used_mb, commit_limit_mb)) = memory_status() else { return };
        let system = SystemReading { available_mb, total_mb, commit_used_mb, commit_limit_mb, cpu_pct, pages_in_per_s: pages };
        let now = Instant::now();
        let main = self.group(&mut st, &[me], cores, now);
        let webview = self.group(&mut st, &kids, cores, now);
        // Forget CPU baselines of processes that are gone (bounded).
        st.cpu.retain(|_, (_, at)| now.duration_since(*at) < INTERVAL * 5);
        let was = st.gate.reason().map(str::to_owned);
        let gated = st.gate.update(&system, &policy).is_some();
        let now_reason = st.gate.reason().map(str::to_owned);
        // On a change of state only: the reason carries the live reading, so it differs every sample.
        if was.is_some() != now_reason.is_some() {
            match &now_reason {
                Some(why) => log::warn!("pressure: launches wait: {why}"),
                None => log::info!("pressure: launches may go on"),
            }
        }
        let sample = PressureSample {
            at_ms: crate::commands::now_ms(),
            system,
            manager: ManagerUsage { main, webview },
            clients: usage,
            loop_lag_ms: lag.as_millis().min(u32::MAX as u128) as u32,
            gated,
        };
        push_bounded(&mut st.history, sample, HISTORY);
    }

    /// The saved policy (cached), else the default.
    pub fn policy(&self, s: &App) -> PressurePolicy {
        if let Some(p) = self.lock().policy.clone() {
            return p;
        }
        let p = s
            .db
            .setting_value(POLICY_KEY)
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_str::<PressurePolicy>(&v).inspect_err(|e| log::warn!("pressure: saved policy unreadable, using defaults: {e}")).ok())
            .unwrap_or_default();
        self.lock().policy = Some(p.clone());
        p
    }

    pub fn set_policy(&self, s: &App, p: PressurePolicy) -> crate::error::Result<()> {
        p.check().map_err(crate::error::AppError::Invalid)?;
        let json = serde_json::to_string(&p).map_err(|e| crate::error::AppError::Internal(e.to_string()))?;
        s.db.set_setting_value(POLICY_KEY, Some(&json))?;
        self.lock().policy = Some(p);
        Ok(())
    }
}

/// The one shared monitor loop: a sample every `INTERVAL`, on a blocking thread so a slow
/// Windows call never holds the async runtime.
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

pub fn spawn(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut due = Instant::now();
        loop {
            due += INTERVAL;
            let wait = due.saturating_duration_since(Instant::now());
            tokio::time::sleep(wait).await;
            let lag = Instant::now().saturating_duration_since(due);
            if lag > INTERVAL * 3 {
                // Asleep or suspended: start the schedule over instead of catching up.
                due = Instant::now();
            }
            let a = app.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || a.state::<App>().pressure.tick(&a, lag)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sys(avail: f64, commit: f64, cpu: Option<f64>) -> SystemReading {
        SystemReading { available_mb: avail, total_mb: 32_000.0, commit_used_mb: commit, commit_limit_mb: 40_000.0, cpu_pct: cpu, pages_in_per_s: Some(0.0) }
    }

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

    #[test]
    fn one_spike_does_not_gate_and_one_good_reading_does_not_clear() {
        let p = PressurePolicy::default();
        let mut g = Gate::default();
        let bad = sys(1000.0, 1000.0, Some(10.0));
        let good = sys(20_000.0, 1000.0, Some(10.0));
        assert!(g.update(&bad, &p).is_none());
        assert!(g.update(&good, &p).is_none(), "the run of bad readings was broken");
        for _ in 0..2 {
            assert!(g.update(&bad, &p).is_none());
        }
        assert!(g.update(&bad, &p).is_some(), "three in a row gate");
        assert_eq!(g.limit(), Some(LaunchLimit::Memory));
        assert!(g.update(&good, &p).is_some());
        assert!(g.update(&good, &p).is_some());
        assert!(g.update(&good, &p).is_none(), "three good readings clear");
        assert_eq!(g.limit(), None, "the limit clears with the reason");
    }

    #[test]
    fn each_limit_is_named() {
        let p = PressurePolicy::default();
        let named = |r: &SystemReading, limit: LaunchLimit, word: &str| {
            let (l, why) = over_limit(r, &p).unwrap();
            assert_eq!(l, limit);
            assert!(why.contains(word), "{why}");
        };
        named(&sys(1000.0, 0.0, None), LaunchLimit::Memory, "memory available");
        named(&sys(20_000.0, 39_000.0, None), LaunchLimit::Commit, "Commit");
        named(&sys(20_000.0, 0.0, Some(99.0)), LaunchLimit::Cpu, "CPU");
        // Several over at once: the first in order holds launches.
        named(&sys(1000.0, 39_000.0, Some(99.0)), LaunchLimit::Memory, "memory available");
        let mut paging = sys(20_000.0, 0.0, Some(5.0));
        paging.pages_in_per_s = Some(9000.0);
        named(&paging, LaunchLimit::PagesIn, "paging");
        assert!(over_limit(&sys(20_000.0, 0.0, Some(5.0)), &p).is_none());
        // Unknown CPU (first reading) never gates.
        assert!(over_limit(&sys(20_000.0, 0.0, None), &p).is_none());
    }

    #[test]
    fn advice_uses_commit_not_only_a_trimmed_working_set() {
        let p = PressurePolicy::default();
        // Two clients with a trimmed 100 MB working set but 1.5 GB commit each.
        let c = ClientsUsage { clients: 2, private_working_set_mb: 150.0, working_set_mb: 200.0, private_bytes_mb: 3000.0, cpu_pct: 10.0 };
        let a = advise(&sys(20_000.0, 10_000.0, Some(20.0)), &c, &p).unwrap();
        // memory: (20000-4096-3072)/max(100, 750) = 17; commit: (36000-10000)/1500 = 17; cpu: 72/5 = 14
        assert_eq!(a.more_by_memory, 17);
        assert_eq!(a.more_by_commit, 17);
        assert_eq!(a.more_by_cpu, Some(14));
        assert_eq!((a.suggested_total, a.limited_by.as_str()), (16, "CPU"));
        assert!(advise(&sys(20_000.0, 0.0, None), &ClientsUsage::default(), &p).is_none());
    }

    #[test]
    fn no_room_is_zero_not_negative() {
        let p = PressurePolicy::default();
        let c = ClientsUsage { clients: 4, private_working_set_mb: 4000.0, working_set_mb: 6000.0, private_bytes_mb: 8000.0, cpu_pct: 80.0 };
        let a = advise(&sys(2000.0, 39_500.0, Some(95.0)), &c, &p).unwrap();
        assert_eq!((a.more_by_memory, a.more_by_commit, a.more_by_cpu, a.suggested_total), (0, 0, Some(0), 4));
    }

    #[test]
    fn history_is_bounded() {
        let mut r = VecDeque::new();
        for i in 0..10 {
            push_bounded(&mut r, i, 3);
        }
        assert_eq!(r.into_iter().collect::<Vec<_>>(), vec![7, 8, 9]);
    }

    #[test]
    fn descendants_skip_reused_parent_pids() {
        // 10 is us (t=100); 11 our child (t=110); 12 its child (t=120);
        // 13 claims parent 10 but started before us: 10 was reused, not ours.
        let tree = [(10, 1), (11, 10), (12, 11), (13, 10), (14, 99)];
        let t0 = |pid: u32| match pid {
            10 => Some(100),
            11 => Some(110),
            12 => Some(120),
            13 => Some(50),
            _ => Some(1),
        };
        let mut d = descendants(&tree, 10, t0);
        d.sort();
        assert_eq!(d, vec![11, 12]);
    }

    #[test]
    fn policy_check_refuses_out_of_range() {
        assert!(PressurePolicy::default().check().is_ok());
        assert!(PressurePolicy { max_commit_pct: 100.0, ..Default::default() }.check().is_err());
        assert!(PressurePolicy { sustain_samples: 0, ..Default::default() }.check().is_err());
    }

    // ---- admit: the one launch-gate check every launch path goes through ----

    use std::cell::{Cell, RefCell};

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
            ("commands.rs", code(include_str!("../commands.rs")), &["Entry::Manual", "Entry::Move"][..], 2),
            ("tray.rs", code(include_str!("../tray.rs")), &["Entry::Tray"][..], 1),
            ("rejoin.rs", code(include_str!("rejoin.rs")), &["Entry::Rejoin"][..], 1),
            ("bulk.rs", code(include_str!("../launcher/bulk.rs")), &["Entry::Bulk"][..], 1),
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
        let (cooldown, admit, start) = (lt.find("s.bulk.cooldown(").unwrap(), lt.find("pressure::admit(").unwrap(), lt.find("crate::launcher::launch(").unwrap());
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
}

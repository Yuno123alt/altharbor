//! Staged real-client benchmark (AltHarbor). Only on the user's explicit authorization: it
//! launches real Roblox clients for the accounts the user picked.
//!
//! Stages (default 1, 2, 4, 8, 12, 16, 20, never more than the accounts picked): each stage
//! launches the next accounts as an ordinary batch (`bulk::start`: sequential, cancellable,
//! pressure-gated), waits `settle_s`, then measures for `measure_s` from the shared monitor
//! (`instances::pressure`): startup peaks during launch + settle, sustained averages during the
//! measure window, page-ins, the manager's own use and its loop lag, and the clients' states.
//! A stage that isn't healthy (`verdict`) stops the escalation; the clients that stage started
//! are closed (only those: they're this benchmark's own), and the highest healthy count is
//! soaked for `soak_min` minutes. The report is kept in memory and written as JSON under
//! `<data>/benchmarks/`. Clients still running at the end are left running; nothing unrelated
//! is ever closed. Synthetic tests can't stand in for this: it measures what really happened.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use ts_rs::TS;

use crate::App;
use crate::error::{AppError, Result};
use crate::instances::pressure::{PressurePolicy, PressureSample};
use crate::model::{BulkRequest, InstanceState, LaunchTarget, SameServer};

pub const DEFAULT_STAGES: [u32; 7] = [1, 2, 4, 8, 12, 16, 20];
/// Manager loop lag above this means the manager itself stopped keeping up.
const MAX_LOOP_LAG_MS: u32 = 1000;
/// Share of measure samples the launch gate may be closed for.
const MAX_GATED_SHARE: f64 = 0.25;
const POLL: Duration = Duration::from_secs(2);

#[derive(Deserialize, TS, Clone, Debug)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BenchRequest {
    /// Launch order; stage n uses the first n.
    pub account_ids: Vec<i64>,
    pub target: LaunchTarget,
    #[serde(default)]
    pub same_server: SameServer,
    /// Empty: `DEFAULT_STAGES` up to the number of accounts.
    #[serde(default)]
    pub stages: Vec<u32>,
    pub delay_ms: u32,
    pub settle_s: u32,
    pub measure_s: u32,
    pub soak_min: u32,
    /// The user's explicit go-ahead to launch real clients on these accounts.
    pub authorized: bool,
}

#[derive(Serialize, TS, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct StageMeasure {
    pub clients: u32,
    pub in_game: u32,
    /// Clients of this benchmark that disconnected or exited.
    pub lost: u32,
    pub launch_secs: f64,
    /// Startup (launch + settle) peaks.
    pub startup_peak_commit_pct: f64,
    pub startup_min_available_mb: f64,
    pub startup_max_cpu_pct: f64,
    /// Sustained (measure window) values.
    pub avg_cpu_pct: f64,
    pub max_cpu_pct: f64,
    pub min_available_mb: f64,
    pub max_commit_pct: f64,
    pub avg_pages_in_per_s: f64,
    pub max_pages_in_per_s: f64,
    pub clients_working_set_mb: f64,
    pub clients_private_bytes_mb: f64,
    pub clients_cpu_pct: f64,
    /// Manager process + its WebView2 processes (private working set, MB / CPU %).
    pub manager_private_working_set_mb: f64,
    pub manager_cpu_pct: f64,
    pub max_loop_lag_ms: u32,
    /// Share of samples during which launches were held for pressure.
    pub gated_share: f64,
    pub samples: u32,
}

#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct StageResult {
    pub clients: u32,
    pub measure: StageMeasure,
    pub healthy: bool,
    pub reasons: Vec<String>,
}

#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BenchReport {
    pub id: String,
    pub started_at: i64,
    pub stages_planned: Vec<u32>,
    pub stages: Vec<StageResult>,
    pub highest_stable: Option<u32>,
    pub soak: Option<StageResult>,
    /// running | done | cancelled | failed
    pub status: String,
    pub message: Option<String>,
    pub file: Option<String>,
}

#[derive(Default)]
pub struct Bench {
    report: Mutex<Option<BenchReport>>,
    cancel: AtomicBool,
}

impl Bench {
    fn set(&self, f: impl FnOnce(&mut BenchReport)) {
        if let Some(r) = self.report.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            f(r);
        }
    }
    fn get(&self) -> Option<BenchReport> {
        self.report.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// The stages to run (pure): the requested ones (or the defaults), strictly increasing, each at
/// most the number of accounts.
pub fn plan(requested: &[u32], accounts: usize) -> std::result::Result<Vec<u32>, String> {
    let base: Vec<u32> = if requested.is_empty() { DEFAULT_STAGES.to_vec() } else { requested.to_vec() };
    if base.windows(2).any(|w| w[0] >= w[1]) || base.first().is_some_and(|&f| f == 0) {
        return Err("Stages must be increasing counts starting at 1 or more.".into());
    }
    let out: Vec<u32> = base.into_iter().filter(|&n| n as usize <= accounts).collect();
    if out.is_empty() {
        return Err("Pick at least as many accounts as the first stage.".into());
    }
    Ok(out)
}

/// Whether a stage was healthy, and why not (pure).
pub fn verdict(m: &StageMeasure, p: &PressurePolicy) -> Vec<String> {
    let mut why = Vec::new();
    if m.in_game < m.clients {
        why.push(format!("{} of {} clients were not in a game at the end.", m.clients - m.in_game, m.clients));
    }
    if m.lost > 0 {
        why.push(format!("{} client(s) disconnected or exited.", m.lost));
    }
    if m.samples == 0 {
        why.push("No measurements were taken.".into());
        return why;
    }
    if m.min_available_mb < p.min_available_mb as f64 {
        why.push(format!("Available memory fell to {:.0} MB (minimum {}).", m.min_available_mb, p.min_available_mb));
    }
    if m.max_commit_pct > p.max_commit_pct {
        why.push(format!("Commit charge reached {:.0} % (limit {:.0} %).", m.max_commit_pct, p.max_commit_pct));
    }
    if m.avg_cpu_pct > p.max_cpu_pct {
        why.push(format!("Average CPU {:.0} % (limit {:.0} %).", m.avg_cpu_pct, p.max_cpu_pct));
    }
    if p.max_pages_in_per_s > 0.0 && m.avg_pages_in_per_s > p.max_pages_in_per_s {
        why.push(format!("Sustained paging: {:.0} pages in per second.", m.avg_pages_in_per_s));
    }
    if m.max_loop_lag_ms > MAX_LOOP_LAG_MS {
        why.push(format!("The manager fell behind by {} ms.", m.max_loop_lag_ms));
    }
    if m.gated_share > MAX_GATED_SHARE {
        why.push(format!("Resource pressure held launches for {:.0} % of the window.", m.gated_share * 100.0));
    }
    why
}

/// Folds samples into a measure (pure). `startup`: samples during launch + settle.
pub fn fold(startup: &[PressureSample], window: &[PressureSample], clients: u32, in_game: u32, lost: u32, launch_secs: f64) -> StageMeasure {
    let mut m = StageMeasure { clients, in_game, lost, launch_secs, samples: window.len() as u32, ..Default::default() };
    m.startup_min_available_mb = f64::MAX;
    for s in startup.iter().chain(window) {
        m.startup_peak_commit_pct = m.startup_peak_commit_pct.max(s.system.commit_pct());
        m.startup_min_available_mb = m.startup_min_available_mb.min(s.system.available_mb);
        m.startup_max_cpu_pct = m.startup_max_cpu_pct.max(s.system.cpu_pct.unwrap_or(0.0));
    }
    if m.startup_min_available_mb == f64::MAX {
        m.startup_min_available_mb = 0.0;
    }
    if window.is_empty() {
        return m;
    }
    let n = window.len() as f64;
    m.min_available_mb = f64::MAX;
    let mut gated = 0;
    for s in window {
        let cpu = s.system.cpu_pct.unwrap_or(0.0);
        let pages = s.system.pages_in_per_s.unwrap_or(0.0);
        m.avg_cpu_pct += cpu / n;
        m.max_cpu_pct = m.max_cpu_pct.max(cpu);
        m.min_available_mb = m.min_available_mb.min(s.system.available_mb);
        m.max_commit_pct = m.max_commit_pct.max(s.system.commit_pct());
        m.avg_pages_in_per_s += pages / n;
        m.max_pages_in_per_s = m.max_pages_in_per_s.max(pages);
        m.clients_working_set_mb += s.clients.working_set_mb / n;
        m.clients_private_bytes_mb += s.clients.private_bytes_mb / n;
        m.clients_cpu_pct += s.clients.cpu_pct / n;
        m.manager_private_working_set_mb += (s.manager.main.private_working_set_mb + s.manager.webview.private_working_set_mb) / n;
        m.manager_cpu_pct += (s.manager.main.cpu_pct.unwrap_or(0.0) + s.manager.webview.cpu_pct.unwrap_or(0.0)) / n;
        m.max_loop_lag_ms = m.max_loop_lag_ms.max(s.loop_lag_ms);
        gated += u32::from(s.gated);
    }
    m.gated_share = gated as f64 / n;
    m
}

struct Run {
    app: AppHandle,
    req: BenchRequest,
    stages: Vec<u32>,
    /// Instance ids this benchmark started, per stage.
    started: Vec<Vec<String>>,
}

impl Run {
    fn s(&self) -> tauri::State<'_, App> {
        self.app.state::<App>()
    }

    fn cancelled(&self) -> bool {
        self.s().bench.cancel.load(Ordering::SeqCst)
    }

    fn latest(&self) -> Option<PressureSample> {
        let s = self.s();
        let p = s.pressure.policy(&s);
        s.pressure.status(p).latest
    }

    /// Samples for `d` (stops early on cancel).
    async fn collect(&self, d: Duration) -> Vec<PressureSample> {
        let until = Instant::now() + d;
        let mut out: Vec<PressureSample> = Vec::new();
        while Instant::now() < until && !self.cancelled() {
            tokio::time::sleep(POLL).await;
            if let Some(x) = self.latest().filter(|x| out.last().is_none_or(|l| l.at_ms != x.at_ms)) {
                out.push(x);
            }
        }
        out
    }

    /// (in game, lost) among this benchmark's clients.
    fn states(&self) -> (u32, u32) {
        let ids: Vec<&String> = self.started.iter().flatten().collect();
        let (mut in_game, mut lost) = (0, 0);
        let list = self.s().tracker.list();
        for id in &ids {
            match list.iter().find(|i| &&i.id == id).map(|i| i.state) {
                Some(InstanceState::InGame) => in_game += 1,
                Some(InstanceState::Disconnected | InstanceState::Exited) | None => lost += 1,
                _ => {}
            }
        }
        (in_game, lost)
    }

    /// Launches the accounts `from..to` as one batch; returns its client ids and samples taken.
    async fn launch(&mut self, from: usize, to: usize) -> Result<(Vec<String>, Vec<PressureSample>, f64)> {
        let began = Instant::now();
        let batch = super::bulk::start(
            self.app.clone(),
            BulkRequest {
                account_ids: self.req.account_ids[from..to].to_vec(),
                target: self.req.target.clone(),
                delay_ms: self.req.delay_ms,
                same_server: self.req.same_server,
                favourite_id: None,
                fps_cap: None,
            },
        )?;
        let mut samples = Vec::new();
        loop {
            if self.cancelled() {
                let _ = self.s().bulk.cancel(&batch);
            }
            let done = self.s().bulk.current().is_none_or(|p| p.batch_id != batch || p.done);
            if done {
                break;
            }
            tokio::time::sleep(POLL).await;
            if let Some(x) = self.latest() {
                samples.push(x);
            }
        }
        let ids = self
            .s()
            .bulk
            .current()
            .filter(|p| p.batch_id == batch)
            .map(|p| p.items.iter().filter_map(|i| i.instance_id.clone()).collect::<Vec<String>>())
            .unwrap_or_default();
        Ok((ids, samples, began.elapsed().as_secs_f64()))
    }

    async fn stage(&mut self, n: u32, from: usize) -> Result<StageResult> {
        let (ids, mut startup, launch_secs) = self.launch(from, n as usize).await?;
        self.started.push(ids);
        startup.extend(self.collect(Duration::from_secs(self.req.settle_s as u64)).await);
        let window = self.collect(Duration::from_secs(self.req.measure_s as u64)).await;
        Ok(self.judge(n, &startup, &window, launch_secs))
    }

    fn judge(&self, n: u32, startup: &[PressureSample], window: &[PressureSample], launch_secs: f64) -> StageResult {
        let (in_game, lost) = self.states();
        let m = fold(startup, window, n, in_game, lost, launch_secs);
        let s = self.s();
        let reasons = verdict(&m, &s.pressure.policy(&s));
        StageResult { clients: n, healthy: reasons.is_empty(), reasons, measure: m }
    }

    /// Closes the clients of the last stage (this benchmark's own).
    async fn close_last_stage(&mut self) {
        let Some(ids) = self.started.pop() else { return };
        for id in ids {
            if let Err(e) = crate::commands::close_owned_instance(&self.s(), &id, false).await {
                log::warn!("bench: could not close client {id}: {e}");
            }
        }
    }

    async fn run(mut self) {
        let mut launched = 0usize;
        let mut highest = None;
        for &n in &self.stages.clone() {
            if self.cancelled() {
                break;
            }
            self.s().bench.set(|r| r.message = Some(format!("Stage {n}: launching…")));
            match self.stage(n, launched).await {
                Ok(r) => {
                    launched = n as usize;
                    let healthy = r.healthy;
                    log::info!("bench: stage {n} {}", if healthy { "healthy" } else { "unhealthy" });
                    self.s().bench.set(|rep| rep.stages.push(r));
                    if !healthy {
                        self.close_last_stage().await;
                        break;
                    }
                    highest = Some(n);
                    self.s().bench.set(|rep| rep.highest_stable = highest);
                }
                Err(e) => {
                    self.s().bench.set(|r| r.message = Some(format!("Stage {n} could not launch: {e}")));
                    break;
                }
            }
        }
        if let (Some(n), false, true) = (highest, self.cancelled(), self.req.soak_min > 0) {
            self.s().bench.set(|r| r.message = Some(format!("Soak: {n} clients for {} min…", self.req.soak_min)));
            let window = self.collect(Duration::from_secs(self.req.soak_min as u64 * 60)).await;
            let soak = self.judge(n, &[], &window, 0.0);
            self.s().bench.set(|r| r.soak = Some(soak));
        }
        let cancelled = self.cancelled();
        let file = self.save();
        self.s().bench.set(|r| {
            r.status = if cancelled { "cancelled".into() } else { "done".into() };
            r.file = file;
            if r.message.as_deref().is_some_and(|m| m.ends_with('…')) {
                r.message = None;
            }
        });
    }

    fn save(&self) -> Option<String> {
        let rep = self.s().bench.get()?;
        let dir = self.s().data_dir.join("benchmarks");
        let path = dir.join(format!("bench-{}.json", rep.started_at));
        let json = serde_json::to_vec_pretty(&rep).ok()?;
        std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, json)).inspect_err(|e| log::warn!("bench: report not saved: {e}")).ok()?;
        Some(path.display().to_string())
    }
}

#[tauri::command]
pub fn bench_start(app: AppHandle, s: State<'_, App>, req: BenchRequest) -> Result<BenchReport> {
    if !req.authorized {
        return Err(AppError::Invalid("Confirm that you authorize launching real Roblox clients on these accounts.".into()));
    }
    if s.bench.get().is_some_and(|r| r.status == "running") {
        return Err(AppError::Invalid("A benchmark is already running.".into()));
    }
    let stages = plan(&req.stages, req.account_ids.len()).map_err(AppError::Invalid)?;
    if !(2..=600).contains(&req.settle_s) || !(10..=3600).contains(&req.measure_s) || req.soak_min > 24 * 60 {
        return Err(AppError::Invalid("Settle 2-600 s, measure 10-3600 s, soak at most 1440 min.".into()));
    }
    let report = BenchReport {
        id: uuid::Uuid::new_v4().to_string(),
        started_at: crate::commands::now_ms(),
        stages_planned: stages.clone(),
        stages: Vec::new(),
        highest_stable: None,
        soak: None,
        status: "running".into(),
        message: None,
        file: None,
    };
    s.bench.cancel.store(false, Ordering::SeqCst);
    *s.bench.report.lock().unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
    log::info!("bench: started, stages {stages:?}");
    let run = Run { app: app.clone(), req, stages, started: Vec::new() };
    tauri::async_runtime::spawn(run.run());
    Ok(report)
}

#[tauri::command]
pub fn bench_status(s: State<'_, App>) -> Option<BenchReport> {
    s.bench.get()
}

/// Stops after the current step; running clients are left as they are.
#[tauri::command]
pub fn bench_cancel(s: State<'_, App>) {
    s.bench.cancel.store(true, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instances::pressure::{ClientsUsage, ManagerUsage, SystemReading};

    fn sample(avail: f64, cpu: f64, pages: f64, lag: u32, gated: bool) -> PressureSample {
        PressureSample {
            at_ms: 0,
            system: SystemReading { available_mb: avail, total_mb: 32_000.0, commit_used_mb: 10_000.0, commit_limit_mb: 40_000.0, cpu_pct: Some(cpu), pages_in_per_s: Some(pages) },
            manager: ManagerUsage::default(),
            clients: ClientsUsage::default(),
            loop_lag_ms: lag,
            gated,
        }
    }

    #[test]
    fn plan_caps_at_the_accounts_and_checks_order() {
        assert_eq!(plan(&[], 9).unwrap(), vec![1, 2, 4, 8]);
        assert_eq!(plan(&[], 25).unwrap(), DEFAULT_STAGES.to_vec());
        assert!(plan(&[2, 2], 5).is_err());
        assert!(plan(&[0, 1], 5).is_err());
        assert!(plan(&[3], 2).is_err());
    }

    #[test]
    fn a_healthy_stage_passes() {
        let w: Vec<_> = (0..5).map(|_| sample(20_000.0, 40.0, 10.0, 20, false)).collect();
        let m = fold(&[], &w, 4, 4, 0, 30.0);
        assert!(verdict(&m, &PressurePolicy::default()).is_empty(), "{:?}", verdict(&m, &PressurePolicy::default()));
    }

    #[test]
    fn each_unhealthy_signal_stops_escalation() {
        let p = PressurePolicy::default();
        let ok = || sample(20_000.0, 40.0, 10.0, 20, false);
        let w = |s: PressureSample| vec![ok(), s, ok()];
        let check = |m: StageMeasure, word: &str| {
            let v = verdict(&m, &p);
            assert!(v.iter().any(|r| r.contains(word)), "{word}: {v:?}");
        };
        check(fold(&[], &w(ok()), 4, 3, 0, 1.0), "not in a game");
        check(fold(&[], &w(ok()), 4, 4, 1, 1.0), "disconnected");
        check(fold(&[], &w(sample(1000.0, 40.0, 10.0, 20, false)), 4, 4, 0, 1.0), "Available memory");
        check(fold(&[], &vec![sample(20_000.0, 99.0, 10.0, 20, false); 3], 4, 4, 0, 1.0), "Average CPU");
        check(fold(&[], &vec![sample(20_000.0, 40.0, 9000.0, 20, false); 3], 4, 4, 0, 1.0), "paging");
        check(fold(&[], &w(sample(20_000.0, 40.0, 10.0, 5000, false)), 4, 4, 0, 1.0), "fell behind");
        check(fold(&[], &vec![sample(20_000.0, 40.0, 10.0, 20, true); 3], 4, 4, 0, 1.0), "held launches");
        check(fold(&[], &[], 4, 4, 0, 1.0), "No measurements");
    }

    #[test]
    fn startup_peaks_include_the_launch() {
        let startup = vec![sample(5000.0, 95.0, 10.0, 20, false)];
        let window = vec![sample(20_000.0, 30.0, 10.0, 20, false)];
        let m = fold(&startup, &window, 1, 1, 0, 1.0);
        assert_eq!((m.startup_min_available_mb, m.startup_max_cpu_pct), (5000.0, 95.0));
        assert_eq!((m.min_available_mb, m.max_cpu_pct), (20_000.0, 30.0));
    }
}

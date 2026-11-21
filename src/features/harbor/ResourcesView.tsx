// Harbor › Performance: what the PC, AltHarbor (with WebView2) and the Roblox clients use, kept apart;
// the memory reserve that pauses launches; the optional CPU limit and trimming; and the staged
// benchmark's results. Nothing is estimated before it is measured. The classic Performance page
// (presets, fine-tuning) stays one click away.
import "./pages.css";
import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { api, asError, type Instance, type PressureStatus, type ProcessGroup } from "../../api";
import { useSetSettings, useSettings } from "../../data";
import { t } from "../../i18n";
import { requestNavigation } from "../../app/navigation";
import { Button } from "../../ui/Button";
import { NumberField, OffOrNumberField, Switch } from "../../ui/controls";
import { RANGES } from "../../ui/ranges";
import { toastError } from "../../ui/Toast";
import { isLive } from "../launch/Running";
import { mb, NONE, one, pct } from "../monitor/format";

const STATUS_KEY = ["resources-status"];
/** The benchmark's stages (`bench::DEFAULT_STAGES`), shown before anything is measured. */
const STAGES = [1, 2, 4, 8, 12, 16, 20];
const gb = (mbs: number) => t("monitor.gb", { n: one(mbs / 1024) });
const sum = (a: ProcessGroup, b: ProcessGroup) => ({
  cpu: a.cpuPct === null || b.cpuPct === null ? null : a.cpuPct + b.cpuPct,
  ws: a.privateWorkingSetMb + b.privateWorkingSetMb,
  bytes: a.privateBytesMb + b.privateBytesMb,
});

export function ResourcesView({ instances, onPresets }: { instances: Instance[]; onPresets: () => void }) {
  const status = useQuery({ queryKey: STATUS_KEY, queryFn: api.resourcesStatus, refetchInterval: 2000 });
  const l = status.data?.latest;
  const s = l?.system;
  const own = l && sum(l.manager.main, l.manager.webview);

  return (
    <main className="@container scroll flex-1 min-w-0 page hb-page">
      <header className="hb-head">
        <div>
          <h1 className="page-title">{t("app.nav.performance")}</h1>
          <p className="page-sub">{t("harbor.perf.sub")}</p>
        </div>
        <Button size="md" icon="sliders" onClick={onPresets}>{t("harbor.nav.presets")}</Button>
      </header>

      {status.isError && !l && <p className="hb-alert" role="alert">{t("harbor.status.unavailable")}: {asError(status.error).message}</p>}

      <dl className="hb-stats" aria-busy={!l}>
        <div className="hb-panel hb-stat">
          <dt>CPU</dt>
          <dd>{s ? pct(s.cpuPct) : NONE}</dd>
          <small>{t("harbor.perf.cpuNote")}</small>
        </div>
        <div className="hb-panel hb-stat">
          <dt>{t("harbor.perf.available")}</dt>
          <dd>{s ? gb(s.availableMb) : NONE}</dd>
          <small>{s ? t("harbor.perf.ofPhysical", { total: gb(s.totalMb) }) : t("harbor.status.reading")}</small>
        </div>
        <div className="hb-panel hb-stat">
          <dt>{t("harbor.perf.committed")}</dt>
          <dd>{s ? gb(s.commitUsedMb) : NONE}</dd>
          <small>{t("harbor.perf.committedNote")}</small>
        </div>
        <div className="hb-panel hb-stat">
          <dt>{t("harbor.perf.commitLimit")}</dt>
          <dd>{s ? gb(s.commitLimitMb) : NONE}</dd>
          <small>{t("harbor.perf.commitLimitNote")}</small>
        </div>
      </dl>

      <section className="hb-panel hb-panel-pad" aria-labelledby="hb-groups">
        <h2 id="hb-groups" className="hb-h2">{t("harbor.perf.groups")}</h2>
        <div className="hb-panel hb-scroll-x">
          <table className="hb-table">
            <thead>
              <tr>
                <th scope="col">{t("harbor.perf.group")}</th>
                <th scope="col" className="hb-num">CPU</th>
                <th scope="col" className="hb-num">{t("harbor.perf.privateWs")}</th>
                <th scope="col" className="hb-num">{t("harbor.perf.privateBytes")}</th>
              </tr>
            </thead>
            <tbody>
              <tr>
                <th scope="row">{t("harbor.perf.altharbor")}</th>
                <td className="hb-num">{own ? pct(own.cpu) : NONE}</td>
                <td className="hb-num">{own ? mb(own.ws) : NONE}</td>
                <td className="hb-num">{own ? mb(own.bytes) : NONE}</td>
              </tr>
              <tr>
                <th scope="row">{t("harbor.perf.roblox", { count: l?.clients.clients ?? instances.filter(isLive).length })}</th>
                <td className="hb-num">{l ? pct(l.clients.cpuPct) : NONE}</td>
                <td className="hb-num">{l ? mb(l.clients.privateWorkingSetMb) : NONE}</td>
                <td className="hb-num">{l ? mb(l.clients.privateBytesMb) : NONE}</td>
              </tr>
            </tbody>
          </table>
        </div>
        <p className="hb-faint mt-2">
          {t("harbor.perf.groupsNote")}{" "}
          <button type="button" className="hb-link" onClick={() => requestNavigation("monitor")}>{t("harbor.perf.gpuOnMonitor")}</button>
        </p>
      </section>

      <div className="hb-two">
        {status.data ? <Safeguards data={status.data} /> : <section className="hb-panel hb-panel-pad hb-muted">{t("harbor.status.reading")}</section>}
        <Optional />
      </div>

      <Bench />
    </main>
  );
}

/** The memory reserve: launches wait while less RAM than this is available (the launch gate). */
function Safeguards({ data }: { data: PressureStatus }) {
  const qc = useQueryClient();
  const [saving, setSaving] = useState(false);
  const save = (gbs: number) => {
    setSaving(true);
    api
      .resourcesPolicySet({ ...data.policy, minAvailableMb: Math.round(gbs * 1024) })
      .then((s) => qc.setQueryData(STATUS_KEY, s), toastError)
      .finally(() => setSaving(false));
  };
  return (
    <section className="hb-panel hb-panel-pad" aria-labelledby="hb-safe" aria-busy={saving}>
      <h2 id="hb-safe" className="hb-h2" tabIndex={-1}>{t("harbor.perf.safeguards")}</h2>
      <div className="hb-setting">
        <div>
          <b id="hb-reserve">{t("harbor.perf.reserve")}</b>
          <span className="hb-muted" id="hb-reserve-hint">{t("harbor.perf.reserveHint")}</span>
        </div>
        <div className="hb-setting-ctl">
          <NumberField
            name={t("harbor.perf.reserve")}
            unit="GB"
            short="GB"
            min={0.5}
            max={64}
            step={0.5}
            value={Math.round((data.policy.minAvailableMb / 1024) * 2) / 2}
            onCommit={save}
            describedBy="hb-reserve-hint"
          />
        </div>
      </div>
      <div className="hb-setting">
        <div>
          <b>{t("harbor.perf.simultaneous")}</b>
          <span className="hb-muted">{t("harbor.perf.simultaneousHint")}</span>
        </div>
        <div className="hb-setting-ctl"><b className="tabular-nums">1</b></div>
      </div>
      <p className="hb-faint">
        {t("harbor.perf.moreLimits")}{" "}
        <button type="button" className="hb-link" onClick={() => requestNavigation("lab")}>{t("app.nav.lab")}</button>
      </p>
    </section>
  );
}

/** Off by default; each says what it costs. */
function Optional() {
  const s = useSettings().data;
  const set = useSetSettings();
  if (!s) return <section className="hb-panel hb-panel-pad hb-muted">{t("harbor.status.reading")}</section>;
  return (
    <section className="hb-panel hb-panel-pad" aria-labelledby="hb-optional">
      <h2 id="hb-optional" className="hb-h2">{t("harbor.perf.optional")}</h2>
      <div className="hb-setting">
        <div>
          <b>{t("settings.fairCap")}</b>
          <span className="hb-muted" id="hb-fair-hint">{t("performance.fairCapShort")} {t("harbor.perf.slowsGameplay")}</span>
        </div>
        <div className="hb-setting-ctl">
          <Switch checked={s.fairCap} label={t("settings.fairCap")} describedBy="hb-fair-hint" onChange={(v) => set.mutate({ fairCap: v })} />
        </div>
      </div>
      <div className="hb-setting">
        <div>
          <b>{t("settings.memThrottle")}</b>
          <span className="hb-muted" id="hb-throttle-hint">{t("performance.memThrottleShort")} {t("settings.noMemoryFreed")}</span>
        </div>
        <div className="hb-setting-ctl">
          <OffOrNumberField
            label={t("settings.memThrottle")}
            value={s.memThrottle.mb}
            range={RANGES.memThrottleMb}
            unit="MB"
            short="MB"
            describedBy="hb-throttle-hint"
            onCommit={(n) => set.mutate({ memThrottle: { ...s.memThrottle, mb: n } })}
          />
        </div>
      </div>
      <div className="hb-setting">
        <div>
          <b>{t("settings.trim")}</b>
          <span className="hb-muted" id="hb-trim-hint">{t("performance.trimShort")} {t("settings.commitStays")}</span>
        </div>
        <div className="hb-setting-ctl">
          <OffOrNumberField
            label={t("settings.trim")}
            value={s.trimEveryMin}
            range={RANGES.trimMin}
            unit={t("settings.unit.minutes")}
            short={t("settings.unit.min")}
            describedBy="hb-trim-hint"
            onCommit={(n) => set.mutate({ trimEveryMin: n })}
          />
        </div>
      </div>
    </section>
  );
}

/** The staged benchmark's last report. Starting one needs real clients, accounts and the user's
 * explicit go-ahead, which Lab asks for; this only shows what was measured and can stop a run. */
function Bench() {
  const report = useQuery({ queryKey: ["bench-status"], queryFn: api.benchStatus, refetchInterval: 3000 }).data;
  const running = report?.status === "running";
  const result = new Map(report?.stages.map((r) => [r.clients, r.healthy]));
  const stages = report?.stagesPlanned.length ? report.stagesPlanned : STAGES;
  return (
    <section className="hb-panel hb-panel-pad" aria-labelledby="hb-bench">
      <div className="flex items-start justify-between gap-3">
        <div>
          <h2 id="hb-bench" className="hb-h2 mb-1">{t("harbor.perf.bench")}</h2>
          <p className="hb-muted">{t("harbor.perf.benchSub")}</p>
        </div>
        <span className="hb-count px-3" role="status">
          {running ? t("harbor.perf.benchRunning") : report ? t(report.status === "done" ? "harbor.perf.benchDone" : report.status === "failed" ? "harbor.perf.benchFailed" : "harbor.perf.benchCancelled") : t("harbor.perf.benchNotStarted")}
        </span>
      </div>
      <ul className="hb-stages my-3" aria-label={t("harbor.perf.stages")}>
        {stages.map((n) => {
          const healthy = result.get(n);
          return (
            <li key={n} data-state={healthy === undefined ? undefined : healthy ? "ok" : "bad"}>
              {t("harbor.perf.stage", { count: n })}
              {healthy !== undefined && <span className="sr-only"> · {healthy ? t("harbor.perf.healthy") : t("harbor.perf.unhealthy")}</span>}
            </li>
          );
        })}
      </ul>
      <p>
        {report?.highestStable
          ? t("harbor.perf.highest", { count: report.highestStable })
          : t("harbor.perf.unmeasured", { count: stages[stages.length - 1] })}
        {report?.message && <span className="hb-muted"> · {report.message}</span>}
      </p>
      <div className="hb-foot mt-3">
        <span className="hb-muted">{t("harbor.perf.benchNeeds")}</span>
        <div className="hb-actions">
          {running && <Button size="md" variant="danger" onClick={() => api.benchCancel().catch(toastError)}>{t("harbor.perf.stop")}</Button>}
          <Button size="md" variant="primary" disabled={running} onClick={() => requestNavigation("lab")}>{t("harbor.perf.setUp")}</Button>
        </div>
      </div>
    </section>
  );
}

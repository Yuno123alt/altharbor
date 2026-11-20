// Harbor › Sessions: the running clients with Focus, Stop rejoin and Close; the launch queue on show;
// why launches are paused; and the activity log. What the backend can't do is not offered: a running
// client can't be reconnected, and launches start one at a time.
import "./pages.css";
import { useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { api, type AccountSummary, type Instance } from "../../api";
import { qk, useInstances, useMetrics } from "../../data";
import { fmtDate, t, type Key } from "../../i18n";
import { requestNavigation } from "../../app/navigation";
import { Button } from "../../ui/Button";
import { Icon } from "../../ui/Icon";
import { StatusPill } from "../../ui/Status";
import { useStored } from "../../ui/stored";
import { toastError } from "../../ui/Toast";
import { accountName, Avatar } from "../accounts/shared";
import { LoadError } from "../dashboard/DashboardView";
import { useThumbnail } from "../dashboard/useThumbnail";
import { useLaunchActivity, type LaunchRow } from "../launch/launchQueue";
import { isRunning, STATE_TONE, STATES, useNow } from "../launch/Running";
import { mb, NONE, pct } from "../monitor/format";
import { clearActivity, logActivity, useActivity, type Activity } from "./activity";
import { countShown, sessionsState } from "./sessionsState";

const two = (n: number) => String(n).padStart(2, "0");
/** 01:02:03, as a stopwatch reads in every language. */
const clock = (ms: number) => {
  const s = Math.max(0, Math.floor(ms / 1000));
  return `${two(Math.floor(s / 3600))}:${two(Math.floor(s / 60) % 60)}:${two(s % 60)}`;
};
const nameOf = (accounts: AccountSummary[], id: number | undefined) => {
  const a = id === undefined ? undefined : accounts.find((x) => x.id === id);
  return a ? accountName(a) : t("dashboard.account", { id: id ?? 0 });
};

const QUEUE_NOTE: Record<"queued" | "ticket" | "starting" | "joining", Key> = {
  queued: "launch.batch.queued",
  ticket: "launch.batch.ticket",
  starting: "launch.batch.starting",
  joining: "launch.batch.joining",
};
const waiting = (r: LaunchRow): r is LaunchRow & { stage: { kind: keyof typeof QUEUE_NOTE } } => r.stage.kind in QUEUE_NOTE;

export function SessionsView({ accounts }: { accounts: AccountSummary[] }) {
  const status = useQuery({ queryKey: ["resources-status"], queryFn: api.resourcesStatus, refetchInterval: 2000 });
  const gate = status.data?.gate ?? null;
  const [previews, setPreviews] = useStored("altharbor.sessions.previews", (s) => s === "on", (on) => (on ? "on" : "off"));
  // The client list itself, not an empty stand-in: loading and a failed read aren't "no clients".
  const instances = useInstances();
  const running = (instances.data ?? []).filter(isRunning);
  const state = sessionsState({ hasData: !!instances.data, isError: instances.isError, running: running.length });
  const count = countShown(state, running.length);
  const retry = () => void instances.refetch();

  return (
    <main className="@container scroll flex-1 min-w-0 page hb-page">
      <header className="hb-head">
        <div>
          <h1 className="page-title">{t("harbor.nav.sessions")}</h1>
          <p className="page-sub">{t("harbor.sessions.sub")}</p>
        </div>
        <Button size="md" icon="window" pressed={previews} onClick={() => setPreviews(!previews)}>
          {previews ? t("harbor.sessions.previewsOff") : t("harbor.sessions.previewsOn")}
        </Button>
      </header>

      {gate && (
        <div className="hb-banner" role="status">
          <Icon name="alert" size={18} />
          <div className="min-w-0">
            <b>{t("harbor.status.paused", { reason: gate })}</b>
            <p className="hb-muted">
              {t("harbor.sessions.pausedHint")}{" "}
              <button type="button" className="hb-link" onClick={() => requestNavigation("resources")}>
                {t("harbor.sessions.openPerformance")}
              </button>
            </p>
          </div>
        </div>
      )}

      <div className="hb-sessions">
        <section aria-labelledby="hb-running">
          <h2 id="hb-running" className="hb-h2">
            {t("harbor.sessions.running")} {count !== null && <span className="hb-count">{count}</span>}
          </h2>
          {state === "failed" && <LoadError error={instances.error} busy={instances.isFetching} onRetry={retry} />}
          {/* A refresh failed: the last list stays, said to be out of date, its actions off until a read works. */}
          {state === "stale" && (
            <div role="alert" className="notice" data-tone="attention">
              <p className="alert flex-[1_1_240px] min-w-0">{t("harbor.sessions.stale")}</p>
              <Button size="md" icon="refresh" busy={instances.isFetching} onClick={retry}>
                {t("common.tryAgain")}
              </Button>
            </div>
          )}
          {state !== "failed" && (
            <div className="hb-panel hb-scroll-x" aria-busy={state === "loading" || undefined}>
              {state === "loading" ? (
                <p className="hb-empty" role="status">{t("harbor.sessions.loading")}</p>
              ) : running.length ? (
                <Clients accounts={accounts} list={running} previews={previews} stale={state === "stale"} />
              ) : (
                <p className="hb-empty">
                  {state === "stale" ? t("harbor.sessions.staleNone") : t("harbor.sessions.noneRunning")}{" "}
                  <button type="button" className="hb-link" onClick={() => requestNavigation("launch")}>{t("harbor.sessions.openPlay")}</button>
                </p>
              )}
            </div>
          )}
        </section>
        <Queue gate={gate} />
      </div>

      <Log accounts={accounts} />
    </main>
  );
}

/** `stale`: the last list read, not current. Its uptime, usage and actions are off: the clients' state is unknown. */
function Clients({ accounts, list, previews, stale }: { accounts: AccountSummary[]; list: Instance[]; previews: boolean; stale: boolean }) {
  const metrics = useMetrics().data;
  const now = useNow(1000);
  const [closing, setClosing] = useState<Set<string>>(new Set());
  const name = (i: Instance) => nameOf(accounts, i.accountId);

  const close = (i: Instance) => {
    setClosing((s) => new Set(s).add(i.id));
    logActivity({ kind: "closeAsked", accountId: i.accountId });
    api.instanceClose(i.id, false).catch((e) => {
      setClosing((s) => {
        const next = new Set(s);
        next.delete(i.id);
        return next;
      });
      toastError(e);
    });
  };

  return (
    <table className="hb-table">
      <thead>
        <tr>
          {previews && <th scope="col"><span className="sr-only">{t("harbor.sessions.preview")}</span></th>}
          <th scope="col">{t("harbor.sessions.account")}</th>
          <th scope="col">{t("harbor.sessions.game")}</th>
          <th scope="col">{t("harbor.sessions.status")}</th>
          <th scope="col" className="hb-num">{t("harbor.sessions.uptime")}</th>
          <th scope="col" className="hb-num">CPU</th>
          <th scope="col" className="hb-num">{t("home.memory")}</th>
          <th scope="col">{t("harbor.sessions.actions")}</th>
        </tr>
      </thead>
      <tbody>
        {list.map((i) => {
          const a = accounts.find((x) => x.id === i.accountId);
          const m = stale ? undefined : metrics?.find((x) => x.instanceId === i.id);
          const [label] = STATES[i.state];
          const shut = closing.has(i.id);
          return (
            <tr key={i.id}>
              {previews && <td><Preview id={i.id} name={name(i)} /></td>}
              <th scope="row">
                <span className="hb-who">
                  {a && <Avatar account={a} size={28} />}
                  <span className="truncate">{name(i)}</span>
                </span>
              </th>
              <td><Game placeId={i.placeId} /></td>
              <td>
                <StatusPill
                  tone={i.relaunching ? "info" : STATE_TONE[i.state]}
                  label={i.relaunching ? t("launch.state.rejoining") : label}
                  detail={i.relaunching ? i.relaunchProblem : undefined}
                />
              </td>
              <td className="hb-num">{stale ? NONE : clock(now - i.startedAt)}</td>
              <td className="hb-num">{m ? pct(m.cpuPct) : NONE}</td>
              <td className="hb-num">{m ? mb(m.memoryMb) : NONE}</td>
              <td>
                <span className="hb-links">
                  <button
                    type="button"
                    className="hb-link"
                    disabled={stale}
                    aria-label={`${t("harbor.sessions.focus")}: ${name(i)}`}
                    onClick={() => {
                      logActivity({ kind: "focused", accountId: i.accountId });
                      api.instanceShow(i.id, "focus").catch(toastError);
                    }}
                  >
                    {t("harbor.sessions.focus")}
                  </button>
                  {i.relaunching && (
                    <button
                      type="button"
                      className="hb-link"
                      disabled={stale}
                      aria-label={`${t("harbor.sessions.stopRejoin")}: ${name(i)}`}
                      onClick={() => {
                        logActivity({ kind: "rejoinStopped", accountId: i.accountId });
                        api.instanceStopRelaunch(i.id).catch(toastError);
                      }}
                    >
                      {t("harbor.sessions.stopRejoin")}
                    </button>
                  )}
                  <button type="button" className="hb-link" data-tone="danger" disabled={shut || stale} aria-label={`${t("common.close")}: ${name(i)}`} onClick={() => close(i)}>
                    {shut ? t("harbor.sessions.closing") : t("common.close")}
                  </button>
                </span>
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

function Game({ placeId }: { placeId: number | null }) {
  const g = useQuery({ queryKey: qk.game(placeId), queryFn: () => api.gameInfo(placeId!), enabled: placeId !== null }).data;
  return <span className="truncate inline-block max-w-[180px] align-middle">{placeId === null ? t("dashboard.noGameYet") : g?.name ?? t("dashboard.place", { id: placeId })}</span>;
}

/** A small live picture, only while previews are on (they cost CPU: one capture a second per client). */
function Preview({ id, name }: { id: string; name: string }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const { painted } = useThumbnail(id, canvas, 5);
  return <canvas ref={canvas} className="hb-preview" role="img" aria-label={painted ? t("harbor.sessions.previewOf", { name }) : t("harbor.sessions.noPreview")} />;
}

function Queue({ gate }: { gate: string | null }) {
  const a = useLaunchActivity();
  const rows = a?.rows.filter(waiting) ?? [];
  // Failures stay in sight here after Play, with Roblox's reason, until the launch is dismissed.
  const failed = a?.rows.filter((r) => r.stage.kind === "failed") ?? [];
  const live = !!a && !a.done && rows.length > 0;
  return (
    <section aria-labelledby="hb-queue">
      <h2 id="hb-queue" className="hb-h2">
        {t("harbor.sessions.queue")} <span className="hb-count">{rows.length}</span>
      </h2>
      <div className="hb-panel">
        <div className="hb-queue-head">
          <span>{gate && live ? t("harbor.sessions.queuePaused") : t("harbor.sessions.oneAtATime")}</span>
          {live && (
            <button type="button" className="hb-link" disabled={a.cancelling} onClick={a.cancel}>
              {a.cancelling ? t("launch.batch.cancelling") : t("harbor.sessions.cancelBatch")}
            </button>
          )}
        </div>
        {/* Why the batch waits (its note): the paused-for-resources reason among them. */}
        {a?.note && !a.done && <p className="hb-queue-note" role="status">{a.note}</p>}
        {rows.length || failed.length ? (
          <ol className="hb-queue-list">
            {rows.map((r) => (
              <li key={r.accountId}>
                {r.account && <Avatar account={r.account} size={28} />}
                <span className="min-w-0">
                  <b className="block truncate">{r.account ? accountName(r.account) : t("dashboard.account", { id: r.accountId })}</b>
                  <span className="hb-muted">{t(QUEUE_NOTE[r.stage.kind])}</span>
                </span>
              </li>
            ))}
            {failed.map((r) => (
              <li key={r.accountId} data-stage="failed">
                {r.account && <Avatar account={r.account} size={28} />}
                <span className="min-w-0">
                  <b className="block truncate">{r.account ? accountName(r.account) : t("dashboard.account", { id: r.accountId })}</b>
                  <span className="hb-failed">{r.stage.kind === "failed" && t("launch.batch.failedNote", { message: r.stage.message })}</span>
                </span>
              </li>
            ))}
          </ol>
        ) : (
          <p className="hb-empty">{t("harbor.sessions.queueEmpty")}</p>
        )}
      </div>
    </section>
  );
}

const ACTIVITY: Record<Activity["kind"], Key> = {
  started: "harbor.activity.started",
  joined: "harbor.activity.joined",
  disconnected: "harbor.activity.disconnected",
  ended: "harbor.activity.ended",
  rejoinScheduled: "harbor.activity.rejoinScheduled",
  paused: "harbor.activity.paused",
  resumed: "harbor.activity.resumed",
  batchStarted: "harbor.activity.batchStarted",
  batchStopped: "harbor.activity.batchStopped",
  batchDone: "harbor.activity.batchDone",
  focused: "harbor.activity.focused",
  closeAsked: "harbor.activity.closeAsked",
  rejoinStopped: "harbor.activity.rejoinStopped",
};

function Log({ accounts }: { accounts: AccountSummary[] }) {
  const log = useActivity();
  return (
    <section className="hb-panel hb-panel-pad" aria-labelledby="hb-log">
      <div className="flex items-center justify-between gap-3">
        <h2 id="hb-log" className="hb-h2">{t("harbor.sessions.activity")}</h2>
        {log.length > 0 && <button type="button" className="hb-link" onClick={clearActivity}>{t("harbor.sessions.clearLog")}</button>}
      </div>
      {log.length ? (
        <ol className="hb-log" aria-live="polite">
          {log.map((e) => (
            <li key={e.n}>
              <time dateTime={new Date(e.at).toISOString()}>{fmtDate(e.at, { hour: "2-digit", minute: "2-digit", second: "2-digit" })}</time>
              {/* Non-breaking: plain spaces at the edges of an sr-only span are trimmed from the accessible name. */}
              <span className="sr-only">{"\u00a0·\u00a0"}</span>
              <span>
                {t(ACTIVITY[e.kind], { name: nameOf(accounts, e.accountId), count: e.count ?? 0 })}
                {e.detail && <span className="text-fg-2"> · {e.detail}</span>}
              </span>
            </li>
          ))}
        </ol>
      ) : (
        <p className="hb-muted">{t("harbor.sessions.activityEmpty")}</p>
      )}
    </section>
  );
}

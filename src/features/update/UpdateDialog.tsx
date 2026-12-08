import { useEffect, useState, useSyncExternalStore } from "react";
import { useQuery, type QueryClient } from "@tanstack/react-query";
import { api, type UpdateNotes, type UpdateState } from "../../api";
import { decideOffer } from "./offer";
import { readLater } from "./later";
import { hideUpdate } from "../settings/UpdateBanner";
import { qk, useSettings } from "../../data";
import { fmtNum, t } from "../../i18n";
import { Button } from "../../ui/Button";
import { Dialog, DialogSteps } from "../../ui/Dialog";
import { Icon, type IconName } from "../../ui/Icon";
import { signal } from "../../ui/signal";
import { toastError } from "../../ui/Toast";
import { Step } from "../accounts/AddAccountDialog";
import { jumpTo } from "../settings/jumpTo";
import { CHANGE_KINDS, type ChangeKind } from "../whatsnew/notes";
import "../whatsnew/whatsnew.css";
import "./update.css";

const INSTALLED = import.meta.env.APP_VERSION;
const KIND_ICON: Record<ChangeKind, IconName> = { added: "plus", improved: "sparkle", fixed: "tools", removed: "minus" };
/** The states the dialog shows; the rest (checking, up to date, no token) live in Settings. */
const SHOWN = new Set<UpdateState["state"]>(["available", "downloading", "ready", "installing", "failed"]);

// Dev only (?update=…): the mock starts in that state with the dialog open, for review.
let wanted = import.meta.env.DEV && new URLSearchParams(location.search).has("update");
const { subscribe, notify } = signal();
/** Opens the update dialog (from the island, the status bar or Settings). */
export function openUpdate() {
  wanted = true;
  notify();
}
const closeUpdate = () => {
  wanted = false;
  notify();
};

export function useUpdateState() {
  return useQuery({ queryKey: qk.updateState, queryFn: api.selfUpdateState }).data;
}

/** Versions AltHarbor has offered by itself since it started: one offer each, whichever check found it. */
const offered = new Set<string>();
/** Another dialog is showing (What's New, a confirmation…) or you're typing in a field: the offer
 * waits rather than take the screen or the keyboard from you. */
const otherDialogOpen = () =>
  !!document.querySelector("dialog[open]:not(.update-dialog)") || !!document.activeElement?.matches("input:not([type=checkbox]):not([type=radio]), textarea, select, [contenteditable=true]");

/** Closing an offered version (Later, Escape, ×) keeps AltHarbor from offering it by itself for 24 hours. */
function dismiss(st: UpdateState | undefined) {
  if (st?.state === "available") hideUpdate(st.version);
  closeUpdate();
}

/**
 * Offers a newer verified release that AltHarbor's own checks found (start-up, then every 6 hours, while
 * automatic checks are on) in the update dialog, once `ready` (the shell is up: unlocked, splash gone).
 * Never over another dialog, never twice for one version, not within 24 hours of Later. Offering only
 * opens the dialog: downloading and installing still wait for a click.
 */
export function useUpdateOffers(ready: boolean) {
  const st = useUpdateState();
  const version = st?.state === "available" ? st.version : null;
  useEffect(() => {
    if (!ready || !version) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const attempt = () => {
      const d = decideOffer({ version, source: "auto", now: Date.now(), later: readLater(), offered, dialogOpen: wanted, blocked: otherDialogOpen() });
      if (d === "open") {
        offered.add(version);
        openUpdate();
      } else if (d === "wait") timer = setTimeout(attempt, 1000);
      else if (wanted) offered.add(version);
    };
    attempt();
    return () => clearTimeout(timer);
  }, [ready, version]);
}

/**
 * Check now: asks the release channel and, when a newer verified release is there, opens the update
 * dialog at once (whatever Later said). Resolves to the version found, or null when up to date. A
 * check AltHarbor was already running answers it instead of a second request.
 */
export async function checkNow(qc: QueryClient): Promise<string | null> {
  let found: string | null;
  try {
    found = (await api.selfUpdateCheck()).available ?? null;
  } catch (e) {
    if (qc.getQueryData<UpdateState>(qk.updateState)?.state !== "checking") throw e;
    const st = await settled(qc);
    if (st.state === "failed") throw new Error(st.why);
    found = st.state === "available" || st.state === "ready" ? st.version : null;
  }
  if (found) {
    offered.add(found);
    openUpdate();
  }
  return found;
}

/** The update state once the running check has finished (at most a minute). */
function settled(qc: QueryClient): Promise<UpdateState> {
  return new Promise((resolve, reject) => {
    const started = Date.now();
    const poll = () => {
      const st = qc.getQueryData<UpdateState>(qk.updateState);
      if (st && st.state !== "checking") resolve(st);
      else if (Date.now() - started > 60_000) reject(new Error(t("update.checkTimedOut")));
      else setTimeout(poll, 250);
    };
    poll();
  });
}

const mb = (bytes: number) => fmtNum(bytes / 1e6, { minimumFractionDigits: 1, maximumFractionDigits: 1 });

function Versions({ available }: { available: string }) {
  return (
    <p className="update-versions">
      <span className="update-pill">{t("update.installed", { version: INSTALLED })}</span>
      <Icon name="chevron" size={16} className="update-arrow" />
      <span className="update-pill" data-new>{t("update.availableVersion", { version: available })}</span>
    </p>
  );
}

function Notes({ notes }: { notes: UpdateNotes }) {
  const empty = CHANGE_KINDS.every((kind) => notes[kind].length === 0);
  return (
    <section aria-labelledby="update-changing" className="update-notes">
      <h3 id="update-changing">{t("update.changing")}</h3>
      {/* Said, never made up: a release may carry no notes. */}
      {empty && <p className="update-quiet">{t("update.noNotes")}</p>}
      <div className="whatsnew-body" hidden={empty}>
        {CHANGE_KINDS.map(
          (kind) =>
            notes[kind].length > 0 && (
              <div key={kind} className="whatsnew-group" data-kind={kind}>
                <Icon name={KIND_ICON[kind]} size={18} />
                <div className="min-w-0">
                  <h4>{t(`whatsNew.kind.${kind}`)}</h4>
                  <ul className="whatsnew-list">
                    {notes[kind].map((n) => (
                      <li key={n}>{n}</li>
                    ))}
                  </ul>
                </div>
              </div>
            ),
        )}
      </div>
    </section>
  );
}

/** Runs an update action; its error is shown, and the state events carry the rest. */
function useAction() {
  const [busy, setBusy] = useState(false);
  const run = async (f: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await f();
    } catch (e) {
      toastError(e);
    } finally {
      setBusy(false);
    }
  };
  return { busy, run };
}

/** AltHarbor's own update: what's new, the download, the wait for Roblox and Install and restart.
 * Nothing downloads or installs without a click here; closing it never cancels a download. */
export function UpdateDialog() {
  const st = useUpdateState();
  const open = useSyncExternalStore(subscribe, () => wanted);
  const act = useAction();
  const settings = useSettings().data;
  const auto = !!settings?.selfUpdate && !!settings.autoInstall;
  const shown = open && !!st && SHOWN.has(st.state);
  const title =
    st?.state === "downloading"
      ? t("update.downloading.title")
      : st?.state === "ready"
        ? t(auto ? "update.ready.autoTitle" : "update.ready.title")
        : st?.state === "installing"
          ? t("update.installing.title")
          : st?.state === "failed"
            ? t("update.failed.title")
            : t("update.available.title");
  return (
    <Dialog open={shown} onClose={() => dismiss(st)} title={title} kicker={t("update.kicker")} className="update-dialog" width={600}>
      <DialogSteps step={st?.state ?? ""}>{st && <Body st={st} act={act} auto={auto} />}</DialogSteps>
    </Dialog>
  );
}

function Body({ st, act, auto }: { st: UpdateState; act: ReturnType<typeof useAction>; auto: boolean }) {
  switch (st.state) {
    case "available":
      return (
        <Step className="gap-4">
          <p className="update-lead">{t("update.available.lead")}</p>
          <Versions available={st.version} />
          <Notes notes={st.notes} />
          <p className="update-callout">
            <Icon name="info" size={18} />
            {t("update.approve")}
          </p>
          <p className="update-quiet">{t("update.waitsForRoblox")}</p>
          <div className="update-foot">
            <button type="button" className="update-link" onClick={() => (closeUpdate(), jumpTo("selfUpdate"))}>
              {t("update.settings")}
            </button>
            <span className="flex gap-2">
              <Button onClick={() => dismiss(st)}>{t("update.later")}</Button>
              <Button data-autofocus variant="primary" icon="download" busy={act.busy} onClick={() => void act.run(api.selfUpdateDownload)}>
                {t("update.download")}
              </Button>
            </span>
          </div>
        </Step>
      );
    case "downloading": {
      const pct = st.total > 0 ? Math.min(100, Math.floor((st.done / st.total) * 100)) : 0;
      return (
        <Step className="gap-4">
          <div className="update-head-row">
            <p className="update-lead">{t("update.downloading.lead", { version: st.version })}</p>
            <p className="update-quiet update-aside">{t("update.continues")}</p>
          </div>
          <Versions available={st.version} />
          <div className="update-progress">
            <div className="update-bar" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={pct} aria-label={t("update.step.download")}>
              <span style={{ transform: `scaleX(${pct / 100})` }} />
            </div>
            <p className="update-progress-text">
              <span>{t("update.progress", { done: mb(st.done), total: mb(st.total) })}</span>
              <span>{fmtNum(pct / 100, { style: "percent" })}</span>
            </p>
            {/* Spoken in quarter steps: the bar's own value is only read when it has focus. */}
            <span className="sr-only" aria-live="polite">
              {t("update.step.download")} {fmtNum(Math.floor(pct / 25) / 4, { style: "percent" })}
            </span>
          </div>
          <ol className="update-steps">
            <li data-step="active">
              <span>{t("update.step.download")}</span>
              <span>{fmtNum(pct / 100, { style: "percent" })}</span>
            </li>
            <li>
              <span>{t("update.step.verify")}</span>
              <span>{t("update.step.pending")}</span>
            </li>
            <li>
              <span>{t("update.step.install")}</span>
              <span>{t("update.step.notStarted")}</span>
            </li>
          </ol>
          <p className="update-callout update-callout-plain">
            <Icon name="info" size={18} />
            {t("update.keepUsing")}
          </p>
          <div className="update-foot">
            <span className="text-fg-2">{t("update.approvedByYou")}</span>
            <Button data-autofocus busy={act.busy} onClick={() => void act.run(api.selfUpdateCancel)}>
              {t("update.cancel")}
            </Button>
          </div>
        </Step>
      );
    }
    case "ready": {
      const blocked = st.robloxClients > 0;
      return (
        <Step className="gap-4">
          <p className="update-lead update-lead-accent">{t("update.ready.lead", { version: st.version })}</p>
          <div className="update-verified">
            <Icon name="shield" size={26} />
            <div>
              <p className="update-strong">{t("update.verified")}</p>
              <p className="text-fg-2">{t("update.verifiedNote")}</p>
            </div>
          </div>
          {blocked && (
            <div className="update-waiting" role="status">
              <Icon name="alert" size={22} />
              <div>
                <p className="update-strong">{t("update.waiting.title")}</p>
                <p>{t("update.waiting.text", { count: st.robloxClients })}</p>
              </div>
            </div>
          )}
          {blocked && (
            <ol className="update-numbered">
              <li>{t("update.waiting.step1")}</li>
              <li>{t("update.waiting.step2")}</li>
            </ol>
          )}
          <p className="update-callout update-callout-plain">
            <Icon name="info" size={18} />
            {t("update.checksAgain")}
          </p>
          {auto && (
            <p className="update-callout update-callout-plain" role="status">
              <Icon name="clock" size={18} />
              {t(st.installOnQuit ? "update.ready.onQuit" : "update.ready.postponed")}
            </p>
          )}
          <div className="update-foot">
            <span id="update-blocked" className="text-fg-2">
              {blocked ? t("update.blockedNote") : ""}
            </span>
            <span className="flex gap-2">
              <Button data-autofocus={blocked || undefined} onClick={closeUpdate}>{t("update.later")}</Button>
              {auto && (
                <Button busy={act.busy} onClick={() => void act.run(() => api.selfUpdatePostpone(st.installOnQuit))}>
                  {t(st.installOnQuit ? "update.postpone" : "update.installOnQuit")}
                </Button>
              )}
              <Button
                data-autofocus={!blocked || undefined}
                variant="primary"
                icon="refresh"
                busy={act.busy}
                disabled={blocked}
                aria-describedby={blocked ? "update-blocked" : undefined}
                onClick={() => void act.run(api.selfUpdateInstall)}
              >
                {t("update.install")}
              </Button>
            </span>
          </div>
        </Step>
      );
    }
    case "installing":
      return (
        <Step className="gap-4">
          <p className="update-lead" role="status">
            {t("update.installing.text", { version: st.version })}
          </p>
          <span aria-hidden="true" className="live-bar block" />
        </Step>
      );
    case "failed":
      return (
        <Step className="gap-4">
          <p className="update-error" role="alert">
            {st.why}
          </p>
          <div className="update-foot">
            <span />
            <span className="flex gap-2">
              <Button onClick={closeUpdate}>{t("update.close")}</Button>
              <Button data-autofocus variant="primary" icon="refresh" busy={act.busy} onClick={() => void act.run(api.selfUpdateCheck)}>
                {t("update.tryAgain")}
              </Button>
            </span>
          </div>
        </Step>
      );
    default:
      return null;
  }
}

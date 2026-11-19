// Harbor › AFK: choose accounts and an action, then start. The backend (`instances::afk`) owns the
// schedule, cancellation, the checks before each input and the input itself; this page shows its state
// (`afk_status`, `afk://status`) and counts down to the next action from the time the backend sends.
import "./pages.css";
import { useEffect, useId, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { api, asError, type AccountSummary, type AfkAction, type AfkState, type Settings } from "../../api";
import { qk, useAfk, useSetSettings, useSettings } from "../../data";
import { fmtDate, t, type Key } from "../../i18n";
import { Button } from "../../ui/Button";
import { Switch } from "../../ui/controls";
import { Select } from "../../ui/Field";
import { Icon } from "../../ui/Icon";
import { StatusPill, type Tone } from "../../ui/Status";
import { accountName } from "../accounts/shared";

const STATE: Record<AfkState, { key: Key; tone: Tone }> = {
  off: { key: "afk.state.off", tone: "neutral" },
  ready: { key: "afk.state.ready", tone: "info" },
  scheduled: { key: "afk.state.scheduled", tone: "ok" },
  waitingForYou: { key: "afk.state.waiting", tone: "attention" },
  sendingInput: { key: "afk.state.sending", tone: "info" },
  failed: { key: "afk.state.failed", tone: "err" },
};
const MINUTES = Array.from({ length: 19 }, (_, i) => i + 1);
/** Dev preview with the mock backend: every account and reading on the page is made up. */
const DEMO = import.meta.env.DEV && !!(window as { __ALTHARBOR_MOCK__?: boolean }).__ALTHARBOR_MOCK__;

const two = (n: number) => String(n).padStart(2, "0");

/** Seconds to `at` (unix ms), ticking once a second only while the window is visible and `at` is set. */
function useLeft(at: number | null) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (at === null) return;
    let timer = 0;
    const run = () => {
      clearInterval(timer);
      setNow(Date.now());
      if (document.visibilityState === "visible") timer = window.setInterval(() => setNow(Date.now()), 1000);
    };
    run();
    document.addEventListener("visibilitychange", run);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", run);
    };
  }, [at]);
  return at === null ? null : Math.max(0, Math.ceil((at - now) / 1000));
}

export function AfkView({ accounts }: { accounts: AccountSummary[] }) {
  const qc = useQueryClient();
  const afk = useAfk();
  const settings = useSettings().data;
  const set = useSetSettings();
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const ids = { action: useId(), every: useId(), how: useId() };
  const a = afk.data;
  const left = useLeft(a?.running ? a.nextAtMs : null);
  if (!a || !settings) {
    return (
      <main className="@container scroll flex-1 min-w-0 page hb-page">
        <p className="hb-muted" role="status">{afk.isError ? asError(afk.error).message : t("harbor.status.reading")}</p>
      </main>
    );
  }
  const on = a.accounts.filter((x) => x.on).length;
  const rows = a.accounts.map((r) => ({ r, account: accounts.find((x) => x.id === r.accountId) })).filter((x) => x.account);
  const change = (patch: Partial<Settings["antiAfk"]>) => set.mutate({ antiAfk: { ...settings.antiAfk, ...patch } });
  const toggle = (account: AccountSummary, use: boolean) => {
    setError(null);
    api.afkSetAccount(account.id, use).then(
      (s) => {
        qc.setQueryData(qk.afk, s);
        // The stored list changed on the backend: keep the cached settings in step, so a later change of
        // action or interval doesn't send an older list back.
        qc.setQueryData<Settings>(qk.settings, (v) =>
          v && { ...v, antiAfk: { ...v.antiAfk, userIds: use ? [...v.antiAfk.userIds.filter((u) => u !== account.userId), account.userId] : v.antiAfk.userIds.filter((u) => u !== account.userId) } },
        );
      },
      (e) => setError(asError(e).message),
    );
  };
  const startStop = () => {
    setError(null);
    setBusy(true);
    (a.running ? api.afkStop() : api.afkStart()).then((s) => qc.setQueryData(qk.afk, s), (e) => setError(asError(e).message)).finally(() => setBusy(false));
  };
  const next = left === null ? null : `${two(Math.floor(left / 60))}:${two(left % 60)}`;

  return (
    <main className="@container scroll flex-1 min-w-0 page hb-page">
      <div className="hb-afk">
        <header className="hb-afk-head">
          <h1 className="page-title">{t("afk.title")}</h1>
          <p className="page-sub">{t("afk.sub")}</p>
          {DEMO && <p className="hb-afk-demo">{t("afk.demo")}</p>}
        </header>

        <div className="hb-afk-form">
          <div>
            <label className="hb-label" htmlFor={ids.action}>{t("afk.action")}</label>
            <Select<AfkAction>
              id={ids.action}
              className="w-full"
              value={a.action}
              aria-describedby={ids.how}
              onChange={(action) => change({ action })}
              options={[
                { value: "f13", label: t("afk.f13") },
                { value: "zoom", label: t("afk.zoom") },
              ]}
            />
            <p className="hb-faint mt-1" id={ids.how}>{a.action === "zoom" ? t("afk.zoomHint") : t("afk.f13Hint")}</p>
          </div>
          <div>
            <label className="hb-label" htmlFor={ids.every}>{t("afk.every")}</label>
            <Select<string>
              id={ids.every}
              className="w-full"
              value={String(a.intervalMin)}
              onChange={(v) => change({ intervalMin: Number(v) })}
              options={MINUTES.map((n) => ({ value: String(n), label: t("afk.minutes", { count: n }) }))}
            />
          </div>
        </div>
        <p className="hb-afk-note">
          <Icon name="info" size={16} />
          {t("afk.howItWorks")}
        </p>

        {a.running && (
          <p className="hb-afk-run">
            <span role="status">{t("afk.running")}</span>
            {next && (
              <>
                {" · "}
                {/* Read once as a time, not announced every second. */}
                <span aria-hidden="true">{t("afk.nextIn", { time: next })}</span>
                <span className="sr-only">{t("afk.nextAt", { time: fmtDate(a.nextAtMs!, { hour: "2-digit", minute: "2-digit" }) })}</span>
                {DEMO && <span className="hb-afk-demo-tag"> {t("afk.demoTimer")}</span>}
              </>
            )}
          </p>
        )}

        <section aria-labelledby="hb-afk-accounts" className="hb-afk-accounts">
          <div className="hb-afk-accounts-head">
            <h2 id="hb-afk-accounts" className="hb-h2">{t("app.nav.accounts")}</h2>
            <p className="hb-muted">{t("afk.selected", { count: on })}</p>
          </div>
          {rows.length ? (
            // Scrolls on its own, so Start/Stop below stays in view however many accounts there are.
            <div className="hb-panel hb-afk-list scroll">
              <table className="hb-table">
                {/* Fixed shares, so the columns don't jump when a status gains its detail. */}
                <colgroup>
                  <col style={{ width: "18%" }} />
                  <col style={{ width: "32%" }} />
                  <col />
                </colgroup>
                <thead>
                  <tr>
                    <th scope="col">{t("afk.use")}</th>
                    <th scope="col">{t("harbor.sessions.account")}</th>
                    <th scope="col">{t("harbor.sessions.status")}</th>
                  </tr>
                </thead>
                <tbody>
                  {rows.map(({ r, account }) => {
                    const name = accountName(account!);
                    const st = STATE[r.state];
                    return (
                      <tr key={r.accountId}>
                        <td>
                          <Switch checked={r.on} label={t("afk.useFor", { name })} onChange={(use) => toggle(account!, use)} />
                        </td>
                        <th scope="row"><span className="hb-who"><span className="truncate">{name}</span></span></th>
                        <td>
                          <StatusPill tone={st.tone} label={t(st.key)} detail={r.detail ?? undefined} />
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          ) : (
            <p className="hb-empty hb-panel">{t("afk.noAccounts")}</p>
          )}
        </section>

        <div className="hb-afk-go">
          <Button size="lg" variant={a.running ? "secondary" : "primary"} busy={busy} disabled={busy} onClick={startStop} className="hb-afk-main">
            {a.running ? t("afk.stop") : t("afk.start")}
          </Button>
          {error && <p className="hb-alert" role="alert">{error}</p>}
          <p className="hb-faint">{t("afk.mayNot")}</p>
        </div>

        {a.recent.length > 0 && (
          <details className="hb-afk-recent">
            <summary>{t("afk.recent", { count: a.recent.length })}</summary>
            <ol>
              {a.recent.map((x, i) => {
                const acc = accounts.find((y) => y.id === x.accountId);
                return (
                  <li key={`${x.atMs}-${i}`}>
                    <time dateTime={new Date(x.atMs).toISOString()}>{fmtDate(x.atMs, { hour: "2-digit", minute: "2-digit", second: "2-digit" })}</time>
                    <span>
                      <b>{acc ? accountName(acc) : t("dashboard.account", { id: x.accountId })}</b> · <span data-ok={x.ok}>{x.note}</span>
                    </span>
                  </li>
                );
              })}
            </ol>
          </details>
        )}
      </div>
    </main>
  );
}

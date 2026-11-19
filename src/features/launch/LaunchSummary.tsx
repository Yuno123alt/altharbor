// What Launch will do with the picked accounts, beside the button (Play, Servers): who launches, who is
// already there, who is left out and why, each with the way to fix it. Read from `planLaunch`.
import { useState } from "react";
import { api, type AccountSummary, type Instance, type LaunchTarget, type Presence } from "../../api";
import { browseAs } from "../../app/navigation";
import { qk, queryClient } from "../../data";
import { t, type Key } from "../../i18n";
import { toastError } from "../../ui/Toast";
import { accountName } from "../accounts/shared";
import { announce } from "../../ui/a11y";
import { planKey, planLaunch, type LaunchPlan } from "./plan";

const SKIP: Record<LaunchPlan["skipped"][number]["status"], Key> = {
  invalid: "accounts.status.invalid",
  challenged: "accounts.status.challenged",
  unknown: "accounts.status.unknown",
};

/** Reads the accounts and clients again as Launch is pressed (launchSame's `recheck`): the ids to send
 * when nothing changed since the summary was shown, else null after `onChanged(newKey)`, and nothing
 * is sent. The backend checks again too, but it refuses a whole batch for one stale account. */
export async function recheckPlan(picked: readonly number[], dest: LaunchTarget | null, shownKey: string, onChanged: (key: string) => void) {
  await Promise.all([qk.accounts, qk.instances].map((queryKey) => queryClient.refetchQueries({ queryKey, exact: true })));
  const fresh = planLaunch(queryClient.getQueryData<AccountSummary[]>(qk.accounts) ?? [], picked, queryClient.getQueryData<Instance[]>(qk.instances) ?? [], dest);
  if (planKey(fresh) === shownKey) return fresh.eligible;
  onChanged(planKey(fresh));
  announce(t("launch.plan.changed"), "assertive");
  return null;
}

/** Where a running account's client is, said for the summary (`tile`: on its tile, with "Skipped"):
 * the same game on another server, else the game by name from Roblox's presence, only when presence
 * names the client's own place (it lags and can name the one before), else "another game". */
export const runningWhere = (plan: LaunchPlan, presence: ReadonlyMap<number, Presence> | undefined, dest: LaunchTarget | null) => (id: number, tile = false) => {
  const placeId = plan.running.find((r) => r.account.id === id)?.placeId ?? null;
  const destPlace = dest && "placeId" in dest ? dest.placeId : null;
  if (placeId !== null && placeId === destPlace) return tile ? t("launch.plan.otherServerTile") : t("launch.plan.otherServer");
  const p = presence?.get(id);
  const game = p?.lastLocation && placeId !== null && p.placeId === placeId ? p.lastLocation : t("launch.plan.anotherGame");
  return tile ? t("launch.plan.runningTile", { game }) : t("launch.plan.runningIn", { game });
};

/** Whether the summary has anything to say: several picks, or any pick that won't launch. */
export const planWorthShowing = (p: LaunchPlan) => p.selected.length > 1 || p.eligible.length !== p.selected.length;

export function LaunchSummary({ plan, exactServer, whereIs, outside = [], onMove, moveDisabled, compact = false }: {
  plan: LaunchPlan;
  /** Eligible accounts Roblox shows in a game with no AltHarbor client (Play): said so under Will launch. */
  outside?: AccountSummary[];
  /** Where a running account's client is (runningWhere). */
  whereIs: (id: number) => string;
  /** The destination names one server: "already there" means that server. */
  exactServer: boolean;
  /** The existing single-account move (asked first); the account launches on its own. */
  onMove: (a: AccountSummary) => void;
  moveDisabled: boolean;
  compact?: boolean;
}) {
  const [checking, setChecking] = useState<number | null>(null);
  const check = (a: AccountSummary) => {
    setChecking(a.id);
    api
      .accountsValidate([a.id])
      .then((list) => queryClient.setQueryData(qk.accounts, list), toastError)
      .finally(() => setChecking(null));
  };
  const left = plan.running.length + plan.skipped.length;
  const counts = [
    { text: t("launch.plan.selected", { n: plan.selected.length }), cls: "font-semibold text-fg" },
    { text: t("launch.plan.willLaunchN", { n: plan.eligible.length }), cls: "text-fg" },
    plan.already.length ? { text: t("launch.plan.alreadyN", { n: plan.already.length }), cls: "" } : null,
    left ? { text: t("launch.plan.skippedN", { n: left }), cls: "text-attention" } : null,
  ].filter((c) => c !== null);

  return (
    <div className={`launch-plan ${compact ? "is-compact" : ""}`} aria-label={t("launch.plan.label")} role="group">
      <p className="launch-plan-tally" aria-live="polite">
        {counts.map((c) => (
          <span key={c.text} className={c.cls}>
            {c.text}
          </span>
        ))}
      </p>
      <dl className="launch-plan-list">
        <div>
          <dt>{t("launch.plan.willLaunch")}</dt>
          <dd>
            {plan.eligible.length ? plan.eligible.map(accountName).join(", ") : t("launch.plan.nobody")}
            {outside.length > 0 && <span className="launch-plan-hint" data-plan-outside>{t("launch.plan.outside", { names: outside.map(accountName).join(", ") })}</span>}
          </dd>
        </div>
        {left > 0 && (
          <div>
            <dt>{t("launch.plan.skipped")}</dt>
            <dd>
              <ul className="launch-plan-skips">
                {plan.skipped.map(({ account: a, status }) => (
                  <li key={a.id}>
                    <span className="text-attention">
                      {accountName(a)}: {t(SKIP[status])}
                    </span>
                    {status === "unknown" ? (
                      <button type="button" className="launch-plan-act" disabled={checking !== null} onClick={() => check(a)}>
                        {checking === a.id ? t("accounts.status.checking") : t("accounts.menu.validate")}
                      </button>
                    ) : (
                      <button type="button" className="launch-plan-act" onClick={() => browseAs(a.id, "login")}>
                        {t("accounts.detail.signInAgain")}
                      </button>
                    )}
                  </li>
                ))}
                {plan.running.map(({ account: a }) => (
                  <li key={a.id} data-skip="running">
                    <span className="text-attention">
                      {accountName(a)}: {whereIs(a.id)}
                    </span>
                    <button type="button" className="launch-plan-act" disabled={moveDisabled} onClick={() => onMove(a)}>
                      {t("launch.plan.moveHere")}
                    </button>
                  </li>
                ))}
              </ul>
            </dd>
          </div>
        )}
        {plan.already.length > 0 && (
          <div>
            <dt>{t("launch.plan.alreadyThere")}</dt>
            <dd>
              {plan.already.map(accountName).join(", ")}: {exactServer ? t("launch.plan.onServer") : t("launch.plan.inPlace")}
            </dd>
          </div>
        )}
      </dl>
    </div>
  );
}

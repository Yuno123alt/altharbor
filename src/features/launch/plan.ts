// Who a launch of the picked accounts would start, read from the same state the launcher checks
// (bulk.rs `start`: a batch takes only accounts whose sign-in is valid and that have no live client).
// Kept free of React and the DOM so scripts/test-launch-plan.mjs can run it.
import type { AccountStatus } from "../../bindings/AccountStatus";
import type { AccountSummary } from "../../bindings/AccountSummary";
import type { Instance } from "../../bindings/Instance";
import type { LaunchTarget } from "../../bindings/LaunchTarget";
import type { MultiInstanceStatus } from "../../bindings/MultiInstanceStatus";

export type LaunchPlan = {
  /** Every picked account that exists, in list order (the batch's order). */
  selected: AccountSummary[];
  /** What the batch is sent: signed in, no live client. */
  eligible: AccountSummary[];
  /** Live in the destination already (the same server when one is named): not launched again. */
  already: AccountSummary[];
  /** Live somewhere else: left out of the batch; each can be moved on its own, asked first. */
  running: { account: AccountSummary; placeId: number | null }[];
  /** Signed out, asked to verify, or never checked on this PC. */
  skipped: { account: AccountSummary; status: Exclude<AccountStatus, "valid"> }[];
};

const LIVE = new Set<Instance["state"]>(["starting", "joining", "inGame"]);

/** Whether a live client is already where `target` goes. A named server must match exactly; a place
 * matches any of its servers; a private server matches its own code. Anything that has to be looked
 * up first (a user to follow, a share link, a universe) never counts as already there. */
export function isThere(i: Instance, target: LaunchTarget | null): boolean {
  if (!target || i.placeId === null) return false;
  switch (target.kind) {
    case "server":
      return i.placeId === target.placeId && i.jobId === target.jobId;
    case "place":
      return i.placeId === target.placeId;
    // The launch target says which private server it joined; the observed place says it is still there
    // (a teleport to another place keeps the launch target but changes placeId).
    case "privateLink":
      return i.placeId === target.placeId && i.target.kind === "privateLink" && i.target.placeId === target.placeId && i.target.linkCode === target.linkCode;
    case "privateAccess":
      return i.placeId === target.placeId && i.target.kind === "privateAccess" && i.target.placeId === target.placeId && i.target.accessCode === target.accessCode;
    default:
      return false;
  }
}

export function planLaunch(accounts: AccountSummary[], picked: readonly number[], instances: Instance[], target: LaunchTarget | null): LaunchPlan {
  const has = new Set(picked);
  const plan: LaunchPlan = { selected: [], eligible: [], already: [], running: [], skipped: [] };
  for (const a of accounts) {
    if (!has.has(a.id)) continue;
    plan.selected.push(a);
    if (a.status !== "valid") {
      plan.skipped.push({ account: a, status: a.status });
      continue;
    }
    const live = instances.find((i) => i.accountId === a.id && LIVE.has(i.state));
    if (!live) plan.eligible.push(a);
    else if (isThere(live, target)) plan.already.push(a);
    else plan.running.push({ account: a, placeId: live.placeId });
  }
  return plan;
}

/** The ids that decide what Launch does; two plans with the same key launch the same way. */
export const planKey = (p: LaunchPlan) =>
  [p.eligible, p.already, p.running.map((r) => r.account), p.skipped.map((s) => s.account)].map((list) => list.map((a) => a.id).join(",")).join("|");

export type ProfileReview = {
  /** Signed in, no live client: what a launch would start. */
  launch: AccountSummary[];
  /** Live in the destination already. */
  already: AccountSummary[];
  /** Live somewhere else: a profile never moves them; Play asks first, as for any pick. */
  elsewhere: AccountSummary[];
  /** Saved but signed out, asked to verify, or never checked: shown, not picked. */
  attention: LaunchPlan["skipped"];
  /** Saved ids with no stored account (deleted since; an old backup can still carry them). */
  missing: number;
  /** A favourite with no saved accounts: the destination alone, nothing preselected. */
  destinationOnly: boolean;
  /** What Play picks: the signed-in saved accounts, as picking a favourite always has. */
  preselect: number[];
};

/** A launch profile (a favourite) reviewed in Play before anything launches: read only, never a launch. */
export function profileReview(accounts: AccountSummary[], saved: readonly number[], instances: Instance[], target: LaunchTarget | null): ProfileReview {
  const plan = planLaunch(accounts, saved, instances, target);
  const stored = new Set(plan.selected.map((a) => a.id));
  return {
    launch: plan.eligible,
    already: plan.already,
    elsewhere: plan.running.map((r) => r.account),
    attention: plan.skipped,
    missing: new Set(saved.filter((id) => !stored.has(id))).size,
    destinationOnly: saved.length === 0,
    preselect: plan.selected.filter((a) => a.status === "valid").map((a) => a.id),
  };
}

/** The place a "place" field holds: digits, or a game link on roblox.com (its hosts are the ones the
 * backend's link parser accepts: another site's `/games/<id>` path is not a place). */
export function placeOf(s: string): number | null {
  const m = /^\s*(\d{1,19})\s*$/.exec(s) ?? /^[\s<"']*(?:https?:\/\/)?(?:www\.|web\.|m\.)?roblox\.com\/(?:[a-z]{2}(?:-[a-z0-9]{2,4})?\/)?games\/(\d{1,19})/i.exec(s);
  const n = m ? Number(m[1]) : 0;
  return n > 0 && Number.isSafeInteger(n) ? n : null;
}

/** What a failed launch does to the ones queued after it: `next` goes on, `stop` ends the rest with the
 * failure's words, `stopQuietly` ends them with none (the person cancelled). `asked`: the launch reached
 * the backend. The backend refusing (Kill all, an auto-rejoin or another launch under way) has no error
 * kind of its own: it is `invalid` once asked, and the rest must not go on starting. A dead share link
 * reads the same, so it stops the rest too; its toast says why. */
export function afterFailure(kind: string, asked: boolean): "next" | "stop" | "stopQuietly" {
  if (kind === "cancelled") return "stopQuietly";
  return kind === "locked" || (asked && kind === "invalid") ? "stop" : "next";
}

/** Whether the queue stops before starting its next launch: `batch`: a backend batch started meanwhile
 * (the tray starts them), said aloud; `quietly`: another launch took its place, Cancel was pressed, or the
 * account is gone (ids are reused: it must still be this account). Null: go on. */
export function stopBefore(i: { replaced: boolean; cancelled: boolean; batchRunning: boolean; accountGone: boolean }): "batch" | "quietly" | null {
  if (i.batchRunning) return "batch";
  return i.replaced || i.cancelled || i.accountGone ? "quietly" : null;
}

/** Whether a launch needs multi-instance on to work: it starts several accounts, or `replacing`: it
 * ends the client that runs, which only matters once multi-instance is turned on. Only a known
 * status decides: before it's read (or when reading it failed) the backend does. */
export function needsMulti(several: boolean, replacing: boolean, multi: MultiInstanceStatus | undefined): boolean {
  return (several || (replacing && !!multi?.enabled)) && !!multi && !multi.active;
}

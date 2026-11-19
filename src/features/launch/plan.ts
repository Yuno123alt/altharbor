// Who a launch of the picked accounts would start, read from the same state the launcher checks
// (bulk.rs `start`: a batch takes only accounts whose sign-in is valid and that have no live client).
// Kept free of React and the DOM so scripts/test-launch-plan.mjs can run it.
import type { AccountStatus } from "../../bindings/AccountStatus";
import type { AccountSummary } from "../../bindings/AccountSummary";
import type { Instance } from "../../bindings/Instance";
import type { LaunchTarget } from "../../bindings/LaunchTarget";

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
    case "privateLink":
      return i.target.kind === "privateLink" && i.target.placeId === target.placeId && i.target.linkCode === target.linkCode;
    case "privateAccess":
      return i.target.kind === "privateAccess" && i.target.placeId === target.placeId && i.target.accessCode === target.accessCode;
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

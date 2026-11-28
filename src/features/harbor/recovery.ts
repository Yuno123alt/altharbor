// Sessions recovery, from the launch on show (launchQueue's LaunchRow): one next action per failed
// account, the failed-only review Play opens, and the report text. No React or i18n here, so it is
// tested on its own (scripts/test-sessions.mjs).
import type { AccountSummary, BulkStage, LaunchTarget } from "../../api";

type Row = { accountId: number; account: AccountSummary | undefined; stage: BulkStage };

/** account: open that account to sign in again or verify (its status says why it can't launch).
 * missing: it is no longer stored (or its id now belongs to another account). diagnostic: the reason
 * as given and a report to copy. */
export type NextAction = { kind: "account"; accountId: number } | { kind: "missing" } | { kind: "diagnostic" };

/** What to do about a failed row; null for any other stage (waiting, running and cancelled need nothing). */
export function nextAction(r: Row): NextAction | null {
  if (r.stage.kind !== "failed") return null;
  if (!r.account) return { kind: "missing" };
  return r.account.status === "valid" ? { kind: "diagnostic" } : { kind: "account", accountId: r.accountId };
}

/** Play's review of a launch's failed accounts: its destination (null: not kept, to enter again) and
 * the failed accounts still stored; the rest are counted, never picked by an id that may be reused. */
export type FailedReview = { target: LaunchTarget | null; accountIds: number[]; missing: number };

export function failedReview(target: LaunchTarget | null, rows: Row[]): FailedReview {
  const failed = rows.filter((r) => r.stage.kind === "failed");
  return { target, accountIds: failed.filter((r) => r.account).map((r) => r.accountId), missing: failed.filter((r) => !r.account).length };
}

const WAITING = new Set<BulkStage["kind"]>(["queued", "ticket", "starting", "joining"]);

function stageText(r: Row): string {
  switch (r.stage.kind) {
    case "inGame":
      return "in game";
    case "done":
      return "done (allowed to disconnect)";
    case "cancelled":
      return "cancelled, never started";
    case "failed":
      return r.account ? `failed, account status ${r.account.status}` : "failed, account no longer stored";
    default:
      return `waiting (${r.stage.kind})`;
  }
}

/** The destination without anything that opens it or names someone: no link or access code, no
 * followed player's id, no server id. */
function destination(t: LaunchTarget | null): string {
  if (!t) return "not kept";
  switch (t.kind) {
    case "place":
      return `place ${t.placeId}`;
    case "server":
      return `a server in place ${t.placeId}`;
    case "privateLink":
    case "privateAccess":
      return `private server in place ${t.placeId} (link withheld)`;
    case "shareLink":
    case "shareLinkV2":
      return "share link (withheld)";
    case "universe":
      return `experience ${t.universeId}`;
    case "followUser":
      return "following a player";
  }
}

/** The text "Copy diagnostic report" starts from, in English for whoever helps. Accounts are numbered,
 * never named. Reasons, the note and the pause are the backend's own words: the whole text then goes
 * through the app's diagnostic masking (debug_copy_text) before it is shown or copied. */
export function diagnosticReport(a: { kind: "batch" | "local"; target: LaunchTarget | null; rows: Row[]; done: boolean; stopped: string | null; note: string | null; gate: string | null }): string {
  const count = (f: (r: Row) => boolean) => a.rows.filter(f).length;
  // "done" is a client that disconnected with its account allowed to: finished, not playing.
  const done = count((r) => r.stage.kind === "done");
  const out = [
    "Launch report",
    `Launch: ${a.kind === "batch" ? "batch" : "from this PC"}, ${a.done ? "finished" : "still running"}`,
    `Destination: ${destination(a.target)}`,
    `Accounts: ${a.rows.length} (in game ${count((r) => r.stage.kind === "inGame")}, ${done ? `done (allowed to disconnect) ${done}, ` : ""}waiting ${count((r) => WAITING.has(r.stage.kind))}, cancelled ${count((r) => r.stage.kind === "cancelled")}, failed ${count((r) => r.stage.kind === "failed")})`,
  ];
  if (a.gate) out.push(`Paused: ${a.gate}`);
  if (a.stopped) out.push(`Stopped: ${a.stopped}`);
  if (a.note) out.push(`Note: ${a.note}`);
  a.rows.forEach((r, n) => {
    out.push(`Account ${n + 1}: ${stageText(r)}`);
    if (r.stage.kind === "failed" && r.stage.message) out.push(`  Reason: ${r.stage.message}`);
  });
  return out.join("\n");
}

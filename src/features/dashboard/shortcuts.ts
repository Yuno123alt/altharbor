// Home's shortcuts, decided here without React or storage (tested in scripts/test-home-shortcuts.mjs):
// pinned launch profiles by their stable id, the last launch to review in Play, and an active batch.
import type { AccountSummary, Favourite, LaunchTarget } from "../../api";
import type { FailedReview } from "../harbor/recovery";

/** Home's "sign in again": every account is confirmed signed out or needs a check. Not checked yet (as
 * restored accounts are) isn't signed out; Play's review shows those as "Not checked". */
export const allSignedOut = (accounts: Pick<AccountSummary, "status">[]) =>
  accounts.length > 0 && accounts.every((a) => a.status === "invalid" || a.status === "challenged");

/** Where the pins live on this PC (localStorage, via ui/stored): profile ids, in the order pinned. */
export const PINS_KEY = "altharbor.home.pins";

/** The stored pins, checked: positive whole ids, each once; anything else reads as none. */
export function parsePins(text: string | null): number[] {
  let v: unknown;
  try {
    v = JSON.parse(text ?? "[]");
  } catch {
    return [];
  }
  if (!Array.isArray(v)) return [];
  return [...new Set(v.filter((x): x is number => Number.isInteger(x) && x > 0))];
}

export const togglePin = (pins: number[], id: number) => (pins.includes(id) ? pins.filter((x) => x !== id) : [...pins, id]);

/** Pins whose profile still exists. Storage reuses a deleted profile's id, so a stale pin is dropped,
 * never left to attach itself to the next new profile. */
export const livePins = (pins: number[], favs: Pick<Favourite, "id">[]) => pins.filter((id) => favs.some((f) => f.id === id));

/** The pinned profiles in pin order, under their current names (a rename keeps the id). */
export const pinnedProfiles = (pins: number[], favs: Favourite[]) => pins.flatMap((id) => favs.filter((f) => f.id === id));

/** Where focus goes when Home's switch for `id` takes its card away: the next pinned card's switch,
 * else the previous one's, else Home's heading. */
export function focusAfterUnpin(pins: number[], id: number): number | "heading" {
  const i = pins.indexOf(id);
  return i < 0 ? "heading" : (pins[i + 1] ?? pins[i - 1] ?? "heading");
}

/** What Play's review of the last launch starts from (the same shape as Sessions' failed review). */
export type LastLaunch = FailedReview;

type Shown = { target: LaunchTarget | null; rows: { accountId: number; account: AccountSummary | undefined }[] };

/** The last launch: the one on show (its destination and every account; one no longer stored is
 * counted, never picked by an id that may be reused), else the account launched last, whose destination
 * isn't kept (a target can hold a private server's code, so it is never stored outside a favourite).
 * Null when nothing usable is left: then Home shows no shortcut. */
export function lastLaunch(shown: Shown | null, lastAccount: number | null, accounts: AccountSummary[]): LastLaunch | null {
  if (shown) {
    const accountIds = shown.rows.filter((r) => r.account).map((r) => r.accountId);
    if (accountIds.length) return { target: shown.target, accountIds, missing: shown.rows.length - accountIds.length };
  }
  return lastAccount !== null && accounts.some((a) => a.id === lastAccount) ? { target: null, accountIds: [lastAccount], missing: 0 } : null;
}

/** View active batch: a backend batch still under way, paused with accounts waiting or not. */
export const batchActive = (a: { kind: "batch" | "local"; done: boolean } | null) => !!a && a.kind === "batch" && !a.done;

// Hide usernames: what the account list shows while the switch is on (Settings > Appearance).
// Only display fields change, so ids and every action keep working. The number follows the account
// (its id order), not its place in the list, so "Alt 3" stays the same account when you re-sort.
// Kept free of React so scripts/test-hide-names.mjs can run it.
import type { AccountSummary } from "../../bindings/AccountSummary";

export function maskAccounts(list: AccountSummary[], hide: boolean): AccountSummary[] {
  if (!hide) return list;
  const rank = new Map([...list].sort((a, b) => a.id - b.id).map((a, i) => [a.id, i + 1]));
  return list.map((a) => ({ ...a, username: `alt${rank.get(a.id)}`, displayName: "", alias: a.alias || `Alt ${rank.get(a.id)}` }));
}

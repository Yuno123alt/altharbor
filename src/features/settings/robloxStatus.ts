// What Settings > About lists after "Check Roblox status": the parts that are down, Roblox's open incidents and its
// maintenance, five at most. Kept free of React so scripts/test-roblox-status.mjs can run it.
import type { RobloxStatus } from "../../bindings/RobloxStatus";

const SHOWN = 5;

export function statusDetail(s: RobloxStatus): string {
  const all = [...new Set([...s.problems, ...s.incidents, ...s.maintenance])];
  const rest = all.length - SHOWN;
  return all.slice(0, SHOWN).join("; ") + (rest > 0 ? ` (+${rest})` : "");
}

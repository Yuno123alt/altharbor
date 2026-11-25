// Which launch limit holds launches, read from the gate state: its current reading and its
// configured limit. Pure, so scripts/test-holding.mjs can check it.
import type { LaunchLimit } from "../../bindings/LaunchLimit";
import type { PressureStatus } from "../../bindings/PressureStatus";

/** `now` is null while that reading is unavailable. Memory and commit in MB and %, CPU in %, page-ins per s. */
export type Hold = { limit: LaunchLimit; now: number | null; max: number };

/** Null while launches go on (no gate, or a gate this build can't name). */
export function holding(s: Pick<PressureStatus, "gate" | "gateLimit" | "latest" | "policy">): Hold | null {
  if (!s.gate || !s.gateLimit) return null;
  const r = s.latest?.system;
  const p = s.policy;
  switch (s.gateLimit) {
    case "memory":
      return { limit: "memory", now: r ? r.availableMb : null, max: p.minAvailableMb };
    case "commit":
      return { limit: "commit", now: r && r.commitLimitMb > 0 ? (r.commitUsedMb / r.commitLimitMb) * 100 : null, max: p.maxCommitPct };
    case "cpu":
      return { limit: "cpu", now: r?.cpuPct ?? null, max: p.maxCpuPct };
    case "pagesIn":
      return { limit: "pagesIn", now: r?.pagesInPerS ?? null, max: p.maxPagesInPerS };
  }
}

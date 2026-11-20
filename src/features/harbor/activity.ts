// Sessions' activity log: what happened to clients, launches and the launch gate while AltHarbor runs.
// Collected app-wide (HarborStatus runs the collector, so it is gathered on every view), kept in memory
// only: it starts empty with each run of AltHarbor and is never written to disk.
import { useEffect, useRef, useSyncExternalStore } from "react";
import type { BulkProgress, Instance, InstanceState } from "../../api";

export type ActivityKind =
  | "started"
  | "joined"
  | "disconnected"
  | "ended"
  | "rejoinScheduled"
  | "paused"
  | "resumed"
  | "batchStarted"
  | "batchStopped"
  | "batchDone"
  | "focused"
  | "closeAsked"
  | "rejoinStopped";
/** `accountId` names the client's account at render time; `detail`: a note or reason, as the backend gave it. */
export type Activity = { n: number; at: number; kind: ActivityKind; accountId?: number; detail?: string | null; count?: number };

/** Older entries drop off past this many. */
const LIMIT = 200;
let entries: Activity[] = [];
let seq = 0;
const subs = new Set<() => void>();
const emit = () => subs.forEach((f) => f());

export function logActivity(e: Omit<Activity, "n" | "at">) {
  entries = [{ ...e, n: ++seq, at: Date.now() }, ...entries].slice(0, LIMIT);
  emit();
}
export function clearActivity() {
  entries = [];
  emit();
}
/** Newest first. */
export const useActivity = () =>
  useSyncExternalStore(
    (f) => (subs.add(f), () => void subs.delete(f)),
    () => entries,
  );

/** What a new launch-gate reading adds to the log: "paused" once per pause and again only when the reason
 * itself changes, then "resumed". The backend re-words the reason with fresh figures on every reading, so
 * figures don't make a new reason. */
export function gateActivity(was: string | null, gate: string | null): Omit<Activity, "n" | "at"> | null {
  const reason = (s: string) => s.replace(/\d+/g, "#");
  if (!gate) return was ? { kind: "resumed" } : null;
  if (was && reason(was) === reason(gate)) return null;
  return { kind: "paused", detail: gate };
}

/** Logs what changed between readings. The first reading is the baseline: clients already running when
 * AltHarbor (or the skin) started are not reported as new. */
export function useActivityCollector(instances: Instance[] | undefined, gate: string | null | undefined, batch: BulkProgress | null | undefined) {
  const seen = useRef<Map<string, { state: InstanceState; relaunching: boolean }> | null>(null);
  useEffect(() => {
    if (!instances) return;
    const before = seen.current;
    const now = new Map(instances.map((i) => [i.id, { state: i.state, relaunching: i.relaunching }]));
    seen.current = now;
    if (!before) return;
    for (const i of instances) {
      const was = before.get(i.id);
      if (!was) {
        if (i.state !== "exited") logActivity({ kind: "started", accountId: i.accountId });
        continue;
      }
      if (was.state !== i.state) {
        if (i.state === "inGame") logActivity({ kind: "joined", accountId: i.accountId });
        else if (i.state === "disconnected") logActivity({ kind: "disconnected", accountId: i.accountId, detail: i.note });
        else if (i.state === "exited") logActivity({ kind: "ended", accountId: i.accountId, detail: i.note });
      }
      if (i.relaunching && !was.relaunching) logActivity({ kind: "rejoinScheduled", accountId: i.accountId, detail: i.relaunchProblem });
    }
  }, [instances]);

  // undefined: no reading yet (not a change).
  const lastGate = useRef<string | null | undefined>(undefined);
  useEffect(() => {
    if (gate === undefined) return;
    const was = lastGate.current;
    lastGate.current = gate;
    if (was === undefined) return;
    const e = gateActivity(was, gate);
    if (e) logActivity(e);
  }, [gate]);

  const lastBatch = useRef<{ id: string; done: boolean } | null | undefined>(undefined);
  useEffect(() => {
    if (batch === undefined) return;
    const was = lastBatch.current;
    lastBatch.current = batch && { id: batch.batchId, done: batch.done };
    // The batch on show when the collector started is the baseline too.
    if (was === undefined || !batch) return;
    if (was?.id !== batch.batchId) logActivity({ kind: "batchStarted", count: batch.items.length });
    if (batch.done && !(was?.id === batch.batchId && was.done))
      logActivity(batch.stopped ? { kind: "batchStopped", detail: batch.stopped } : { kind: "batchDone", count: batch.items.length });
  }, [batch]);
}

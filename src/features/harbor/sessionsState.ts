// What Sessions can say about the running clients, from the client-list query alone. No React here,
// so the choice is tested on its own (scripts/test-sessions.mjs).

/** loading: nothing read yet. failed: the first read failed (an error and Try again). empty: read,
 * none running. list: read, some running. stale: a refresh failed after an earlier read; the last
 * list stays on screen, marked as not current, and its actions are off (the clients' state is unknown). */
export type SessionsState = "loading" | "failed" | "empty" | "list" | "stale";

export function sessionsState(q: { hasData: boolean; isError: boolean; running: number }): SessionsState {
  if (!q.hasData) return q.isError ? "failed" : "loading";
  if (q.isError) return "stale";
  return q.running > 0 ? "list" : "empty";
}

/** The count beside "Running clients": none while it isn't known (never a 0 that may be wrong). */
export const countShown = (s: SessionsState, running: number) => (s === "loading" || s === "failed" ? null : running);

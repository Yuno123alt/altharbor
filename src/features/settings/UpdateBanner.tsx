import { useSyncExternalStore } from "react";
import { useQuery } from "@tanstack/react-query";
import { api } from "../../api";
import { qk } from "../../data";
import { signal } from "../../ui/signal";
import { tx } from "../../i18n";
import { readLater, rememberLater } from "../update/later";

/** The version Later hid this session (Check now clears it); Later also keeps it hidden for 24 hours
 * across restarts (update/later). */
let hidden: string | null = null;
/** Check now ran since the last Later: it shows the update whatever Later said. */
let checked = false;
const { subscribe, notify } = signal();
export const hideUpdate = (version: string) => {
  hidden = version;
  checked = false;
  rememberLater(version);
  notify();
};
export const unhideUpdate = () => {
  hidden = null;
  checked = true;
  notify();
};

/** The newer release on offer (self_update), whether or not Later hid it: the status bar keeps
 * showing it, quietly, after the dialog or the island was dismissed. */
export function useAvailableUpdate() {
  return useQuery({ queryKey: qk.appUpdate, queryFn: api.selfUpdateStatus }).data?.available ?? null;
}

/** The newer release on offer (self_update), or null: none known, or Later hid it. */
export function useUpdateOffer() {
  // The start-up check can finish before the app://update listener exists: ask the cached
  // result again (no network) for about a minute, until an update is known. Later ones come
  // by app://update (Root) or Check now.
  const version = useQuery({ queryKey: qk.appUpdate, queryFn: api.selfUpdateStatus, refetchInterval: (q) => (q.state.data?.available || q.state.dataUpdateCount >= 12 ? false : 5_000) }).data?.available;
  const later = useSyncExternalStore(subscribe, () => hidden);
  const stored = readLater();
  const suppressed = !checked && !!stored && stored.version === version && Date.now() < stored.until;
  return version && version !== later && !suppressed ? version : null;
}

/** What the island's update sheet says. Downloading and installing happen in the update dialog. */
export function UpdateText({ version }: { version: string }) {
  return (
    <div role="status">
      <p>{tx("settings.updateReady", { version: <span className="mono">{version}</span> })}</p>
    </div>
  );
}

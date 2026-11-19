// What the presets change and what a review must say about it, without the UI (scripts/test-presets.mjs).
import type { AccountSummary, Profile, Settings } from "../../api";

/** The two alt presets: unmeasured candidates that request an FPS cap and the lowest graphics, and
 * name nothing else, so every other preference (windows, sound, CPU limits, flags) stays as it is.
 * Full quality accounts get neither (`launcher::fps_for`, `launch`). */
export const ALT_PROFILES = {
  balancedAlt: { fpsCap: 30, lowGraphics: true },
  lowResourceAlt: { fpsCap: 15, lowGraphics: true },
} as const satisfies Record<string, Profile>;

/** Settings a client reads once as it starts: clients running now keep theirs until launched again. */
export const AT_LAUNCH = ["fpsCap", "lowGraphics", "lighterRendering", "renderFlags", "muteOnLaunch"] as const;

type Acct = Pick<AccountSummary, "fpsCap" | "fullQuality">;

/** Alt accounts whose own FPS cap would beat `cap` (looser, or any for "no cap"): a profile clears
 * them so its alts get its cap. Full quality accounts keep theirs: they are the user's main. */
export function capsToClear<A extends Acct>(cap: number | null | undefined, accounts: A[]): A[] {
  if (typeof cap !== "number") return [];
  return accounts.filter((a) => !a.fullQuality && !!a.fpsCap && (cap === 0 || a.fpsCap > cap));
}

/** Alt accounts with an FPS cap of their own (a preset's cap isn't what those clients get). */
export const altsWithOwnCap = <A extends Acct>(accounts: A[]): A[] => accounts.filter((a) => !a.fullQuality && !!a.fpsCap);

/** Whether a change to `key` waits for a client's next launch. */
export const needsRelaunch = (key: string) => (AT_LAUNCH as readonly string[]).includes(key) || key === "accountCaps";

/** The profile's settings that differ from `s`. */
export const changedKeys = (p: Profile, s: Settings) =>
  (Object.keys(p) as (keyof Profile)[]).filter((k) => k !== "previewFps" && p[k] != null && JSON.stringify(p[k]) !== JSON.stringify(s[k as keyof Settings]));

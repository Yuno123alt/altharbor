import type { AccountSummary, Profile, Settings } from "../../api";
import { fmtList, t, type Key } from "../../i18n";
import { accountName } from "../accounts/shared";
import { ALT_PROFILES } from "./presetRules";

/** What a preset's card lists; the review lists the rest. */
export const FACTS_SHOWN = 3;

/** Only Roblox defaults names these: the others leave a user's own memory limits alone. */
const noThrottle = { mb: 0, cpuCap: 10 };
/** What Roblox defaults undoes of the window settings. */
const normalWindows = { tinyOnLaunch: false, microWidth: 320, microHeight: 240, fairCap: false };

/** `candidate`: an unmeasured starting point, said so on its card. */
export type Preset = { id: string; label: Key; tag: Key; facts: () => string[]; profile: Profile; candidate?: boolean };

/** One-click setups: a profile each, reviewed like any other. `id`: its search entry. The main
 * account's card (PerformanceView) isn't one: Full quality is set per account. */
export const PRESETS: readonly Preset[] = [
  {
    id: "balancedAlt",
    label: "performance.preset.balancedAlt",
    tag: "performance.tagBalancedAlt",
    candidate: true,
    facts: () => [t("performance.factRequestFps", { fps: 30 }), t("performance.factRequestLow"), t("performance.factLeavesRest"), t("performance.factMainKept")],
    profile: ALT_PROFILES.balancedAlt,
  },
  {
    id: "lowResourceAlt",
    label: "performance.preset.lowResourceAlt",
    tag: "performance.tagLowResourceAlt",
    candidate: true,
    facts: () => [t("performance.factRequestFps", { fps: 15 }), t("performance.factRequestLow"), t("performance.factLeavesRest"), t("performance.factMainKept")],
    profile: ALT_PROFILES.lowResourceAlt,
  },
  {
    id: "defaults",
    label: "performance.preset.defaults",
    tag: "performance.tagDefaults",
    facts: () => [t("performance.factNoFps"), t("performance.factOwnGraphics"), t("performance.factOnScreen"), t("performance.factNoCpu")],
    profile: {
      fpsCap: 0, lowGraphics: false, lighterRendering: false, minimizeOnLaunch: false, ...normalWindows, memRestartMb: 0, memThrottle: noThrottle, trimEveryMin: 0, autoSpread: false,
      adaptive: { enabled: false, background: { cpuCap: 25, eco: true, trimEveryMin: null, affinity: null } }, previewFps: 15,
    },
  },
];

/** A setting a profile can carry (the preview rate is this PC's, not a setting). */
export type ProfileKey = Exclude<keyof Profile, "previewFps">;

/** Each profile setting by the name the review gives it. */
export const LABELS: Record<ProfileKey, Key> = {
  fpsCap: "settings.fpsCap",
  lowGraphics: "settings.lowGraphics",
  lighterRendering: "settings.lighterRendering",
  renderFlags: "performance.graphicsTitle",
  minimizeOnLaunch: "settings.minimize",
  muteOnLaunch: "performance.muteOnLaunch",
  microWidth: "performance.tinyWidth",
  microHeight: "performance.tinyHeight",
  tinyOnLaunch: "performance.tinyOnLaunch",
  memRestartMb: "settings.memRestart",
  memThrottle: "settings.memThrottle",
  trimEveryMin: "settings.trim",
  autoSpread: "settings.spread",
  fairCap: "settings.fairCap",
  adaptive: "settings.adaptive",
};
export const KEYS = Object.keys(LABELS) as ProfileKey[];

export const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

/** Every setting the profile names is already so. */
export const isApplied = (p: Profile, s: Settings) => KEYS.every((k) => p[k] == null || same(p[k], s[k]));

/** The profile names at least one setting. */
export const named = (p: Profile) => KEYS.some((k) => p[k] != null);

/** The accounts with an FPS cap of their own, in words; empty with none. */
export const ownCaps = (accounts: AccountSummary[]) => fmtList(accounts.filter((a) => a.fpsCap).map((a) => `${accountName(a)} (${a.fpsCap})`));

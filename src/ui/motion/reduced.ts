import { useSyncExternalStore } from "react";
import { signal } from "../signal";
import { readStored, writeStored } from "../stored";

// Motion, one source for CSS and JS: this PC's choice (Settings › Appearance › Motion), kept in
// localStorage so it survives a restart. "system" (the default): Windows decides, live — its
// Animation effects off (prefers-reduced-motion) means reduced. "on": the liquid motion whatever
// Windows says. "reduced": html[data-rm], fades and progress only. "off": html[data-rm][data-motion-off],
// nothing animates. ?rm=1 forces reduced in a dev preview. CSS reads the attributes
// (styles/motion.css); motion reads them through MotionRoot; WAAPI calls read prefersReducedMotion().
export type MotionPreference = "system" | "on" | "reduced" | "off";
const KEY = "roalt.motion";

const { subscribe, notify } = signal();
let installed = false;
let pref: MotionPreference = "system";
let apply = () => {};

/** Nothing stored follows Windows; an older build's "full" was an explicit On. */
function read(stored: string | null): MotionPreference {
  if (stored === "on" || stored === "full") return "on";
  return stored === "reduced" || stored === "off" ? stored : "system";
}
const systemReduces = () => typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;

export function installReducedMotion() {
  if (installed) return;
  installed = true;
  const forced = import.meta.env.DEV && new URLSearchParams(location.search).get("rm") === "1";
  pref = read(readStored(KEY));
  apply = () => {
    const root = document.documentElement;
    root.toggleAttribute("data-rm", forced || pref === "reduced" || pref === "off" || (pref === "system" && systemReduces()));
    root.toggleAttribute("data-motion-off", pref === "off");
    notify();
  };
  apply();
  // Windows' setting can change while AltHarbor runs: "system" follows it at once.
  if (typeof matchMedia === "function") matchMedia("(prefers-reduced-motion: reduce)").addEventListener("change", () => apply());
}

/** Less motion: Reduced or Off. Travel, scale and blur go; Reduced keeps fades and progress. */
export const prefersReducedMotion = () => document.documentElement.hasAttribute("data-rm");

/** No motion at all. */
const motionOff = () => document.documentElement.hasAttribute("data-motion-off");

/** This PC's choice now. */
export const motionPreference = () => pref;

/** This PC's choice, kept on this PC only. */
export function setMotionPreference(next: MotionPreference) {
  pref = next;
  writeStored(KEY, next === "system" ? null : next);
  apply();
}

/** True while motion should be reduced (Reduced or Off); re-renders when the choice changes. */
export function useReducedMotionFlag() {
  return useSyncExternalStore(subscribe, prefersReducedMotion, () => false);
}

/** True while motion is Off. */
export function useMotionOff() {
  return useSyncExternalStore(subscribe, motionOff, () => false);
}

/** This PC's choice, kept current. */
export function useMotionPreference() {
  return useSyncExternalStore(subscribe, () => pref, () => "system" as MotionPreference);
}

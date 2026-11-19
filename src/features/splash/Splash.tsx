import { useEffect, useState } from "react";
import { api } from "../../api";
import { useSettings, useVault } from "../../data";
import { Logo } from "../../ui/Icon";
import { prefersReducedMotion } from "../../ui/motion";
import { setSplashPhase, type SplashPhase } from "./phase";
import "./splash.css";

/** Set once the splash has run: a webview reload doesn't play it again. */
const KEY = "roalt.splash";

function seen() {
  // A dev preview with ?splash=1 plays it again.
  if (import.meta.env.DEV && new URLSearchParams(location.search).has("splash")) return false;
  // Settings.skip_splash, from `main_window`: the window is already full size.
  if ((window as { __ROALT_SKIP_SPLASH?: boolean }).__ROALT_SKIP_SPLASH) return true;
  try {
    return sessionStorage.getItem(KEY) !== null;
  } catch {
    return false;
  }
}

// Decided before anything renders, so the island knows to wait for it.
const FIRST: SplashPhase = seen() ? "gone" : "play";
setSplashPhase(FIRST);

/** The start-up view: the Safe Passage mark reveals once (a 360 ms fade and settle; static with reduced
 * motion) while AltHarbor actually starts. It leaves as soon as the app can show something real — the
 * vault's state and the settings have loaded, or failed (then the error shows) — with no added hold
 * and no loop while waiting. The window (opened small by `splash::start`) then grows into the app. */
export function Splash() {
  const [state, setState] = useState<SplashPhase>(FIRST);
  const vault = useVault();
  const settings = useSettings();
  const ready = (vault.isSuccess || vault.isError) && (settings.isSuccess || settings.isError);

  useEffect(() => setSplashPhase(state), [state]);

  useEffect(() => {
    if (state !== "play" || !ready) return;
    try {
      sessionStorage.setItem(KEY, "1");
    } catch {
      // No storage: a reload plays it again.
    }
    // Fades once the window has grown, even if growing failed.
    let done = false;
    api.splashDone().finally(() => {
      if (done) return;
      // Reduced motion: no fade to wait for.
      setState(prefersReducedMotion() ? "gone" : "out");
    });
    return () => {
      done = true;
    };
  }, [state, ready]);

  // The fade's end removes it; a missed transitionend (a hidden window) can't keep it on screen.
  useEffect(() => {
    if (state !== "out") return;
    const t = setTimeout(() => setState("gone"), 400);
    return () => clearTimeout(t);
  }, [state]);

  if (state === "gone") return null;
  return (
    <div
      className={`splash ${state === "out" ? "out" : ""}`}
      data-tauri-drag-region
      onTransitionEnd={(e) => e.target === e.currentTarget && setState("gone")}
      aria-hidden="true"
    >
      <Logo size={96} className="splash-mark" />
      <div className="splash-word" data-tauri-drag-region>
        <b>AltHarbor</b>
        <span>v{import.meta.env.APP_VERSION}</span>
      </div>
    </div>
  );
}

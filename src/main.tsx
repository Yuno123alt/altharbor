import { installSounds } from "./ui/sounds";
import { Component, StrictMode, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource-variable/geist";
import "@fontsource-variable/geist-mono";
import "./theme.css";
import App from "./App";
import { accentTokens, ACCENT_KEY, applyAccent, applyStyle, DECOR_KEY, MATERIAL_KEY, STYLE_KEY, THEME_KEY } from "./app/theme";
import { api, debugLog } from "./api";
import { watchPanels } from "./app/glassLens";
import { loadLastLang, t } from "./i18n";
import { LayoutPreview, type PreviewData } from "./features/launch/LayoutPreview";
import { assertMotionTokens, installReactive, installReducedMotion } from "./ui/motion";

// Everything that goes wrong in the UI reaches altharbor.log (the Debug tab).
let forwarding = false;
function report(level: "error" | "warn", message: string) {
  // A failure while forwarding must not forward itself again.
  if (forwarding) return;
  forwarding = true;
  try {
    debugLog(level, message);
  } finally {
    forwarding = false;
  }
}
// Harbor is the default look (approved 2026-11-12); `altharbor.skin = "classic"` keeps the island look.
document.documentElement.dataset.skin = "harbor";
try {
  // Dev preview only (dead code in production): `?skin=classic` / `?skin=harbor` for renders made outside the app.
  const params = import.meta.env.DEV ? new URLSearchParams(location.search) : null;
  const asked = params?.get("skin") ?? localStorage.getItem("altharbor.skin");
  if (params?.has("view")) (window as { __ROALT_SKIP_SPLASH?: boolean }).__ROALT_SKIP_SPLASH = true;
  if (asked === "classic") delete document.documentElement.dataset.skin;
} catch {
  // No storage (a locked-down profile): the default look.
}

const describe = (e: unknown) => (e instanceof Error ? `${e.name}: ${e.message}${e.stack ? `\n${e.stack}` : ""}` : String(e));
window.addEventListener("error", (e) => report("error", `uncaught ${describe(e.error ?? e.message)} (${e.filename}:${e.lineno}:${e.colno})`));
window.addEventListener("unhandledrejection", (e) => report("error", `unhandled rejection ${describe(e.reason)}`));
for (const level of ["error", "warn"] as const) {
  const original = console[level].bind(console);
  console[level] = (...args: unknown[]) => {
    original(...args);
    report(level, `console.${level}: ${args.map(describe).join(" ")}`);
  };
}

/** A render error logs and shows a way back instead of a blank window. */
class Boundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  componentDidCatch(e: unknown, info: { componentStack?: string | null }) {
    report("error", `render failed: ${describe(e)}${info.componentStack ?? ""}`);
  }
  render() {
    if (!this.state.failed) return this.props.children;
    return (
      <div className="flex-1 flex flex-col items-center justify-center gap-3 p-10 text-center">
        <p>{t("app.crashed")}</p>
        <button className="btn" onClick={() => this.setState({ failed: false })}>
          {t("app.tryAgain")}
        </button>
      </div>
    );
  }
}

// Before first paint: the last theme and accent, so a light or coloured start doesn't flash.
try {
  const theme = localStorage.getItem(THEME_KEY) === "light" ? "light" : "dark";
  const root = document.documentElement;
  if (theme === "light") root.dataset.theme = theme;
  if (localStorage.getItem(MATERIAL_KEY) === "glass") root.dataset.material = "glass";
  // The Christmas look (never chosen by date): only what the user picked last time.
  applyStyle(localStorage.getItem(STYLE_KEY), localStorage.getItem(DECOR_KEY) !== "off");
  const accent = localStorage.getItem(ACCENT_KEY);
  if (accent && /^#[0-9a-f]{6}$/i.test(accent)) {
    applyAccent(accent, theme);
    // The splash is always dark: its cube takes the dark-theme shade.
    root.style.setProperty("--splash-accent", accentTokens(accent, "dark").text);
  }
} catch {
  // No storage: the defaults (dark, monochrome) apply until settings load.
}

// The window layout preview window (`layout_preview`): its spots, not the app.
const preview = (window as { __ROALT_LAYOUT_PREVIEW__?: PreviewData }).__ROALT_LAYOUT_PREVIEW__;
// Its window is see-through: the app's own background (and its fade-in) must never paint.
if (preview) {
  for (const el of [document.documentElement, document.body]) {
    el.style.setProperty("background", "transparent", "important");
    el.style.setProperty("transition", "none", "important");
  }
}

installReducedMotion();
installReactive();

// Plain-browser preview (`npm run dev` outside Tauri), and the website's demo (`npm run build:demo`).
// Dead code in production builds.
if (!preview && (import.meta.env.DEV || import.meta.env.MODE === "demo") && !("__TAURI_INTERNALS__" in window)) {
  await import("./dev/mockIpc");
}
if (import.meta.env.DEV) assertMotionTokens();

if (!preview) installSounds();
if (!preview) watchPanels();

// Dev only (?gallery): every primitive in its states. Dead code in production builds.
const gallery = import.meta.env.DEV && new URLSearchParams(location.search).has("gallery") ? await import("./dev/GalleryRoot") : null;
// Dev only (?launchflow): the Play and Sessions launch-flow proposal, for review. Dead code in production builds.
const launchFlow = import.meta.env.DEV && new URLSearchParams(location.search).has("launchflow") ? await import("./dev/LaunchFlowPreview") : null;

await loadLastLang();

createRoot(document.getElementById("root")!).render(
  preview ? (
    <LayoutPreview data={preview} />
  ) : launchFlow ? (
    <launchFlow.LaunchFlowRoot />
  ) : gallery ? (
    <gallery.GalleryRoot />
  ) : (
    <StrictMode>
      <Boundary>
        <App />
      </Boundary>
    </StrictMode>
  ),
);

// After the first paint: tells a supervised start after an update that the UI is up (no-op otherwise).
if (!preview && !gallery) requestAnimationFrame(() => setTimeout(() => void api.updateUiMounted().catch(() => {}), 0));


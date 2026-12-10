// Dev only (menu-glass-frame.html): the real app on the fictional-data mock, for comparing the title
// bar's Menu pill with a QuickLiquid glass version. Not part of the shipped app: Vite builds index.html
// alone, and nothing in src/ imports this file.
//   ?glass           glass on the pill (else the shipped pill, untouched)
//   ?backdrop=busy   a patterned backdrop behind the title bar, so there is something to refract
// The glass lives on its own layer inside the pill, behind the label: the engine moves its host's
// children into a wrapper, and the pill's children belong to React.
import { LiquidGlassEngine, type LiquidGlassConfig } from "quick-liquid/core";
import "./menuglass.css";

const params = new URLSearchParams(location.search);
document.documentElement.dataset.menuGlass = params.has("glass") ? "glass" : "current";
if (params.get("backdrop") === "busy") document.documentElement.dataset.menuBackdrop = "busy";

/** Subtle: a little refraction at the rim, a restrained edge highlight, no colour fringes, no motion. */
const config = (): Partial<LiquidGlassConfig> => ({
  material: "thin",
  appearance: document.documentElement.dataset.theme === "light" ? "light" : "dark",
  borderRadius: 16,
  blur: 2,
  saturation: 1.2,
  refractionStrength: 5,
  bezelWidth: 6,
  chromaticAberration: 0,
  edgeHighlight: 0.35,
  specularStrength: 0.12,
  tintOpacity: 0.08,
  elevation: 0,
  noiseOpacity: 0,
  quality: "medium",
  hoverLighting: false,
  cursorTracking: false,
  dynamicLighting: false,
  parallax: false,
  inertia: false,
  respectPreferences: true,
});

if (params.has("glass")) {
  let pill: HTMLElement | null = null;
  let engine: LiquidGlassEngine | null = null;
  const attach = () => {
    const btn = document.querySelector<HTMLElement>(".hb-menu-btn");
    if (!btn || (btn === pill && btn.querySelector(".mg-glass"))) return;
    engine?.destroy();
    pill = btn;
    const layer = document.createElement("span");
    layer.className = "mg-glass";
    layer.setAttribute("aria-hidden", "true");
    btn.prepend(layer);
    engine = new LiquidGlassEngine(layer, config());
    (window as { __menuGlass?: LiquidGlassEngine }).__menuGlass = engine;
  };
  // The title bar mounts after the app's first render; stop watching once the pill has its glass.
  const watch = new MutationObserver(() => {
    attach();
    if (engine) watch.disconnect();
  });
  watch.observe(document.body, { childList: true, subtree: true });
  attach();
  // The theme can change in the app (title bar's sun/moon): rebuild the tint for it.
  new MutationObserver(() => engine?.setConfig(config())).observe(document.documentElement, { attributeFilter: ["data-theme"] });
}

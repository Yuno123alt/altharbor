// Clear Glass edge refraction: an SVG displacement map per glass surface, neutral in the centre and bending the
// backdrop inward across the rounded rim (ported from the approved design-preview example). Only used while
// <html data-material="glass">; the CSS reads it through --glass-lens and falls back to blur alone without it.
export type LensKind = "pill" | "menu" | "panel";

const KINDS: Record<LensKind, { bevel: number; scale: number; bottom?: number }> = {
  pill: { bevel: 12, scale: 20 },
  // A narrow bottom bevel so text under the open Menu is not smeared upward.
  menu: { bevel: 24, scale: 60, bottom: 11 },
  panel: { bevel: 22, scale: 38 },
};

const supported = typeof CSS !== "undefined" && CSS.supports("backdrop-filter", "url(#x) blur(1px)");
let defs: SVGDefsElement | null = null;
let next = 0;

function filterFor(id: string, scale: number) {
  if (!defs) {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("aria-hidden", "true");
    svg.style.cssText = "position:absolute;width:0;height:0;overflow:hidden";
    defs = document.createElementNS("http://www.w3.org/2000/svg", "defs");
    svg.append(defs);
    document.body.append(svg);
  }
  const f = document.createElementNS("http://www.w3.org/2000/svg", "filter");
  for (const [a, v] of Object.entries({ id, x: "0", y: "0", width: "100%", height: "100%", "color-interpolation-filters": "sRGB" })) f.setAttribute(a, v);
  // The map sits on neutral grey. In WebView2's backdrop-filter the image is missing on most frames, and a missing map
  // reads as R = G = 0: the whole backdrop shifted by half the scale (19 px on a panel), snapping back on the frames
  // where the map did draw. On grey, a missing map bends nothing.
  f.innerHTML = `<feFlood flood-color="rgb(128,128,128)" result="flat"/><feImage width="100%" height="100%" preserveAspectRatio="none" result="bend"/><feComposite in="bend" in2="flat" operator="over" result="map"/><feDisplacementMap in="SourceGraphic" in2="map" scale="${scale}" xChannelSelector="R" yChannelSelector="G"/>`;
  defs.append(f);
  return f;
}

/** The displacement map: R/G = 128 is no bend; across the bevel the backdrop is sampled from further inside. */
export function bevelMap(width: number, height: number, radius: number, bevelWidth: number, bottomBevel = bevelWidth) {
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext("2d")!;
  const px = ctx.createImageData(width, height);
  const halfX = width / 2 - radius, halfY = height / 2 - radius;
  const bevel = Math.min(bevelWidth, height / 2);
  for (let y = 0; y < height; y++) for (let x = 0; x < width; x++) {
    const dx = x + 0.5 - width / 2, dy = y + 0.5 - height / 2;
    const ex = Math.abs(dx) - halfX, ey = Math.abs(dy) - halfY;
    const nx = Math.max(ex, 0), ny = Math.max(ey, 0), corner = Math.hypot(nx, ny);
    const d = corner + Math.min(Math.max(ex, ey), 0) - radius;
    const nX = corner ? nx / corner : Number(ex > ey), nY = corner ? ny / corner : Number(ex <= ey);
    const bw = dy > 0 ? bevel + (Math.min(bottomBevel, bevel) - bevel) * nY : bevel;
    const s = d >= 0 || d <= -bw ? 0 : Math.sin((Math.PI * -d) / bw) ** 1.5;
    const i = (y * width + x) * 4;
    px.data[i] = 128 - Math.sign(dx) * nX * s * 118;
    px.data[i + 1] = 128 - Math.sign(dy) * nY * s * 118;
    px.data[i + 2] = 128;
    px.data[i + 3] = 255;
  }
  ctx.putImageData(px, 0, 0);
  return canvas.toDataURL();
}

const off = () => document.documentElement.dataset.material !== "glass" || matchMedia("(prefers-reduced-transparency: reduce), (forced-colors: active)").matches;

/** React ref callback factory (create once, at module level, so React keeps the same callback): gives the element its own lens while it is mounted. During a live resize the old
 * map stretches and is rebuilt once the size has held for 140 ms. */
export function lensRef(kind: LensKind) {
  return (el: HTMLElement | null) => {
    if (!el || !supported) return;
    const id = `glass-lens-${next++}`;
    const filter = filterFor(id, KINDS[kind].scale);
    let size = "", timer = 0;
    const build = () => {
      if (off() || !el.offsetWidth || !el.offsetHeight) return;
      const key = `${el.offsetWidth}x${el.offsetHeight}`;
      if (key === size) return;
      size = key;
      // A long settings list (a 1000×1050 px panel) re-filtered on every glow move took Performance presets to
      // 30 fps on integrated graphics; such panels keep blur and rim, and their controls carry the motion.
      if (kind === "panel" && el.offsetWidth * el.offsetHeight > 700_000) return void el.style.removeProperty("--glass-lens");
      const r = Math.min(parseFloat(getComputedStyle(el).borderTopLeftRadius) || 0, el.offsetWidth / 2, el.offsetHeight / 2);
      filter.querySelector("feImage")!.setAttribute("href", bevelMap(el.offsetWidth, el.offsetHeight, r, KINDS[kind].bevel, KINDS[kind].bottom));
      el.style.setProperty("--glass-lens", `url(#${id})`);
    };
    const observer = new ResizeObserver(() => {
      clearTimeout(timer);
      if (!size) build();
      else timer = window.setTimeout(build, 140);
    });
    observer.observe(el);
    // The material can be switched while mounted: build on the switch, never before.
    const material = new MutationObserver(build);
    material.observe(document.documentElement, { attributes: true, attributeFilter: ["data-material"] });
    return () => {
      clearTimeout(timer);
      observer.disconnect();
      material.disconnect();
      filter.remove();
      el.style.removeProperty("--glass-lens");
    };
  };
}

export const pillLens = lensRef("pill");
export const menuLens = lensRef("menu");
export const panelLens = lensRef("panel");

const PANELS = ".hb-panel, .panel, .hb-note, .empty";
// Lens only: large floating surfaces, and the preset cards (their glow and tilt come with the controls below).
const FLOATS = ".dlg, .acc-sheet, .drawer, .preset";

/** Gives every page panel its lens and the pointer glow, wherever a view renders one, so no view has to know.
 * Maps are only built while Clear Glass is on (see `off`). */
export function watchPanels() {
  if (!supported) return;
  const attached = new Map<Element, (() => void) | void>();
  const scan = () => {
    for (const el of document.querySelectorAll<HTMLElement>(`${PANELS}, ${FLOATS}`)) if (!attached.has(el)) attached.set(el, panelLens(el));
    for (const [el, cleanup] of attached) if (!el.isConnected) { cleanup?.(); attached.delete(el); }
  };
  let queued = 0;
  new MutationObserver(() => { if (!queued) queued = requestAnimationFrame(() => { queued = 0; scan(); }); })
    .observe(document.body, { childList: true, subtree: true });
  scan();

  // The cobalt glow follows the pointer, and the panel and the control under it tilt, each on its own: panels up to
  // 1.5°, cards and buttons 3°, icon keys 2.5°. The Menu tilts itself (Harbor.tsx) and Windows' caption keys never do.
  let panelLit: Lit = null, controlLit: Lit = null, frame = 0, last: PointerEvent | null = null;
  const update = () => {
    frame = 0;
    const e = last!;
    const still = e.pointerType === "touch" || "rm" in document.documentElement.dataset ||
      matchMedia("(prefers-reduced-motion: reduce)").matches || off();
    if (still) {
      settleAll();
      flattenAll();
      return;
    }
    const target = e.target as Element | null;
    // A popover or dialog above a lit surface (the open Menu over Play) takes the pointer: what is under it settles.
    const above = target?.closest?.(":popover-open, dialog[open]");
    if (above && panelLit && !panelLit.el.contains(above)) panelLit = follow(panelLit, null, null, () => 0);
    if (above && controlLit && !controlLit.el.contains(above)) controlLit = follow(controlLit, null, null, () => 0);
    const control = target?.closest?.<HTMLElement>(CONTROLS) ?? null;
    const found = target?.closest?.<HTMLElement>(TILT_PANELS) ?? null;
    // Over a modal's backdrop the event's target is the dialog itself: only its own box counts.
    const panel = found?.matches("dialog") && !within(found.getBoundingClientRect(), e) ? null : found;
    // The title bar's AltHarbor pill leans 3.5° at a near depth (320 px, clear-glass.css): its ends differ 2.6 % in size,
    // the Menu pill's (4° at 420 px, Harbor.tsx) 3.1 %.
    controlLit = follow(controlLit, control && !skip(control) ? control : null, e, (el) => (el.matches(".menu-item, #app-menu .hold-btn") ? 2 : el.matches(".app-menu-btn") ? 3.5 : el.offsetWidth < 64 ? 2.5 : 3));
    // Someone typing in a panel reads it steady; a field that merely has focus (Play focuses its destination) doesn't.
    const typing = panel?.contains(document.activeElement) && document.activeElement?.matches(EDITABLE) && performance.now() - typedAt < 1500;
    // Under a tilting control its surface all but holds still, so the two never add up past a control's tilt; a
    // dialog is the gentlest of all.
    const big = (el: HTMLElement) => (el.matches(".dlg") ? 1 : 1.5);
    // The AltHarbor menu tilts only its glass layer (clear-glass.css), never its items, so its 2° doesn't add to theirs.
    panelLit = follow(panelLit, panel && !skip(panel) ? panel : null, typing ? null : e, (el) => (el.matches("#app-menu") ? 2 : controlLit && el.contains(controlLit.el) ? big(el) / 3 : big(el)));
  };
  let typedAt = -Infinity;
  document.addEventListener("keydown", (e) => {
    if ((e.target as Element | null)?.matches?.(EDITABLE)) typedAt = performance.now();
  }, { capture: true, passive: true });
  document.addEventListener("pointermove", (e) => {
    last = e;
    if (!frame) frame = requestAnimationFrame(update);
  }, { passive: true });
  // Leaving the window or scrolling (the kept rectangles move) lets both settle.
  const settleAll = () => {
    if (frame) cancelAnimationFrame(frame);
    frame = 0;
    panelLit = follow(panelLit, null, null, () => 0);
    controlLit = follow(controlLit, null, null, () => 0);
  };
  document.addEventListener("pointerleave", settleAll);
  document.addEventListener("scroll", settleAll, { capture: true, passive: true });
  window.addEventListener("resize", settleAll, { passive: true });
}

type Lit = { el: HTMLElement; rect: DOMRect } | null;
const CONTROLS = ".btn, .wc, .app-menu-btn, .switch, .preset, .chip, .seg-group, .menu-item, .disclosure-summary";
// An open dialog tilts gently through its own rule (clear-glass.css), which keeps its open and close transitions;
// sheets and drawers stay still.
const TILT_PANELS = ".hb-panel, .panel, .hb-note, .empty, .dlg[open], #app-menu:popover-open";
const EDITABLE = "input, textarea, select, [contenteditable]";

/* The shown tilt eases toward its aim once a frame, here, as the Menu's does (Harbor.tsx followGlass), instead of by
   CSS transition. A transform transition restarted on every pointer move lagged or kept leaning the old way, and the
   surfaces whose own transition list dropped `transform` (page panels, primary buttons) jumped instead: a panel's aim
   falls to a third under a control, so the whole panel jerked each time the pointer crossed a button. */
type Angles = { rx: number; ry: number };
const aims = new Map<HTMLElement, Angles | null>(); // null: settle flat
const shownAngles = new Map<HTMLElement, Angles>();
let easeFrame = 0, easeTime = 0;

function aimTilt(el: HTMLElement, aim: Angles | null) {
  if (!aim && !shownAngles.has(el)) return void flatten(el);
  aims.set(el, aim);
  if (!easeFrame) {
    easeTime = performance.now();
    easeFrame = requestAnimationFrame(easeStep);
  }
}

function easeStep(time: number) {
  const dt = Math.max(0, Math.min(50, time - easeTime));
  easeTime = time;
  for (const [el, aim] of aims) {
    if (!el.isConnected) {
      aims.delete(el);
      shownAngles.delete(el);
      continue;
    }
    const now = shownAngles.get(el) ?? { rx: 0, ry: 0 };
    // About 30 ms behind the pointer while it moves; flat again in about 250 ms once it leaves.
    const k = 1 - Math.exp(-dt / (aim ? 30 : 55));
    const rx = aim?.rx ?? 0, ry = aim?.ry ?? 0;
    now.rx += (rx - now.rx) * k;
    now.ry += (ry - now.ry) * k;
    if (Math.abs(rx - now.rx) < 0.005 && Math.abs(ry - now.ry) < 0.005) {
      aims.delete(el);
      if (!aim) {
        flatten(el);
        continue;
      }
      now.rx = rx;
      now.ry = ry;
    }
    shownAngles.set(el, now);
    el.style.setProperty("--glass-rx", `${now.rx.toFixed(3)}deg`);
    el.style.setProperty("--glass-ry", `${now.ry.toFixed(3)}deg`);
  }
  easeFrame = aims.size ? requestAnimationFrame(easeStep) : 0;
}

function flatten(el: HTMLElement) {
  aims.delete(el);
  shownAngles.delete(el);
  el.style.removeProperty("--glass-rx");
  el.style.removeProperty("--glass-ry");
  delete el.dataset.glassTilt;
}

/** Reduced motion switched on mid-tilt: everything flat at once, no settle. */
function flattenAll() {
  for (const el of [...aims.keys(), ...shownAngles.keys()]) flatten(el);
}
// Overview's client cards are dragged to reorder and animate `transform` themselves; their buttons still tilt.
// An empty state inside a panel is part of that panel (no glass on glass).
const skip = (el: HTMLElement) => !!el.closest("#harbor-menu, .caption-btn") || el.matches(":disabled, [aria-disabled='true'], .home-grid > .tile, .dlg:not([open])") ||
  (el.matches(".empty") && !!el.parentElement?.closest(".panel, .hb-panel"));

/** Keeps the lit element while the pointer stays inside the rectangle it had when the pointer arrived (a tilted
 * edge then can't flicker the hover off), tilts it toward the pointer, and lets the last one settle flat. */
const within = (r: DOMRect, e: PointerEvent) => e.clientX >= r.left && e.clientX <= r.right && e.clientY >= r.top && e.clientY <= r.bottom;

function follow(lit: Lit, found: HTMLElement | null, e: PointerEvent | null, degrees: (el: HTMLElement) => number): Lit {
  const keep = e && lit && lit.el.isConnected && !skip(lit.el) && within(lit.rect, e);
  const next: Lit = keep ? lit : e && found ? (lit?.el === found ? lit : { el: found, rect: found.getBoundingClientRect() }) : null;
  if (lit && lit.el !== next?.el) {
    const el = lit.el;
    delete el.dataset.tilting;
    el.style.removeProperty("--glass-x");
    el.style.removeProperty("--glass-y");
    // The tilt rule stays until the element is flat again (aimTilt), so it settles instead of snapping.
    aimTilt(el, null);
  }
  if (!next || !e) return next;
  const { el, rect } = next;
  if (!rect.width || !rect.height) return null;
  const x = Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width));
  const y = Math.min(1, Math.max(0, (e.clientY - rect.top) / rect.height));
  const deg = degrees(el);
  el.dataset.glassTilt = "";
  el.dataset.tilting = "";
  el.style.setProperty("--glass-x", `${e.clientX - rect.left}px`);
  el.style.setProperty("--glass-y", `${e.clientY - rect.top}px`);
  aimTilt(el, { rx: (0.5 - y) * deg * 2, ry: (x - 0.5) * deg * 2 });
  return next;
}

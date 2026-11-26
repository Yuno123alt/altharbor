// The Harbor skin's frame (the default look; `altharbor.skin = "classic"` opts out): a Menu button in the title bar in place of the island, and a status bar
// of live readings. Only rendered with <html data-skin="harbor">. Words come from the catalogs (harbor.*).
import { useState, type KeyboardEvent, type PointerEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { api, type Instance } from "../api";
import { useBulk, useInstances } from "../data";
import { useActivityCollector } from "../features/harbor/activity";
import { isLive } from "../features/launch/Running";
import { isRtl, t } from "../i18n";
import { showWhatsNew } from "../features/whatsnew/WhatsNew";
import { useAvailableUpdate } from "../features/settings/UpdateBanner";
import { openUpdate } from "../features/update/UpdateDialog";
import { Popover, useAnchor } from "../ui/Popover";
import { Icon } from "../ui/Icon";
import { Segmented } from "../ui/controls";
import { prefersReducedMotion } from "../ui/motion";
import { writeStored } from "../ui/stored";
import { MATERIAL_KEY } from "./theme";
import { menuLens, pillLens } from "./glassLens";
import type { IslandLeaf, IslandModel } from "../ui/island/model";

/** Whether the Harbor skin is on (set once at start-up from localStorage, see main.tsx). */
export const harborSkin = () => document.documentElement.dataset.skin === "harbor";

type Tilt = { x: number; y: number; rx: number; ry: number };

/** Where the pointer puts `target`'s tilt, measured over `area` (by default the element handling the event); null when
 * nothing should tilt (touch, Harbor, reduced motion or transparency, forced colors). */
function aimGlass(event: PointerEvent, target: HTMLElement | null, degrees: number, area: Element = event.currentTarget, capped = false): Tilt | null {
  if (!target || event.pointerType === "touch" || document.documentElement.dataset.material !== "glass" ||
      prefersReducedMotion() || matchMedia("(prefers-reduced-motion: reduce), (prefers-reduced-transparency: reduce), (forced-colors: active)").matches) return null;
  const { left, top, width, height } = area.getBoundingClientRect();
  const x = Math.min(1, Math.max(0, (event.clientX - left) / width));
  const y = Math.min(1, Math.max(0, (event.clientY - top) / height));
  const dx = x * 2 - 1;
  const dy = y * 2 - 1;
  // The edge under the pointer dips away, as everywhere else in the app (glassLens.ts) and in the approved design; Menu
  // faces cap the diagonal so a corner leans no further than an edge.
  const angle = capped ? degrees / Math.max(1, Math.hypot(dx, dy)) : degrees;
  return { x: x * 100, y: y * 100, rx: -dy * angle, ry: dx * angle };
}

function writeGlass(target: HTMLElement, tilt: Tilt) {
  target.style.setProperty("--glass-x", `${tilt.x}%`);
  target.style.setProperty("--glass-y", `${tilt.y}%`);
  target.style.setProperty("--glass-rx", `${tilt.rx.toFixed(3)}deg`);
  target.style.setProperty("--glass-ry", `${tilt.ry.toFixed(3)}deg`);
}

function tiltMenuPill(event: PointerEvent) {
  const face = event.currentTarget.querySelector<HTMLElement>(".hb-menu-btn");
  followGlass(face, aimGlass(event, face, 4));
}

function settleGlass(target: HTMLElement | null) {
  if (!target) return;
  following.delete(target);
  shown.delete(target);
  delete target.dataset.tilting;
  for (const variable of ["--glass-x", "--glass-y", "--glass-rx", "--glass-ry"]) target.style.removeProperty(variable);
}

/* Inside the Menu the glass follows the pointer here, once a frame, instead of by CSS transition. Every pointer move
   restarted the transitions, and in WebView2 a restarted transition held its start value: the tiles and footer
   controls stood still while the pointer moved and only caught up once it stopped (MENU-TILT.md). */
const following = new Map<HTMLElement, Tilt | null>(); // aim; null = settle flat
const shown = new Map<HTMLElement, Tilt>();
let followFrame = 0;
let followTime = 0;

function followGlass(target: HTMLElement | null, tilt: Tilt | null) {
  if (!target) return;
  if (!tilt && !shown.has(target)) {
    following.delete(target);
    delete target.dataset.tilting;
    return;
  }
  if (tilt) target.dataset.tilting = "";
  else delete target.dataset.tilting;
  following.set(target, tilt);
  if (!followFrame) {
    followTime = performance.now();
    followFrame = requestAnimationFrame(followStep);
  }
}

function followStep(time: number) {
  const dt = Math.max(0, Math.min(50, time - followTime));
  followTime = time;
  for (const [el, aim] of following) {
    const now = shown.get(el) ?? { x: aim?.x ?? 50, y: aim?.y ?? 50, rx: 0, ry: 0 };
    // About 30 ms behind the pointer while it moves; flat again in about 250 ms once it leaves (the old settle).
    const k = 1 - Math.exp(-dt / (aim ? 30 : 55));
    const rx = aim?.rx ?? 0, ry = aim?.ry ?? 0;
    now.rx += (rx - now.rx) * k;
    now.ry += (ry - now.ry) * k;
    if (aim) {
      now.x = aim.x;
      now.y = aim.y;
    }
    const done = Math.abs(rx - now.rx) < 0.005 && Math.abs(ry - now.ry) < 0.005;
    if (done && !aim) {
      settleGlass(el);
      continue;
    }
    if (done) {
      now.rx = rx;
      now.ry = ry;
      following.delete(el);
    }
    shown.set(el, now);
    writeGlass(el, now);
  }
  followFrame = following.size ? requestAnimationFrame(followStep) : 0;
}

/** Flat at once: everything in the Menu (and the Menu itself), when it closes or the style changes. */
function dropMenuGlass(menu: HTMLElement | null) {
  if (menu) for (const el of new Set([...following.keys(), ...shown.keys()])) if (menu.contains(el)) settleGlass(el);
}

function tiltMenuControl(event: PointerEvent) {
  const face = event.currentTarget.querySelector<HTMLElement>(":scope > .hb-tile, :scope > .hb-link > .hb-menu-face");
  followGlass(face, aimGlass(event, face, 4, event.currentTarget, true));
}

/** The Harbor / Clear Glass switch: the option under the pointer tilts on its own, and the other settles. */
function tiltMenuOption(event: PointerEvent) {
  const option = (event.target as Element).closest<HTMLElement>(".seg");
  const face = option?.querySelector<HTMLElement>(".hb-menu-face") ?? null;
  event.currentTarget.querySelectorAll<HTMLElement>(".hb-menu-face").forEach((el) => el !== face && followGlass(el, null));
  if (option) followGlass(face, aimGlass(event, face, 3, option, true));
}

function settleMenuOptions(event: PointerEvent) {
  event.currentTarget.querySelectorAll<HTMLElement>(".hb-menu-face").forEach((el) => followGlass(el, null));
}

function settleMenuControl(event: PointerEvent) {
  followGlass(event.currentTarget.querySelector<HTMLElement>(":scope > .hb-tile, :scope > .hb-link > .hb-menu-face"), null);
}

/** One place in the menu: a tile that goes there and closes the menu. */
function Tile({ leaf, small }: { leaf: IslandLeaf; small?: boolean }) {
  return (
    <div className="hb-tile-hit" title={leaf.shortcut ? `${leaf.label} (${leaf.shortcut})` : undefined}
      onPointerMove={tiltMenuControl} onPointerLeave={settleMenuControl}
      // Clear Glass tilts the tile and leaves the pointer to this steady box (clear-glass.css): a click here is the tile's.
      onClick={(e) => e.target === e.currentTarget && e.currentTarget.querySelector("button")?.click()}>
      <button
        type="button"
        className={small ? "hb-tile hb-tile-sm" : "hb-tile"}
        aria-current={leaf.current ? "page" : undefined}
        title={leaf.shortcut ? `${leaf.label} (${leaf.shortcut})` : undefined}
        onClick={(e) => {
          e.currentTarget.closest<HTMLElement>("[popover]")?.hidePopover();
          leaf.onSelect();
        }}
      >
        <Icon name={leaf.icon} size={small ? 16 : 18} />
        <span className="truncate">{leaf.label}</span>
        {leaf.count !== undefined && <span className="hb-tile-count">{leaf.count}</span>}
      </button>
    </div>
  );
}

/** The Harbor skin's navigation: one Menu button in the middle of the title bar that opens the pages
 * (and Settings) and the tools. Esc or a click outside closes it (a popover); arrows move between tiles. */
export function HarborMenu({ model }: { model: IslandModel }) {
  const anchor = useAnchor();
  const [open, setOpen] = useState(false);
  const [material, setMaterial] = useState<"harbor" | "glass">(() =>
    document.documentElement.dataset.material === "glass" ? "glass" : "harbor");
  const tools = model.groups.find((g) => g.id === "tools");
  const settings = model.groups.find((g) => g.id === "settings");
  const settingsLeaf: IslandLeaf | undefined = settings && {
    id: settings.id,
    icon: settings.icon,
    label: settings.label,
    current: settings.children.some((c) => c.current),
    // Opens Settings where it was left (its current area, else the first).
    onSelect: () => (settings.children.find((c) => c.current) ?? settings.children[0])?.onSelect(),
  };
  const id = "harbor-menu";
  const current = [...model.main, ...(tools?.children ?? []), ...(settingsLeaf ? [settingsLeaf] : [])].find((l) => l.current);
  return (
    <>
      {/* The leaning pill uncovers about a pixel of this flat box at the end under the pointer: a press there must
          open the Menu, not start a window drag (the title bar is a drag region). */}
      <div className="hb-menu-anchor" style={anchor.style} data-tauri-drag-region="false"
        onPointerMove={tiltMenuPill}
        onPointerLeave={(e) => followGlass(e.currentTarget.querySelector<HTMLElement>(".hb-menu-btn"), null)}
        onClick={(e) => {
          const pill = e.target === e.currentTarget ? e.currentTarget.querySelector<HTMLElement>(".hb-menu-btn") : null;
          // Focused first, as a press on it would be, so Escape hands focus back to the pill.
          pill?.focus();
          pill?.click();
        }}>
        <button
          type="button"
          ref={pillLens}
          className="hb-menu-btn"
          popoverTarget={id}
          aria-expanded={open}
          aria-haspopup="dialog"
          data-tauri-drag-region="false"
        >
          <Icon name="grid" size={16} />
          <span>{t("harbor.menu.label")}</span>
          {current && <span className="hb-menu-where">· {current.label}</span>}
          <Icon name="chevron" size={14} className={open ? "rotate-180" : undefined} />
        </button>
      </div>
      <Popover id={id} anchor={anchor.name} role="dialog" label={t("harbor.menu.label")} className="hb-menu" style={{ positionArea: "block-end center" }} onToggle={(o) => {
        setOpen(o);
        if (!o) dropMenuGlass(document.getElementById(id));
        if (o) requestAnimationFrame(() => (document.querySelector<HTMLElement>(`#${id} .hb-tile[aria-current="page"]`) ?? document.querySelector<HTMLElement>(`#${id} .hb-tile`))?.focus());
      }}>
        <div className="hb-menu-body" ref={popoverLens} onKeyDown={(e) => rovingGrid(e)}
          // One even lean for the glass and visible content, so crossing a tile boundary never changes it abruptly.
          // The tiles and footer controls add their own local tilt.
          onPointerMove={(e) => {
            aimLean(e.currentTarget);
            const menu = e.currentTarget.parentElement;
            followGlass(menu, aimGlass(e, menu, 1, e.currentTarget, true));
          }}
          onPointerLeave={(e) => followGlass(e.currentTarget.parentElement, null)}>
          <div className="hb-menu-head">
            <h2>{t("harbor.menu.navigate")}</h2>
            <kbd>Esc</kbd>
          </div>
          <div className="hb-tiles">
            {model.main.map((l) => <Tile key={l.id} leaf={l} />)}
            {settingsLeaf && <Tile leaf={settingsLeaf} />}
          </div>
          {tools && (
            <>
              <h2 className="hb-menu-sub">{tools.label}</h2>
              <div className="hb-tiles">
                {tools.children.map((l) => <Tile key={l.id} leaf={l} small />)}
              </div>
            </>
          )}
          <div className="hb-menu-material">
            <div className="hb-menu-control-hit" onPointerMove={tiltMenuOption} onPointerLeave={settleMenuOptions}>
              <Segmented
                label={t("settings.section.appearance")}
                value={material}
                options={[
                  { value: "harbor", label: <span className="hb-menu-face">Harbor</span> },
                  { value: "glass", label: <span className="hb-menu-face">Clear Glass</span> },
                ]}
                onChange={(next) => {
                  setMaterial(next);
                  dropMenuGlass(document.getElementById(id));
                  if (next === "glass") document.documentElement.dataset.material = next;
                  else delete document.documentElement.dataset.material;
                  writeStored(MATERIAL_KEY, next === "glass" ? next : null);
                }}
              />
            </div>
          </div>
          <div className="hb-menu-foot">
            <div className="hb-menu-control-hit" onPointerMove={tiltMenuControl} onPointerLeave={settleMenuControl}>
              <button
                type="button"
                className="hb-link"
                onClick={(e) => {
                  e.currentTarget.closest<HTMLElement>("[popover]")?.hidePopover();
                  showWhatsNew();
                }}
              >
                <span className="hb-menu-face">{t("whatsNew.settingsLabel")}</span>
              </button>
            </div>
            <span className="hb-faint">{t("harbor.menu.close")}</span>
          </div>
        </div>
      </Popover>
    </>
  );
}

/** Gives each piece of the Menu that leans with its glass the offset from its centre to the Menu's (--lean-dx/dy), so
 * all of them turn about one point (clear-glass.css). Layout offsets, untouched by the tilt; redone when the Menu's
 * size or scroll changes. */
function aimLean(body: HTMLElement) {
  const menu = body.parentElement;
  if (!menu) return;
  const key = `${menu.offsetWidth}x${menu.offsetHeight}x${body.scrollTop}`;
  if (menu.dataset.lean === key) return;
  menu.dataset.lean = key;
  for (const el of menu.querySelectorAll<HTMLElement>(".hb-menu-head, .hb-menu-sub, .hb-menu-foot > .hb-faint, .hb-tile-hit > .hb-tile, .hb-menu-face, .hb-menu-material .seg-group")) {
    let x = 0, y = 0;
    for (let n: HTMLElement | null = el; n && n !== menu; n = n.offsetParent as HTMLElement | null) {
      x += n.offsetLeft;
      y += n.offsetTop;
    }
    el.style.setProperty("--lean-dx", `${menu.offsetWidth / 2 - (x + el.offsetWidth / 2)}px`);
    el.style.setProperty("--lean-dy", `${menu.offsetHeight / 2 - (y - body.scrollTop + el.offsetHeight / 2)}px`);
  }
}

// The lens belongs on the popover itself (the surface with the backdrop filter); Popover takes no ref.
const popoverLens = (el: HTMLElement | null) => menuLens(el?.parentElement ?? null);

/** Arrow keys move between the menu's tiles in reading order (Tab still works as usual). */
function rovingGrid(e: KeyboardEvent<HTMLElement>) {
  const step = { ArrowRight: 1, ArrowDown: 3, ArrowLeft: -1, ArrowUp: -3 }[e.key];
  if (!step) return;
  const tiles = [...e.currentTarget.querySelectorAll<HTMLElement>(".hb-tile")];
  const at = tiles.indexOf(document.activeElement as HTMLElement);
  if (at < 0) return;
  e.preventDefault();
  const dir = isRtl() && Math.abs(step) === 1 ? -step : step;
  tiles[Math.min(tiles.length - 1, Math.max(0, at + dir))]?.focus();
}


const gb = (mb: number) => (mb / 1024).toFixed(1);

/** Live CPU, memory and clients, from the same 2 s resource reading as Lab. Never invented: while no
 * reading has come in it says so. */
export function HarborStatus({ instances, onSessions }: { instances: Instance[]; onSessions: () => void }) {
  const status = useQuery({ queryKey: ["resources-status"], queryFn: api.resourcesStatus, refetchInterval: 2000 });
  const s = status.data?.latest?.system;
  const running = instances.filter(isLive).length;
  const offer = useAvailableUpdate();
  // Sessions' activity log is gathered here, so it covers every view (undefined until first read).
  useActivityCollector(useInstances().data, status.data ? status.data.gate : undefined, useBulk().data);
  return (
    <footer className="harbor-status" aria-label={t("harbor.status.label")}>
      {s ? (
        <>
          {/* CPU and RAM stay as written in every language, as in Lab. A missing CPU reading is "unavailable", never 0. */}
          <span>
            CPU <b>{s.cpuPct === null ? t("harbor.status.unavailable") : `${Math.round(s.cpuPct)}%`}</b>
          </span>
          <span className="harbor-status-sep" aria-hidden="true" />
          <span>
            RAM <b>{gb(s.totalMb - s.availableMb)} / {gb(s.totalMb)} GB</b>
          </span>
        </>
      ) : (
        <span>{status.isError ? t("harbor.status.unavailable") : t("harbor.status.reading")}</span>
      )}
      <span className="harbor-status-sep" aria-hidden="true" />
      {/* The client count and a paused queue are the ways into Sessions, where both are in full. */}
      <button type="button" className="harbor-status-link" onClick={onSessions}>
        {t("harbor.status.running", { count: running })}
      </button>
      {status.data?.gate && (
        <>
          <span className="harbor-status-sep" aria-hidden="true" />
          <button type="button" className="harbor-status-link" data-tone="warn" onClick={onSessions}>
            {t("harbor.status.paused", { reason: status.data.gate })}
          </button>
        </>
      )}
      {offer && (
        <>
          <span className="harbor-status-sep" aria-hidden="true" />
          <button type="button" className="harbor-status-update" onClick={openUpdate}>
            <Icon name="download" size={14} />
            {t("update.availableVersion", { version: offer })}
          </button>
        </>
      )}
    </footer>
  );
}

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

/** Tilts `target` toward the pointer, measured over `area` (by default the element handling the event). */
function tiltGlass(event: PointerEvent, target: HTMLElement | null, degrees: number, area: Element = event.currentTarget) {
  if (!target || event.pointerType === "touch" || document.documentElement.dataset.material !== "glass" ||
      prefersReducedMotion() || matchMedia("(prefers-reduced-motion: reduce), (prefers-reduced-transparency: reduce), (forced-colors: active)").matches) return;
  const { left, top, width, height } = area.getBoundingClientRect();
  const x = Math.min(1, Math.max(0, (event.clientX - left) / width));
  const y = Math.min(1, Math.max(0, (event.clientY - top) / height));
  target.style.setProperty("--glass-x", `${x * 100}%`);
  target.style.setProperty("--glass-y", `${y * 100}%`);
  target.style.setProperty("--glass-rx", `${(0.5 - y) * degrees * 2}deg`);
  target.style.setProperty("--glass-ry", `${(x - 0.5) * degrees * 2}deg`);
  target.dataset.tilting = "";
}

function settleGlass(target: HTMLElement | null) {
  if (!target) return;
  delete target.dataset.tilting;
  for (const variable of ["--glass-x", "--glass-y", "--glass-rx", "--glass-ry"]) target.style.removeProperty(variable);
}

function tiltMenuControl(event: PointerEvent) {
  const control = event.currentTarget.firstElementChild;
  if (control instanceof HTMLElement) tiltGlass(event, control, 2);
}

/** The Harbor / Clear Glass switch: the option under the pointer tilts on its own, and the other settles. */
function tiltMenuOption(event: PointerEvent) {
  const option = (event.target as Element).closest<HTMLElement>(".seg");
  event.currentTarget.querySelectorAll<HTMLElement>(".seg[data-tilting]").forEach((el) => el !== option && settleGlass(el));
  if (option) tiltGlass(event, option, 3, option);
}

function settleMenuOptions(event: PointerEvent) {
  event.currentTarget.querySelectorAll<HTMLElement>(".seg[data-tilting]").forEach(settleGlass);
}

function settleMenuControl(event: PointerEvent) {
  const control = event.currentTarget.firstElementChild;
  if (control instanceof HTMLElement) settleGlass(control);
}

/** One place in the menu: a tile that goes there and closes the menu. */
function Tile({ leaf, small }: { leaf: IslandLeaf; small?: boolean }) {
  return (
    <div className="hb-tile-hit" onPointerMove={tiltMenuControl} onPointerLeave={settleMenuControl}>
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
      <div className="hb-menu-anchor" style={anchor.style}
        onPointerMove={(e) => tiltGlass(e, e.currentTarget.firstElementChild as HTMLElement, 4)}
        onPointerLeave={(e) => settleGlass(e.currentTarget.firstElementChild as HTMLElement)}>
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
        if (!o) {
          const menu = document.getElementById(id);
          settleGlass(menu);
          menu?.querySelectorAll<HTMLElement>("[data-tilting]").forEach(settleGlass);
        }
        if (o) requestAnimationFrame(() => (document.querySelector<HTMLElement>(`#${id} .hb-tile[aria-current="page"]`) ?? document.querySelector<HTMLElement>(`#${id} .hb-tile`))?.focus());
      }}>
        <div ref={popoverLens} onKeyDown={(e) => rovingGrid(e)}
          // Over one of its tiles or controls (which tilt themselves) the menu leans only a little, so the two don't add up.
          onPointerMove={(e) => tiltGlass(e, e.currentTarget.parentElement, (e.target as Element).closest(".hb-tile-hit, .hb-menu-control-hit") ? 1 : 3)}
          onPointerLeave={(e) => settleGlass(e.currentTarget.parentElement)}>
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
                options={[{ value: "harbor", label: "Harbor" }, { value: "glass", label: "Clear Glass" }]}
                onChange={(next) => {
                  setMaterial(next);
                  settleGlass(document.getElementById(id));
                  document.querySelectorAll<HTMLElement>(`#${id} .seg[data-tilting]`).forEach(settleGlass);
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
                {t("whatsNew.settingsLabel")}
              </button>
            </div>
            <span className="hb-faint">{t("harbor.menu.close")}</span>
          </div>
        </div>
      </Popover>
    </>
  );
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

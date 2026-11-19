// The Harbor skin's frame (the default look; `altharbor.skin = "classic"` opts out): a Menu button in the title bar in place of the island, and a status bar
// of live readings. Only rendered with <html data-skin="harbor">. Words come from the catalogs (harbor.*).
import { useState, type KeyboardEvent } from "react";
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
import type { IslandLeaf, IslandModel } from "../ui/island/model";

/** Whether the Harbor skin is on (set once at start-up from localStorage, see main.tsx). */
export const harborSkin = () => document.documentElement.dataset.skin === "harbor";

/** One place in the menu: a tile that goes there and closes the menu. */
function Tile({ leaf, small }: { leaf: IslandLeaf; small?: boolean }) {
  return (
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
  );
}

/** The Harbor skin's navigation: one Menu button in the middle of the title bar that opens the pages
 * (and Settings) and the tools. Esc or a click outside closes it (a popover); arrows move between tiles. */
export function HarborMenu({ model }: { model: IslandModel }) {
  const anchor = useAnchor();
  const [open, setOpen] = useState(false);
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
      <button
        type="button"
        className="hb-menu-btn"
        popoverTarget={id}
        aria-expanded={open}
        aria-haspopup="dialog"
        style={anchor.style}
        data-tauri-drag-region="false"
      >
        <Icon name="grid" size={16} />
        <span>{t("harbor.menu.label")}</span>
        {current && <span className="hb-menu-where">· {current.label}</span>}
        <Icon name="chevron" size={14} className={open ? "rotate-180" : undefined} />
      </button>
      <Popover id={id} anchor={anchor.name} role="dialog" label={t("harbor.menu.label")} className="hb-menu" style={{ positionArea: "block-end center" }} onToggle={(o) => {
        setOpen(o);
        if (o) requestAnimationFrame(() => (document.querySelector<HTMLElement>(`#${id} .hb-tile[aria-current="page"]`) ?? document.querySelector<HTMLElement>(`#${id} .hb-tile`))?.focus());
      }}>
        <div onKeyDown={(e) => rovingGrid(e)}>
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
          <div className="hb-menu-foot">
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
            <span className="hb-faint">{t("harbor.menu.close")}</span>
          </div>
        </div>
      </Popover>
    </>
  );
}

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

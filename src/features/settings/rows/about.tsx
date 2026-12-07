import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { openUrl } from "@tauri-apps/plugin-opener";
import { api } from "../../../api";
import { qk } from "../../../data";
import { t } from "../../../i18n";
import { Button } from "../../../ui/Button";
import { Switch } from "../../../ui/controls";
import { DonateDialog } from "../../donate/DonateDialog";
import { DISCORD_INVITE, SHOW_UPSTREAM_LINKS } from "../../donate/links";
import { ActionButton } from "../kit/ActionButton";
import { useRow } from "../kit/rowError";
import { SettingRow } from "../kit/SettingRow";
import { unhideUpdate } from "../UpdateBanner";
import { showWhatsNew } from "../../whatsnew/WhatsNew";
import { Input } from "../../../ui/Field";
import { checkNow, openUpdate, useUpdateState } from "../../update/UpdateDialog";
import { statusDetail } from "../robloxStatus";

const RELEASES = "https://github.com/inspectsoftware/RoALT/releases";

/** Check now (and what it found) beside the switch for the background checks. A found update shows
 * in the island again, even one Later hid. */
function SelfUpdate() {
  const row = useRow();
  const qc = useQueryClient();
  const [busy, setBusy] = useState(false);
  async function check() {
    setBusy(true);
    row.setError(null);
    row.setResult(null);
    try {
      // A newer release opens the update dialog at once (checkNow); the row keeps the outcome.
      const found = await checkNow(qc);
      unhideUpdate();
      void qc.invalidateQueries({ queryKey: qk.appUpdate });
      row.setResult(found ? t("settings.updateAvailable", { version: found }) : t("settings.upToDate"));
    } catch (e) {
      row.fail(e);
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      <ActionButton busy={busy} label={t("settings.checkNow")} busyLabel={t("settings.checking")} onRun={() => void check()} />
      <Switch label={t("settings.selfUpdate")} checked={row.ctx.s.selfUpdate} onChange={(selfUpdate) => void row.write({ selfUpdate })} describedBy={row.describedBy} />
    </>
  );
}

/** Automatic installation works through the checks: with them off it is off too (and disabled). */
function AutoInstall() {
  const row = useRow();
  const s = row.ctx.s;
  return (
    <Switch
      label={t("settings.autoInstall")}
      checked={s.selfUpdate && s.autoInstall}
      disabled={!s.selfUpdate}
      onChange={(autoInstall) => void row.write({ autoInstall })}
      describedBy={row.describedBy}
    />
  );
}

/** Asks Roblox's status page when pressed, and says what it answered. */
function RobloxStatusCheck() {
  const row = useRow();
  const [busy, setBusy] = useState(false);
  function check() {
    setBusy(true);
    row.setError(null);
    row.setResult(null);
    api
      .robloxStatusCheck()
      .then((s) => {
        const detail = statusDetail(s);
        row.setResult(s.operational && !detail ? t("settings.robloxStatusUp") : t("settings.robloxStatusDown", { status: s.overall, detail }));
      }, row.fail)
      .finally(() => setBusy(false));
  }
  // Not disabled while busy: that would drop the keyboard focus.
  return (
    <Button size="md" busy={busy} aria-describedby={row.describedBy} onClick={() => !busy && check()}>
      {t("settings.robloxStatusCheck")}
    </Button>
  );
}

export function RobloxStatusRow() {
  return (
    <SettingRow id="robloxStatus">
      <RobloxStatusCheck />
    </SettingRow>
  );
}

export function AutoInstallRow() {
  return (
    <SettingRow id="autoInstall">
      <AutoInstall />
    </SettingRow>
  );
}

export function SelfUpdateRow() {
  return (
    <SettingRow id="selfUpdate">
      <SelfUpdate />
      <UpdateToken />
    </SettingRow>
  );
}

/** The release channel's read-only token: written once, stored encrypted on this PC, never shown again.
 * Hidden while this build has no release channel (there is nothing it could be used for). */
function UpdateToken() {
  const row = useRow();
  const st = useUpdateState();
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);
  const live = st?.state === "available" || st?.state === "downloading" || st?.state === "ready" || st?.state === "failed";
  if (!st || st.state === "notConfigured") return null;
  async function run(f: () => Promise<void>, done: string) {
    setBusy(true);
    row.setError(null);
    try {
      await f();
      setToken("");
      row.setResult(done);
    } catch (e) {
      row.fail(e);
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="flex flex-wrap items-center gap-2 basis-full">
      {live && (
        <Button size="md" icon="download" onClick={openUpdate}>
          {t("update.view")}
        </Button>
      )}
      <Input
        type="password"
        autoComplete="off"
        spellCheck={false}
        className="min-w-0 flex-1"
        style={{ minWidth: "16ch" }}
        aria-label={t("update.token.label")}
        placeholder={t("update.token.label")}
        value={token}
        onChange={(e) => setToken(e.target.value)}
      />
      <Button size="md" busy={busy} disabled={!token.trim()} onClick={() => void run(() => api.selfUpdateTokenSet(token), t("update.token.saved"))}>
        {t("update.token.save")}
      </Button>
      <Button size="md" disabled={busy} onClick={() => void run(api.selfUpdateTokenClear, t("update.token.forgotten"))}>
        {t("update.token.forget")}
      </Button>
    </div>
  );
}

function Releases() {
  const row = useRow();
  if (!SHOW_UPSTREAM_LINKS) return <span className="text-fg-3">Fork of RoALT by inspectsoftware (MIT). Releases are private.</span>;
  return (
    <Button size="md" iconEnd="external" aria-describedby={row.describedBy} onClick={() => openUrl(RELEASES).catch(row.fail)}>
      {t("settings.openReleases")}
    </Button>
  );
}

/** AltHarbor's own version: the one place it shows. */
export function VersionRow() {
  const version = import.meta.env.APP_VERSION;
  return (
    <SettingRow id="version" name={`AltHarbor ${version}`} title={<span className="set-label">AltHarbor <span className="mono">{version}</span></span>}>
      <Releases />
    </SettingRow>
  );
}

/** Settings → What's new: the release notes again, whenever asked for. */
export function WhatsNewRow() {
  return (
    <SettingRow id="whatsNew">
      <WhatsNewButton />
    </SettingRow>
  );
}
function WhatsNewButton() {
  const row = useRow();
  return (
    <Button size="md" aria-describedby={row.describedBy} onClick={showWhatsNew}>
      {t("whatsNew.show")}
    </Button>
  );
}

function Support() {
  const row = useRow();
  const [donating, setDonating] = useState(false);
  if (!SHOW_UPSTREAM_LINKS) return null;
  return (
    <>
      <Button size="md" iconEnd="external" onClick={() => openUrl(DISCORD_INVITE).catch(row.fail)}>{t("app.joinDiscord")}</Button>
      <Button size="md" icon="heart" onClick={() => setDonating(true)}>{t("donate.button")}</Button>
      <DonateDialog open={donating} onClose={() => setDonating(false)} />
    </>
  );
}

export function SupportRow() {
  return (
    <SettingRow id="support" title={<span className="set-label">{t("donate.title")}</span>}>
      <Support />
    </SettingRow>
  );
}

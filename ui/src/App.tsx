import { useCallback, useEffect, useMemo, useState } from "react";
import { api, DriveConfig, DriveView, HubStatus, on, PlatformInfo, SettingsView, Transfer, UpdateInfo } from "./api";
import { I18n, resolveLang, translator } from "./i18n";
import { IconDrive, IconFiles, IconSettings, IconTerminal, IconTransfer } from "./icons";
import DriveList from "./DriveList";
import DriveWizard from "./DriveWizard";
import Files from "./Files";
import Console from "./Console";
import Transfers from "./Transfers";
import SettingsPage from "./Settings";
import { ConsentDialog, UpdateDialog } from "./FlowHub";
import { applyTheme, applyZoom, loadTheme, loadZoom, stepZoom, Theme } from "./prefs";

type Page = "drives" | "files" | "transfers" | "console" | "settings";

export default function App() {
  const [page, setPage] = useState<Page>("drives");
  const [drives, setDrives] = useState<DriveView[]>([]);
  const [transfers, setTransfers] = useState<Transfer[]>([]);
  const [info, setInfo] = useState<PlatformInfo | null>(null);
  const [settings, setSettings] = useState<SettingsView | null>(null);
  const [wizard, setWizard] = useState<{ edit: DriveConfig | null } | null>(null);
  // The console keeps its sessions while other pages are shown.
  const [consoleOpened, setConsoleOpened] = useState(false);
  const [consoles, setConsoles] = useState(0);
  // Jump targets from the drive cards.
  const [filesDrive, setFilesDrive] = useState<string | null>(null);
  const [consoleReq, setConsoleReq] = useState<{ driveId: string; n: number } | null>(null);
  const [theme, setTheme] = useState<Theme>(loadTheme);
  const [zoom, setZoom] = useState<number>(loadZoom);
  // FlowHub: ask once, then the update check (only when agreed).
  const [hub, setHub] = useState<HubStatus | null>(null);
  const [update, setUpdate] = useState<UpdateInfo | null>(null);

  const lang = resolveLang(settings?.language ?? "auto");
  const t = useMemo(() => translator(lang), [lang]);

  const refresh = useCallback(() => {
    api.listDrives().then(setDrives).catch(console.error);
  }, []);
  const refreshTransfers = useCallback(() => {
    api.transfers().then(setTransfers).catch(console.error);
  }, []);

  useEffect(() => {
    api.platformInfo().then(setInfo);
    api.getSettings().then(setSettings);
    refresh();
    refreshTransfers();
    const subs = [on("drives-changed", refresh), on("drives-tick", refresh), on("transfer", refreshTransfers)];
    return () => {
      subs.forEach((p) => p.then((u) => u()));
    };
  }, [refresh, refreshTransfers]);

  useEffect(() => {
    api.hubStatus().then(setHub).catch(console.error);
  }, []);
  // Runs once the user has answered (or had answered before). Does nothing when switched off.
  const hubAnswered = hub !== null && !hub.needsConsent;
  useEffect(() => {
    if (!hubAnswered) return;
    api
      .hubStartup()
      .then((r) => r.kind === "update" && setUpdate(r.update))
      .catch(console.error);
  }, [hubAnswered]);

  useEffect(() => {
    document.documentElement.lang = lang;
  }, [lang]);
  useEffect(() => applyTheme(theme), [theme]);
  useEffect(() => {
    applyZoom(zoom);
  }, [zoom]);

  // Ctrl + / Ctrl − / Ctrl 0: zoom the whole window.
  useEffect(() => {
    const h = (e: KeyboardEvent) => {
      if (!e.ctrlKey || e.altKey) return;
      if (e.key === "=" || e.key === "+") setZoom((z) => stepZoom(z, 1));
      else if (e.key === "-" || e.key === "_") setZoom((z) => stepZoom(z, -1));
      else if (e.key === "0") setZoom(1);
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, []);

  useEffect(() => {
    if (page === "console") setConsoleOpened(true);
  }, [page]);

  // Files still on their way (one per file, even if saved several times).
  const running = transfers.filter((x) => x.state !== "done" && x.state !== "failed");
  const active = new Set(running.map((x) => `${x.driveId}:${x.direction}:${x.path}`)).size;
  const runSize = running.reduce((a, x) => a + x.size, 0);
  const runSent = running.reduce((a, x) => a + Math.min(x.sent, x.size), 0);
  const connected = drives.filter((d) => d.state === "connected").length;
  if (!info) return null;

  const nav = (p: Page, icon: React.ReactNode, label: string, extra?: React.ReactNode) => (
    <button className={page === p ? "active" : ""} onClick={() => setPage(p)} title={label}>
      {icon} <span className="label">{label}</span>
      {extra}
    </button>
  );

  return (
    <I18n.Provider value={t}>
      <div className={`app os-${info.os}`}>
        <aside className="sidebar">
          <div className="brand">
            <img src="/icon.png" alt="" />
            <div>
              <b>FlowDrive</b>
              <small>{t("brand.sub")}</small>
            </div>
          </div>
          <nav>
            {nav("drives", <IconDrive />, t("nav.drives"), <span className="count">{drives.length || ""}</span>)}
            {nav("files", <IconFiles />, t("nav.files"))}
            {nav("transfers", <IconTransfer />, t("nav.transfers"), active > 0 && <span className="count pill">{active}</span>)}
            {nav("console", <IconTerminal />, t("nav.console"), consoles > 0 && <span className="count live">● {consoles}</span>)}
            <div className="nav-sep" />
            {nav("settings", <IconSettings />, t("nav.settings"))}
          </nav>
          <button className="side-status" onClick={() => setPage(active > 0 ? "transfers" : "drives")}>
            <span className="line">
              <span className={`dot ${connected ? "ok" : ""}`} /> {t("side.connected")} <b>{connected}/{drives.length}</b>
            </span>
            <span className="line">
              <IconTransfer size={13} /> {t("side.active")} <b>{active}</b>
            </span>
            {active > 0 && (
              <div className="bar">
                <div style={{ width: `${runSize ? Math.round((runSent / runSize) * 100) : 0}%` }} />
              </div>
            )}
          </button>
          <div className="sidebar-foot">v{settings?.version}</div>
        </aside>
        <main className="content">
          {page === "drives" && (
            <DriveList
              drives={drives}
              info={info}
              onAdd={() => setWizard({ edit: null })}
              onEdit={(c) => setWizard({ edit: c })}
              onFiles={(id) => {
                setFilesDrive(id);
                setPage("files");
              }}
              onConsole={(id) => {
                setConsoleReq((r) => ({ driveId: id, n: (r?.n ?? 0) + 1 }));
                setPage("console");
              }}
            />
          )}
          {page === "files" && (
            <Files drives={drives} transfers={transfers} initialDrive={filesDrive} lang={lang} onShowTransfers={() => setPage("transfers")} />
          )}
          {page === "transfers" && <Transfers transfers={transfers} drives={drives} lang={lang} />}
          {consoleOpened && <Console drives={drives} visible={page === "console"} onCount={setConsoles} openRequest={consoleReq} />}
          {page === "settings" && settings && (
            <SettingsPage
              settings={settings}
              info={info}
              onSaved={(s) => setSettings(s)}
              theme={theme}
              onTheme={setTheme}
              zoom={zoom}
              onZoom={setZoom}
              hub={hub}
              onHub={setHub}
              onUpdate={setUpdate}
            />
          )}
        </main>
        {hub?.needsConsent && <ConsentDialog onAnswer={(on) => api.hubSetConsent(on).then(setHub).catch(console.error)} />}
        {update && !hub?.needsConsent && <UpdateDialog update={update} current={settings?.version ?? ""} onClose={() => setUpdate(null)} />}
        {wizard && (
          <DriveWizard
            info={info}
            edit={wizard.edit}
            onClose={() => setWizard(null)}
            onSaved={() => {
              setWizard(null);
              refresh();
            }}
          />
        )}
      </div>
    </I18n.Provider>
  );
}

import { useCallback, useEffect, useMemo, useState } from "react";
import { api, DriveConfig, DriveView, on, PlatformInfo, SettingsView, Transfer } from "./api";
import { I18n, resolveLang, translator } from "./i18n";
import { IconDrive, IconFiles, IconSettings, IconTerminal, IconTransfer } from "./icons";
import DriveList from "./DriveList";
import DriveWizard from "./DriveWizard";
import Files from "./Files";
import Console from "./Console";
import Transfers from "./Transfers";
import SettingsPage from "./Settings";

type Page = "drives" | "files" | "transfers" | "console" | "settings";

export default function App() {
  const [page, setPage] = useState<Page>("drives");
  const [drives, setDrives] = useState<DriveView[]>([]);
  const [transfers, setTransfers] = useState<Transfer[]>([]);
  const [info, setInfo] = useState<PlatformInfo | null>(null);
  const [settings, setSettings] = useState<SettingsView | null>(null);
  const [wizard, setWizard] = useState<{ edit: DriveConfig | null } | null>(null);
  // The console keeps its session while other pages are shown.
  const [consoleOpened, setConsoleOpened] = useState(false);
  const [consoles, setConsoles] = useState(0);

  const t = useMemo(() => translator(resolveLang(settings?.language ?? "auto")), [settings?.language]);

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
    document.documentElement.lang = resolveLang(settings?.language ?? "auto");
  }, [settings?.language]);

  useEffect(() => {
    if (page === "console") setConsoleOpened(true);
  }, [page]);

  // Files still on their way (one per file, even if saved several times).
  const active = new Set(transfers.filter((x) => x.state !== "done" && x.state !== "failed").map((x) => `${x.driveId}:${x.direction}:${x.path}`)).size;
  if (!info) return null;

  const nav = (p: Page, icon: React.ReactNode, label: string, extra?: React.ReactNode) => (
    <button className={page === p ? "active" : ""} onClick={() => setPage(p)}>
      {icon} {label}
      {extra}
    </button>
  );

  return (
    <I18n.Provider value={t}>
      <div className={`app os-${info.os}`}>
        <aside className="sidebar">
          <div className="brand">
            <img src="/icon.png" alt="" />
            <span>FlowDrive</span>
          </div>
          <nav>
            {nav("drives", <IconDrive />, t("nav.drives"), <span className="count">{drives.length || ""}</span>)}
            {nav("files", <IconFiles />, t("nav.files"))}
            {nav("transfers", <IconTransfer />, t("nav.transfers"), active > 0 && <span className="count pill">{active}</span>)}
            {nav("console", <IconTerminal />, t("nav.console"), consoles > 0 && <span className="count">{consoles}</span>)}
            {nav("settings", <IconSettings />, t("nav.settings"))}
          </nav>
          <div className="sidebar-foot">v{settings?.version}</div>
        </aside>
        <main className="content">
          {page === "drives" && (
            <DriveList drives={drives} info={info} onAdd={() => setWizard({ edit: null })} onEdit={(c) => setWizard({ edit: c })} />
          )}
          {page === "files" && <Files drives={drives} transfers={transfers} onShowTransfers={() => setPage("transfers")} />}
          {page === "transfers" && <Transfers transfers={transfers} drives={drives} />}
          {consoleOpened && <Console drives={drives} visible={page === "console"} onCount={setConsoles} />}
          {page === "settings" && settings && (
            <SettingsPage settings={settings} info={info} onSaved={(s) => setSettings(s)} />
          )}
        </main>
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

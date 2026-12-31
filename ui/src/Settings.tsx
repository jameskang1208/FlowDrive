import { useState } from "react";
import { api, HubStatus, PlatformInfo, Settings, SettingsView, UpdateInfo } from "./api";
import { Key, useT } from "./i18n";
import { IconShield } from "./icons";
import { stepZoom, Theme, ZOOMS } from "./prefs";

export default function SettingsPage(props: {
  settings: SettingsView;
  info: PlatformInfo;
  onSaved: (s: SettingsView) => void;
  theme: Theme;
  onTheme: (t: Theme) => void;
  zoom: number;
  onZoom: (z: number) => void;
  hub: HubStatus | null;
  onHub: (h: HubStatus) => void;
  onUpdate: (u: UpdateInfo) => void;
}) {
  const t = useT();
  const [err, setErr] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const [checkMsg, setCheckMsg] = useState<string | null>(null);

  // Pressed by the user, so it checks even when the automatic check is off.
  const checkNow = async () => {
    setChecking(true);
    setCheckMsg(null);
    try {
      const r = await api.hubCheck();
      if (r.kind === "update") props.onUpdate(r.update);
      else if (r.kind === "upToDate") setCheckMsg(t("hub.upToDate", { version: props.settings.version }));
      else setCheckMsg(t("hub.failed"));
    } catch {
      setCheckMsg(t("hub.failed"));
    } finally {
      setChecking(false);
    }
  };

  const update = async (patch: Partial<Settings>) => {
    const next: Settings = {
      language: props.settings.language,
      launchAtLogin: props.settings.launchAtLogin,
      closeToTray: props.settings.closeToTray,
      cacheMb: props.settings.cacheMb,
      ...patch,
    };
    try {
      await api.saveSettings(next);
      setErr(null);
      props.onSaved(await api.getSettings());
    } catch (e) {
      setErr(String(e));
    }
  };

  return (
    <div className="page settings-page">
      <header className="page-head">
        <h1>{t("settings.title")}</h1>
      </header>

      <div className="card-title">{t("settings.appearance")}</div>
      <section className="card">
        <div className="set-row">
          <span>{t("settings.theme")}</span>
          <div className="theme-pick">
            {(["system", "light", "dark"] as Theme[]).map((th) => (
              <button key={th} className={props.theme === th ? "on" : ""} onClick={() => props.onTheme(th)}>
                <span className={`theme-swatch ${th}`}>
                  <i />
                </span>
                {t(`theme.${th}` as Key)}
              </button>
            ))}
          </div>
        </div>
        <div className="set-row">
          <div>
            <span>{t("settings.zoom")}</span>
            <p className="muted small">{t("settings.zoom.desc")}</p>
          </div>
          <div className="zoom">
            <button className="btn small" disabled={props.zoom <= ZOOMS[0]} onClick={() => props.onZoom(stepZoom(props.zoom, -1))}>
              −
            </button>
            <span>{Math.round(props.zoom * 100)}%</span>
            <button className="btn small" disabled={props.zoom >= ZOOMS[ZOOMS.length - 1]} onClick={() => props.onZoom(stepZoom(props.zoom, 1))}>
              +
            </button>
            <button className="btn small ghost" disabled={props.zoom === 1} onClick={() => props.onZoom(1)}>
              100%
            </button>
          </div>
        </div>
        <div className="set-row">
          <span>{t("settings.language")}</span>
          <select value={props.settings.language} onChange={(e) => update({ language: e.target.value as Settings["language"] })}>
            <option value="auto">{t("settings.language.auto")}</option>
            <option value="ko">한국어</option>
            <option value="en">English</option>
          </select>
        </div>
      </section>

      <div className="card-title">{t("settings.general")}</div>
      <section className="card settings">
        <div className="set-row">
          <div>
            <span>{t("settings.launch")}</span>
            <p className="muted small">{t("settings.launch.desc")}</p>
          </div>
          <input type="checkbox" className="switch" checked={props.settings.launchAtLoginActive} onChange={(e) => update({ launchAtLogin: e.target.checked })} />
        </div>
        <div className="set-row">
          <span>{t("settings.tray")}</span>
          <input type="checkbox" className="switch" checked={props.settings.closeToTray} onChange={(e) => update({ closeToTray: e.target.checked })} />
        </div>
        <div className="set-row">
          <span>{t("settings.cache")}</span>
          <select value={props.settings.cacheMb} onChange={(e) => update({ cacheMb: Number(e.target.value) })}>
            {[64, 128, 256, 512, 1024].map((n) => (
              <option key={n} value={n}>
                {n} MB
              </option>
            ))}
          </select>
        </div>
        {err && <p className="field-error">{err}</p>}
      </section>

      <div className="card-title">{t("settings.updates")}</div>
      <section className="card settings">
        <div className="set-row">
          <div>
            <span>{t("hub.setting")}</span>
            <p className="muted small">{t("hub.setting.desc")}</p>
          </div>
          <input
            type="checkbox"
            className="switch"
            checked={props.hub?.enabled ?? false}
            onChange={(e) => api.hubSetConsent(e.target.checked).then(props.onHub).catch((x) => setErr(String(x)))}
          />
        </div>
        <div className="set-row">
          <span className="muted small">{checkMsg}</span>
          <button className="btn" disabled={checking} onClick={checkNow}>
            {checking ? t("hub.checking") : t("hub.checkNow")}
          </button>
        </div>
        <div className="set-row">
          <p className="muted small">{t("hub.install.note")}</p>
        </div>
      </section>

      <div className="card-title">{t("settings.about")}</div>
      <section className="card security">
        <IconShield size={22} />
        <div>
          <strong>{t("settings.security")}</strong>
          <p className="muted">{t("settings.security.desc", { store: props.info.secretStore })}</p>
        </div>
      </section>

      <section className="card about">
        <img src="/icon.png" alt="" />
        <div>
          <strong>FlowDrive {props.settings.version}</strong>
          <p className="muted small">SFTP · WebDAV · FTP/FTPS · S3 — {props.info.os === "macos" ? "macOS" : "Windows"}</p>
        </div>
        <div className="spacer" />
        <button className="btn danger-outline" onClick={() => api.quit()}>
          {t("settings.quit")}
        </button>
      </section>

      <section className="card licenses">
        <strong>{t("settings.licenses")}</strong>
        <p className="muted small">{t("settings.licenses.desc")}</p>
        <button className="link" onClick={() => api.openProjectPage("source").catch((x) => setErr(String(x)))}>
          https://github.com/jameskang1208/FlowDrive
        </button>
        {/* Required by WinFsp's FLOSS exception: this notice and link must stay in the UI. */}
        <p className="muted small">{t("settings.licenses.winfsp")}</p>
        <p className="small">WinFsp - Windows File System Proxy, Copyright (C) Bill Zissimopoulos</p>
        <button className="link" onClick={() => api.openProjectPage("winfsp").catch((x) => setErr(String(x)))}>
          https://github.com/winfsp/winfsp
        </button>
      </section>
    </div>
  );
}

import { useState } from "react";
import { api, PlatformInfo, Settings, SettingsView } from "./api";
import { useT } from "./i18n";
import { IconShield } from "./icons";

export default function SettingsPage(props: { settings: SettingsView; info: PlatformInfo; onSaved: (s: SettingsView) => void }) {
  const t = useT();
  const [err, setErr] = useState<string | null>(null);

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
    <div className="page">
      <header className="page-head">
        <h1>{t("settings.title")}</h1>
      </header>
      <section className="card settings">
        <div className="set-row">
          <span>{t("settings.language")}</span>
          <select value={props.settings.language} onChange={(e) => update({ language: e.target.value as Settings["language"] })}>
            <option value="auto">{t("settings.language.auto")}</option>
            <option value="ko">한국어</option>
            <option value="en">English</option>
          </select>
        </div>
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
              <option key={n} value={n}>{n} MB</option>
            ))}
          </select>
        </div>
        {err && <p className="field-error">{err}</p>}
      </section>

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
        <button className="btn danger-outline" onClick={() => api.quit()}>{t("settings.quit")}</button>
      </section>
    </div>
  );
}

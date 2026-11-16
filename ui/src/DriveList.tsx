import { useState } from "react";
import { api, DriveConfig, DriveView, PlatformInfo } from "./api";
import { errorText, useT } from "./i18n";
import { IconAlert, IconEdit, IconFolder, IconLock, IconPlus, IconPower, IconTrash, KindBadge } from "./icons";

function address(c: DriveConfig): string {
  switch (c.kind) {
    case "webdav":
      return c.url;
    case "s3":
      return `${c.bucket} · ${c.endpoint.replace(/^https?:\/\//, "")}`;
    default:
      return `${c.username ? c.username + "@" : ""}${c.host}${c.port ? ":" + c.port : ""}${c.remoteRoot ? " " + c.remoteRoot : ""}`;
  }
}

export default function DriveList(props: { drives: DriveView[]; info: PlatformInfo; onAdd: () => void; onEdit: (c: DriveConfig) => void }) {
  const t = useT();
  const fm = props.info.fileManager;
  const [busy, setBusy] = useState<Record<string, boolean>>({});

  const run = async (id: string, f: () => Promise<unknown>) => {
    setBusy((b) => ({ ...b, [id]: true }));
    try {
      await f();
    } catch (e) {
      console.error(e);
    } finally {
      setBusy((b) => ({ ...b, [id]: false }));
    }
  };

  return (
    <div className="page">
      <header className="page-head">
        <div>
          <h1>{t("drives.title")}</h1>
          <p className="muted">{t("drives.subtitle", { fm })}</p>
        </div>
        <button className="btn primary" onClick={props.onAdd}>
          <IconPlus /> {t("drives.add")}
        </button>
      </header>

      {props.drives.length === 0 && (
        <div className="empty">
          <img src="/icon.png" alt="" />
          <h2>{t("drives.empty.title")}</h2>
          <p className="muted">{t("drives.empty.body", { fm })}</p>
          <button className="btn primary" onClick={props.onAdd}>
            <IconPlus /> {t("drives.add")}
          </button>
        </div>
      )}

      <div className="drive-list">
        {props.drives.map((d) => {
          const c = d.config;
          const on = d.state === "connected";
          const working = d.state === "connecting" || d.state === "disconnecting" || busy[c.id];
          const dot = d.state === "error" ? "err" : on ? (d.link === "connected" || !d.link ? "ok" : "warn") : working ? "busy" : "off";
          return (
            <div key={c.id} className={`drive-card ${on ? "on" : ""}`}>
              <KindBadge kind={c.kind} />
              <div className="drive-main">
                <div className="drive-title">
                  <span className={`dot ${dot}`} />
                  <strong>{c.name}</strong>
                  {c.readOnly && (
                    <span className="tag">
                      <IconLock /> {t("drive.readOnly")}
                    </span>
                  )}
                  {c.autoMount && <span className="tag">{t("drive.auto")}</span>}
                </div>
                <div className="drive-sub muted">{address(c)}</div>
                <div className="drive-status">
                  {on && d.location && <code className="loc">{d.location}</code>}
                  <span className={`state ${on && d.link && d.link !== "connected" ? "warn" : d.state}`}>
                    {on && d.link === "reconnecting" ? t("link.reconnecting") : on && d.link === "offline" ? t("link.offline") : t(`state.${d.state}`)}
                  </span>
                  {d.pendingUploads > 0 && <span className="tag upl">↑ {t("drive.uploading", { n: d.pendingUploads })}</span>}
                </div>
                {d.state === "error" && d.error && (
                  <div className="inline-error">
                    <IconAlert /> {errorText(t, d.error.kind)} <span className="muted small">({d.error.message})</span>
                  </div>
                )}
              </div>
              <div className="drive-actions">
                {on ? (
                  <>
                    <button className="btn" onClick={() => api.reveal(c.id)}>
                      <IconFolder /> {t("drive.open", { fm })}
                    </button>
                    <button className="btn" disabled={working} onClick={() => run(c.id, () => api.disconnect(c.id))}>
                      <IconPower /> {t("drive.disconnect")}
                    </button>
                  </>
                ) : (
                  <button className="btn primary" disabled={working} onClick={() => run(c.id, () => api.connect(c.id))}>
                    {working ? <span className="spinner" /> : <IconPower />} {t("drive.connect")}
                  </button>
                )}
                <button className="icon-btn" title={t("drive.edit")} disabled={on || working} onClick={() => props.onEdit(c)}>
                  <IconEdit />
                </button>
                <button
                  className="icon-btn danger"
                  title={t("drive.delete")}
                  disabled={working}
                  onClick={() => {
                    if (confirm(t("drive.deleteConfirm", { name: c.name }))) run(c.id, () => api.deleteDrive(c.id));
                  }}
                >
                  <IconTrash />
                </button>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}

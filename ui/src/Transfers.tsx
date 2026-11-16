import { DriveView, formatBytes, Transfer } from "./api";
import { Key, useT } from "./i18n";
import { IconTransfer } from "./icons";

export default function Transfers(props: { transfers: Transfer[]; drives: DriveView[] }) {
  const t = useT();
  const name = (id: string) => props.drives.find((d) => d.config.id === id)?.config.name ?? id;
  // Hide superseded saves and the empty placeholder macOS writes before the real content.
  const list = props.transfers.filter(
    (x) => x.error !== "superseded" && !(x.size === 0 && x.state === "done" && props.transfers.some((y) => y.path === x.path && y.driveId === x.driveId && y.id > x.id)),
  );
  return (
    <div className="page">
      <header className="page-head">
        <div>
          <h1>{t("transfers.title")}</h1>
          <p className="muted">{t("transfers.subtitle")}</p>
        </div>
      </header>
      {list.length === 0 ? (
        <div className="empty slim">
          <IconTransfer size={36} />
          <p className="muted">{t("transfers.empty")}</p>
        </div>
      ) : (
        <div className="table">
          {list.map((x) => {
            const pct = x.size ? Math.round((x.sent / x.size) * 100) : x.state === "done" ? 100 : 0;
            const file = x.path.split("/").pop();
            return (
              <div key={`${x.driveId}-${x.id}`} className={`tr-row ${x.state}`}>
                <div className="tr-file">
                  <strong title={x.path}>{file}</strong>
                  <span className="muted small">
                    {name(x.driveId)} · {x.path}
                  </span>
                </div>
                <div className="tr-progress">
                  <div className="bar">
                    <div style={{ width: `${pct}%` }} />
                  </div>
                  <span className="muted small">
                    {x.state === "done" ? formatBytes(x.size) : `${formatBytes(x.sent)} / ${formatBytes(x.size)}`}
                  </span>
                </div>
                <span className={`badge ${x.state}`} title={x.error ?? ""}>
                  {t(`tr.${x.state}` as Key)}
                </span>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

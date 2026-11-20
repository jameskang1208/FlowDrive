import { useRef, useState } from "react";
import { DriveView, formatBytes, Transfer } from "./api";
import { Key, Lang, useT } from "./i18n";
import { IconTransfer } from "./icons";
import { timeAgo } from "./prefs";

/** Hide superseded saves and the empty placeholder macOS writes before the real content. */
export function visibleTransfers(all: Transfer[]): Transfer[] {
  return all.filter(
    (x) =>
      x.error !== "superseded" &&
      !(x.direction === "upload" && x.size === 0 && x.state === "done" && all.some((y) => y.path === x.path && y.driveId === x.driveId && y.id > x.id)),
  );
}

const running = (x: Transfer) => x.state !== "done" && x.state !== "failed";

function duration(s: number, lang: Lang): string {
  if (!isFinite(s) || s < 0) return "";
  const [h, m, sec] = lang === "ko" ? ["시간", "분", "초"] : ["h", "m", "s"];
  if (s < 60) return `${Math.ceil(s)}${sec}`;
  if (s < 3600) return `${Math.floor(s / 60)}${m} ${Math.round(s % 60)}${sec}`;
  return `${Math.floor(s / 3600)}${h} ${Math.round((s % 3600) / 60)}${m}`;
}

/** Speed per transfer from successive `sent` values (smoothed). */
function useRates(list: Transfer[]) {
  const seen = useRef(new Map<string, { sent: number; at: number; rate: number }>());
  const now = performance.now();
  const out = new Map<string, number>();
  for (const x of list) {
    const k = `${x.driveId}-${x.id}`;
    const prev = seen.current.get(k);
    if (!running(x)) {
      seen.current.delete(k);
      continue;
    }
    if (!prev) {
      seen.current.set(k, { sent: x.sent, at: now, rate: 0 });
      continue;
    }
    if (x.sent !== prev.sent && now > prev.at) {
      const inst = ((x.sent - prev.sent) * 1000) / (now - prev.at);
      const rate = prev.rate ? prev.rate * 0.6 + inst * 0.4 : inst;
      seen.current.set(k, { sent: x.sent, at: now, rate: Math.max(0, rate) });
    }
    out.set(k, seen.current.get(k)!.rate);
  }
  return out;
}

export function TransferList(props: { transfers: Transfer[]; drives: DriveView[]; lang: Lang; compact?: boolean }) {
  const t = useT();
  const rates = useRates(props.transfers);
  const name = (id: string) => props.drives.find((d) => d.config.id === id)?.config.name ?? id;
  return (
    <div className={`table ${props.compact ? "compact" : ""}`}>
      {props.transfers.map((x) => {
        const k = `${x.driveId}-${x.id}`;
        const pct = x.size ? Math.min(100, Math.round((x.sent / x.size) * 100)) : x.state === "done" ? 100 : 0;
        const file = x.path.split("/").pop();
        const down = x.direction === "download";
        const rate = rates.get(k) ?? 0;
        const left = rate > 0 ? duration((x.size - x.sent) / rate, props.lang) : "";
        return (
          <div key={k} className={`tr-row ${x.state}`}>
            <span className={`tr-icon ${down ? "down" : "up"}`}>{down ? "↓" : "↑"}</span>
            <div className="tr-file">
              <strong title={x.path}>{file}</strong>
              <span className="muted small">
                {name(x.driveId)} · {x.path} · {timeAgo(x.updated, props.lang)}
              </span>
            </div>
            <div className="tr-progress">
              <div className="bar">
                <div style={{ width: `${pct}%` }} />
              </div>
              <span className="tr-meta muted small">
                <span>{x.state === "done" ? formatBytes(x.size) : `${formatBytes(x.sent)} / ${formatBytes(x.size)}`}</span>
                <span>
                  {running(x) && rate > 0 ? `${formatBytes(rate)}/s · ${t("tf.left", { t: left })}` : running(x) && x.size > 0 ? `${pct}%` : ""}
                </span>
              </span>
            </div>
            <span className={`badge ${x.state}`} title={x.error ?? ""}>
              {t(`tr.${x.state}` as Key)}
            </span>
          </div>
        );
      })}
    </div>
  );
}

type Filter = "all" | "active" | "done" | "failed";

export default function Transfers(props: { transfers: Transfer[]; drives: DriveView[]; lang: Lang }) {
  const t = useT();
  const [filter, setFilter] = useState<Filter>("all");
  const list = visibleTransfers(props.transfers);
  const counts: Record<Filter, number> = {
    all: list.length,
    active: list.filter(running).length,
    done: list.filter((x) => x.state === "done").length,
    failed: list.filter((x) => x.state === "failed").length,
  };
  const shown = list.filter((x) => filter === "all" || (filter === "active" ? running(x) : x.state === filter));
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
          <span className="empty-icon">
            <IconTransfer size={30} />
          </span>
          <p className="muted">{t("transfers.empty")}</p>
        </div>
      ) : (
        <>
          <div className="tr-summary">
            {(["all", "active", "done", "failed"] as Filter[]).map((f) => (
              <button key={f} className={`chip ${filter === f ? "on" : ""}`} onClick={() => setFilter(f)}>
                {t(`tf.${f}` as Key)} <b>{counts[f]}</b>
              </button>
            ))}
          </div>
          {shown.length === 0 ? <p className="muted">{t("tf.none")}</p> : <TransferList transfers={shown} drives={props.drives} lang={props.lang} />}
        </>
      )}
    </div>
  );
}

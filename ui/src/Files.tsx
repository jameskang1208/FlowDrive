import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, DriveView, FileEntry, formatBytes, joinPath, on, parentPath, Transfer } from "./api";
import { useT } from "./i18n";
import { IconAlert, IconDownload, IconFile, IconFiles, IconFolder, IconPlus, IconPower, IconRefresh, IconTrash, IconUp, IconUpload, KindBadge } from "./icons";
import { TransferList, visibleTransfers } from "./Transfers";

const asList = (v: string | string[] | null): string[] => (v == null ? [] : Array.isArray(v) ? v : [v]);

export default function Files(props: { drives: DriveView[]; transfers: Transfer[]; onShowTransfers: () => void }) {
  const t = useT();
  const connected = props.drives.filter((d) => d.state === "connected");
  const [driveId, setDriveId] = useState<string>("");
  const [dir, setDir] = useState("/");
  const [entries, setEntries] = useState<FileEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [newFolder, setNewFolder] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [dragging, setDragging] = useState(false);

  // Pick a drive: keep the current one, else the first connected one.
  useEffect(() => {
    if (!driveId || !props.drives.some((d) => d.config.id === driveId)) {
      const first = connected[0] ?? props.drives[0];
      if (first) setDriveId(first.config.id);
    }
  }, [props.drives, driveId, connected]);

  const drive = props.drives.find((d) => d.config.id === driveId);
  const isOn = drive?.state === "connected";
  const readOnly = drive?.config.readOnly ?? false;

  const load = useCallback(
    async (quiet = false) => {
      if (!driveId || !isOn) {
        setEntries([]);
        return;
      }
      if (!quiet) setLoading(true);
      try {
        setEntries(await api.browse(driveId, dir));
        setError(null);
      } catch (e) {
        setError(String(e));
      } finally {
        setLoading(false);
      }
    },
    [driveId, dir, isOn],
  );

  useEffect(() => {
    setSelected(new Set());
    load();
  }, [load]);

  // Uploads finishing change the listing: refresh quietly (debounced).
  useEffect(() => {
    let timer: number | undefined;
    const un = on("transfer", () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => load(true), 700);
    });
    return () => {
      window.clearTimeout(timer);
      un.then((u) => u());
    };
  }, [load]);

  const flash = (s: string) => {
    setNotice(s);
    window.setTimeout(() => setNotice((n) => (n === s ? null : n)), 4000);
  };

  const uploadPaths = useCallback(
    async (locals: string[]) => {
      if (!locals.length || !driveId || readOnly) return;
      try {
        await api.upload(driveId, dir, locals);
        flash(t("files.uploading", { n: locals.length }));
      } catch (e) {
        setError(String(e));
      }
    },
    [driveId, dir, readOnly, t],
  );

  // Drag and drop from Explorer / Finder (Tauri window events; absent in the dev bridge).
  const dropRef = useRef(uploadPaths);
  dropRef.current = uploadPaths;
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    import("@tauri-apps/api/webview")
      .then(({ getCurrentWebview }) =>
        getCurrentWebview().onDragDropEvent((e) => {
          const p = e.payload;
          if (p.type === "enter" || p.type === "over") setDragging(true);
          else if (p.type === "drop") {
            setDragging(false);
            dropRef.current(p.paths);
          } else setDragging(false);
        }),
      )
      .then((u) => (unlisten = u))
      .catch(() => {});
    return () => unlisten?.();
  }, []);

  const pickUpload = async (directory: boolean) => {
    const v = await open({ multiple: true, directory });
    uploadPaths(asList(v as string | string[] | null));
  };

  const download = async () => {
    const names = [...selected];
    if (!names.length || !driveId) return;
    const defaultPath = (await api.defaultDownloadDir().catch(() => null)) ?? undefined;
    const dest = asList((await open({ directory: true, defaultPath })) as string | string[] | null)[0];
    if (!dest) return;
    try {
      await api.download(driveId, names.map((n) => joinPath(dir, n)), dest);
      flash(t("files.downloading", { dir: dest }));
    } catch (e) {
      setError(String(e));
    }
  };

  const remove = async () => {
    const names = [...selected];
    if (!names.length || !confirm(t("files.deleteConfirm", { n: names.length }))) return;
    setLoading(true);
    try {
      for (const n of names) await api.remove(driveId, joinPath(dir, n));
      setSelected(new Set());
    } catch (e) {
      setError(String(e));
    }
    load();
  };

  const createFolder = async () => {
    const name = (newFolder ?? "").trim();
    setNewFolder(null);
    if (!name || name.includes("/") || name.includes("\\")) return;
    try {
      await api.makeDir(driveId, joinPath(dir, name));
    } catch (e) {
      setError(String(e));
    }
    load();
  };

  const toggle = (name: string, additive: boolean) =>
    setSelected((s) => {
      const n = new Set(additive ? s : []);
      if (additive && s.has(name)) n.delete(name);
      else n.add(name);
      return n;
    });

  const crumbs = useMemo(() => {
    const parts = dir.split("/").filter(Boolean);
    return [{ name: drive?.config.name ?? "/", path: "/" }, ...parts.map((p, i) => ({ name: p, path: "/" + parts.slice(0, i + 1).join("/") }))];
  }, [dir, drive]);

  const recent = visibleTransfers(props.transfers.filter((x) => x.driveId === driveId)).slice(0, 5);
  const allChecked = entries.length > 0 && selected.size === entries.length;

  if (props.drives.length === 0 || (!drive && connected.length === 0)) {
    return (
      <div className="page">
        <header className="page-head">
          <div>
            <h1>{t("files.title")}</h1>
            <p className="muted">{t("files.subtitle")}</p>
          </div>
        </header>
        <div className="empty slim">
          <IconFiles size={36} />
          <p className="muted">{t("files.none")}</p>
        </div>
      </div>
    );
  }

  return (
    <div className="page files-page">
      <header className="page-head">
        <div>
          <h1>{t("files.title")}</h1>
          <p className="muted">{t("files.subtitle")}</p>
        </div>
        <label className="drive-pick">
          <span className="label">{t("files.drive")}</span>
          <select
            value={driveId}
            onChange={(e) => {
              setDriveId(e.target.value);
              setDir("/");
            }}
          >
            {props.drives.map((d) => (
              <option key={d.config.id} value={d.config.id}>
                {d.config.name} {d.state === "connected" ? "" : `(${t(`state.${d.state}`)})`}
              </option>
            ))}
          </select>
        </label>
      </header>

      {drive && !isOn ? (
        <div className="empty slim">
          <KindBadge kind={drive.config.kind} />
          <p className="muted">{t("files.notConnected")}</p>
          <button className="btn primary" disabled={drive.state === "connecting"} onClick={() => api.connect(drive.config.id)}>
            {drive.state === "connecting" ? <span className="spinner" /> : <IconPower />} {t("drive.connect")}
          </button>
        </div>
      ) : (
        <>
          <div className="toolbar">
            <button className="icon-btn" title={t("files.up")} disabled={dir === "/"} onClick={() => setDir(parentPath(dir))}>
              <IconUp />
            </button>
            <nav className="crumbs">
              {crumbs.map((c, i) => (
                <span key={c.path}>
                  {i > 0 && <span className="sep">/</span>}
                  <button className={i === crumbs.length - 1 ? "cur" : ""} onClick={() => setDir(c.path)}>
                    {c.name}
                  </button>
                </span>
              ))}
            </nav>
            <span className="spacer" />
            <button className="icon-btn" title={t("files.refresh")} onClick={() => load()}>
              {loading ? <span className="spinner" /> : <IconRefresh />}
            </button>
            <button className="btn" disabled={readOnly} onClick={() => setNewFolder("")}>
              <IconPlus /> {t("files.newFolder")}
            </button>
            <button className="btn" disabled={readOnly} onClick={() => pickUpload(true)}>
              <IconFolder /> {t("files.uploadFolder")}
            </button>
            <button className="btn primary" disabled={readOnly} onClick={() => pickUpload(false)}>
              <IconUpload /> {t("files.upload")}
            </button>
          </div>

          <div className="selbar">
            <span className="muted small">{selected.size > 0 ? t("files.selected", { n: selected.size }) : readOnly ? t("files.readOnly") : notice ?? ""}</span>
            <span className="spacer" />
            <button className="btn" disabled={selected.size === 0} onClick={download}>
              <IconDownload /> {t("files.download")}
            </button>
            <button className="btn danger-outline" disabled={selected.size === 0 || readOnly} onClick={remove}>
              <IconTrash /> {t("files.delete")}
            </button>
          </div>

          {error && (
            <div className="inline-error banner">
              <IconAlert /> {error}
              <button className="btn ghost small" onClick={() => setError(null)}>
                ✕
              </button>
            </div>
          )}

          <div className={`file-table ${dragging ? "dragging" : ""}`}>
            {dragging && <div className="drop-hint">{t("files.drop", { dir })}</div>}
            <div className="f-row f-head">
              <input
                type="checkbox"
                checked={allChecked}
                onChange={() => setSelected(allChecked ? new Set() : new Set(entries.map((e) => e.name)))}
                aria-label="select all"
              />
              <span>{t("files.col.name")}</span>
              <span className="num">{t("files.col.size")}</span>
              <span>{t("files.col.modified")}</span>
            </div>
            {newFolder !== null && (
              <div className="f-row">
                <span />
                <span className="f-name">
                  <IconFolder />
                  <input
                    autoFocus
                    placeholder={t("files.newFolder.ph")}
                    value={newFolder}
                    onChange={(e) => setNewFolder(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") createFolder();
                      if (e.key === "Escape") setNewFolder(null);
                    }}
                    onBlur={createFolder}
                  />
                </span>
                <span />
                <span />
              </div>
            )}
            {entries.length === 0 && !loading && newFolder === null && <div className="f-empty muted">{t("files.empty")}</div>}
            {entries.map((e) => (
              <div
                key={e.name}
                className={`f-row ${selected.has(e.name) ? "sel" : ""}`}
                onClick={(ev) => toggle(e.name, ev.ctrlKey || ev.metaKey)}
                onDoubleClick={() => e.isDir && setDir(joinPath(dir, e.name))}
              >
                <input type="checkbox" checked={selected.has(e.name)} onClick={(ev) => ev.stopPropagation()} onChange={() => toggle(e.name, true)} />
                <span className="f-name" title={e.name}>
                  {e.isDir ? <IconFolder /> : <IconFile />}
                  <span>{e.name}</span>
                </span>
                <span className="num muted">{e.isDir ? "—" : formatBytes(e.size)}</span>
                <span className="muted">{e.modified ? new Date(e.modified * 1000).toLocaleString() : ""}</span>
              </div>
            ))}
          </div>

          <div className="panel-head">
            <h2>{t("files.recent")}</h2>
            <button className="btn ghost" onClick={props.onShowTransfers}>
              {t("files.all")}
            </button>
          </div>
          {recent.length === 0 ? <p className="muted small">{t("transfers.empty")}</p> : <TransferList transfers={recent} drives={props.drives} compact />}
        </>
      )}
    </div>
  );
}

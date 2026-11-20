import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, DriveView, FileEntry, formatBytes, joinPath, on, parentPath, Transfer } from "./api";
import { Lang, useT } from "./i18n";
import {
  FileIcon,
  IconAlert,
  IconDownload,
  IconFiles,
  IconFolder,
  IconPlus,
  IconPower,
  IconRefresh,
  IconSearch,
  IconSort,
  IconTrash,
  IconUp,
  IconUpload,
  KindBadge,
} from "./icons";
import { TransferList, visibleTransfers } from "./Transfers";

const asList = (v: string | string[] | null): string[] => (v == null ? [] : Array.isArray(v) ? v : [v]);
type SortKey = "name" | "size" | "modified";

export default function Files(props: {
  drives: DriveView[];
  transfers: Transfer[];
  initialDrive: string | null;
  lang: Lang;
  onShowTransfers: () => void;
}) {
  const t = useT();
  const connected = props.drives.filter((d) => d.state === "connected");
  const [driveId, setDriveId] = useState<string>(props.initialDrive ?? "");
  const [dir, setDir] = useState("/");
  const [entries, setEntries] = useState<FileEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [anchor, setAnchor] = useState<string | null>(null);
  const [newFolder, setNewFolder] = useState<string | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const [dragging, setDragging] = useState(false);
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<{ key: SortKey; desc: boolean }>({ key: "name", desc: false });
  const tableRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (props.initialDrive) {
      setDriveId(props.initialDrive);
      setDir("/");
    }
  }, [props.initialDrive]);

  // Keep the current drive, else the first connected one.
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
    setQuery("");
    load();
  }, [load]);

  // Finished uploads change the listing: refresh quietly (debounced).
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
    setToast(s);
    window.setTimeout(() => setToast((n) => (n === s ? null : n)), 3500);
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

  const downloadTo = async (names: string[], dest: string) => {
    try {
      await api.download(driveId, names.map((n) => joinPath(dir, n)), dest);
      flash(t("files.downloading", { dir: dest }));
    } catch (e) {
      setError(String(e));
    }
  };

  /** Ask for a folder (starting in Downloads). */
  const download = async (names: string[]) => {
    if (!names.length || !driveId) return;
    const defaultPath = (await api.defaultDownloadDir().catch(() => null)) ?? undefined;
    const dest = asList((await open({ directory: true, defaultPath })) as string | string[] | null)[0];
    if (dest) downloadTo(names, dest);
  };

  /** Double-click on a file: straight to Downloads, no dialog. */
  const quickDownload = async (name: string) => {
    const dest = await api.defaultDownloadDir().catch(() => null);
    if (!dest) return download([name]);
    try {
      await api.download(driveId, [joinPath(dir, name)], dest);
      flash(t("files.dlTo", { name }));
    } catch (e) {
      setError(String(e));
    }
  };

  const remove = async (names: string[]) => {
    if (!names.length || readOnly || !confirm(t("files.deleteConfirm", { n: names.length }))) return;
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

  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    const v = q ? entries.filter((e) => e.name.toLowerCase().includes(q)) : [...entries];
    const m = sort.desc ? -1 : 1;
    v.sort((a, b) => {
      if (a.isDir !== b.isDir) return a.isDir ? -1 : 1; // folders first, always
      const c =
        sort.key === "size" ? a.size - b.size : sort.key === "modified" ? a.modified - b.modified : a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: "base" });
      return c * m || a.name.localeCompare(b.name);
    });
    return v;
  }, [entries, query, sort]);

  const click = (name: string, e: React.MouseEvent) => {
    if (e.shiftKey && anchor) {
      const names = shown.map((x) => x.name);
      const [a, b] = [names.indexOf(anchor), names.indexOf(name)].sort((x, y) => x - y);
      setSelected(new Set(names.slice(a, b + 1)));
      return;
    }
    setAnchor(name);
    setSelected((s) => {
      if (e.ctrlKey || e.metaKey) {
        const n = new Set(s);
        if (n.has(name)) n.delete(name);
        else n.add(name);
        return n;
      }
      return new Set([name]);
    });
  };

  const openEntry = (e: FileEntry) => (e.isDir ? setDir(joinPath(dir, e.name)) : quickDownload(e.name));

  // Keyboard: Ctrl+A, Delete, Backspace (up), Enter (open), F5, Esc.
  useEffect(() => {
    const h = (ev: KeyboardEvent) => {
      const tag = (ev.target as HTMLElement)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || !isOn) return;
      const sel = [...selected];
      if (ev.key === "a" && (ev.ctrlKey || ev.metaKey)) setSelected(new Set(shown.map((x) => x.name)));
      else if (ev.key === "Delete") remove(sel);
      else if (ev.key === "Backspace" && dir !== "/") setDir(parentPath(dir));
      else if (ev.key === "Enter" && sel.length === 1) {
        const e = shown.find((x) => x.name === sel[0]);
        if (e) openEntry(e);
      } else if (ev.key === "F5") load();
      else if (ev.key === "Escape") setSelected(new Set());
      else return;
      ev.preventDefault();
    };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  });

  const crumbs = useMemo(() => {
    const parts = dir.split("/").filter(Boolean);
    return [{ name: drive?.config.name ?? "/", path: "/" }, ...parts.map((p, i) => ({ name: p, path: "/" + parts.slice(0, i + 1).join("/") }))];
  }, [dir, drive]);

  const recent = visibleTransfers(props.transfers.filter((x) => x.driveId === driveId)).slice(0, 3);
  const allChecked = shown.length > 0 && shown.every((e) => selected.has(e.name));
  const fileTotal = entries.reduce((a, e) => a + (e.isDir ? 0 : e.size), 0);
  const selSize = entries.filter((e) => selected.has(e.name) && !e.isDir).reduce((a, e) => a + e.size, 0);
  const sortBtn = (key: SortKey, label: string) => (
    <button onClick={() => setSort((s) => ({ key, desc: s.key === key ? !s.desc : key !== "name" }))}>
      {label}
      {sort.key === key && <IconSort desc={sort.desc} />}
    </button>
  );

  if (props.drives.length === 0) {
    return (
      <div className="page">
        <header className="page-head">
          <div>
            <h1>{t("files.title")}</h1>
            <p className="muted">{t("files.subtitle")}</p>
          </div>
        </header>
        <div className="empty slim">
          <span className="empty-icon">
            <IconFiles size={30} />
          </span>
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
          {drive && <KindBadge kind={drive.config.kind} size={30} />}
          <select
            aria-label={t("files.drive")}
            value={driveId}
            onChange={(e) => {
              setDriveId(e.target.value);
              setDir("/");
            }}
          >
            {props.drives.map((d) => (
              <option key={d.config.id} value={d.config.id}>
                {d.config.name} {d.state === "connected" ? (d.location ? `(${d.location})` : "") : `— ${t(`state.${d.state}`)}`}
              </option>
            ))}
          </select>
        </label>
      </header>

      {drive && !isOn ? (
        <div className="empty slim">
          <KindBadge kind={drive.config.kind} size={52} />
          <p className="muted">{t("files.notConnected")}</p>
          <button className="btn primary" disabled={drive.state === "connecting"} onClick={() => api.connect(drive.config.id)}>
            {drive.state === "connecting" ? <span className="spinner" /> : <IconPower />} {t("drive.connect")}
          </button>
        </div>
      ) : (
        <>
          <div className="toolbar">
            <div className="pathbar">
              <button className="icon-btn sm" title={`${t("files.up")} (Backspace)`} disabled={dir === "/"} onClick={() => setDir(parentPath(dir))}>
                <IconUp size={15} />
              </button>
              <nav className="crumbs">
                {crumbs.map((c, i) => (
                  <span key={c.path}>
                    {i > 0 && <span className="sep">›</span>}
                    <button className={i === crumbs.length - 1 ? "cur" : ""} onClick={() => setDir(c.path)}>
                      {c.name}
                    </button>
                  </span>
                ))}
              </nav>
              <span className="spacer" />
              <button className="icon-btn sm" title={`${t("files.refresh")} (F5)`} onClick={() => load()}>
                {loading ? <span className="spinner" /> : <IconRefresh size={15} />}
              </button>
            </div>
            <div className="search">
              <IconSearch />
              <input placeholder={t("files.search")} value={query} onChange={(e) => setQuery(e.target.value)} onKeyDown={(e) => e.key === "Escape" && setQuery("")} />
            </div>
            <div className="btn-group">
              <button className="btn" disabled={readOnly} onClick={() => setNewFolder("")} title={t("files.newFolder")}>
                <IconPlus /> {t("files.newFolder")}
              </button>
              <button className="btn" disabled={readOnly} onClick={() => pickUpload(true)}>
                <IconFolder /> {t("files.uploadFolder")}
              </button>
            </div>
            <button className="btn primary" disabled={readOnly} onClick={() => pickUpload(false)}>
              <IconUpload /> {t("files.upload")}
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

          <div ref={tableRef} className={`file-table ${dragging ? "dragging" : ""}`}>
            {dragging && (
              <div className="drop-hint">
                <div>
                  <IconUpload size={30} />
                  {t("files.drop", { dir })}
                </div>
              </div>
            )}
            <div className="f-row f-head">
              <input
                type="checkbox"
                checked={allChecked}
                onChange={() => setSelected(allChecked ? new Set() : new Set(shown.map((e) => e.name)))}
                aria-label="select all"
              />
              <span>{sortBtn("name", t("files.col.name"))}</span>
              <span className="num">{sortBtn("size", t("files.col.size"))}</span>
              <span>{sortBtn("modified", t("files.col.modified"))}</span>
              <span />
            </div>
            {newFolder !== null && (
              <div className="f-row">
                <span />
                <span className="f-name">
                  <FileIcon name="" dir />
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
                <span />
              </div>
            )}
            {shown.length === 0 && !loading && newFolder === null && (
              <div className="f-empty muted">
                <span className="empty-icon">{query ? <IconSearch size={26} /> : <IconUpload size={26} />}</span>
                {query ? t("files.noMatch", { q: query }) : t("files.empty")}
              </div>
            )}
            {shown.map((e) => (
              <div
                key={e.name}
                className={`f-row ${selected.has(e.name) ? "sel" : ""} ${e.isDir ? "dir-row" : ""}`}
                onClick={(ev) => click(e.name, ev)}
                onDoubleClick={() => openEntry(e)}
              >
                <input
                  type="checkbox"
                  checked={selected.has(e.name)}
                  onClick={(ev) => ev.stopPropagation()}
                  onChange={() =>
                    setSelected((s) => {
                      const n = new Set(s);
                      if (n.has(e.name)) n.delete(e.name);
                      else n.add(e.name);
                      return n;
                    })
                  }
                />
                <span className="f-name" title={e.name}>
                  <FileIcon name={e.name} dir={e.isDir} />
                  <span>{e.name}</span>
                </span>
                <span className="num muted">{e.isDir ? "—" : formatBytes(e.size)}</span>
                <span className="muted">{e.modified ? new Date(e.modified * 1000).toLocaleString(props.lang === "ko" ? "ko-KR" : "en-US", { dateStyle: "medium", timeStyle: "short" }) : ""}</span>
                <span className="f-acts" onClick={(ev) => ev.stopPropagation()}>
                  <button className="icon-btn sm" title={t("files.download")} onClick={() => download([e.name])}>
                    <IconDownload size={15} />
                  </button>
                  {!readOnly && (
                    <button className="icon-btn sm danger" title={t("files.delete")} onClick={() => remove([e.name])}>
                      <IconTrash size={15} />
                    </button>
                  )}
                </span>
              </div>
            ))}
          </div>

          <div className="statusbar">
            <span>{t("files.count", { n: entries.length })}</span>
            <span>{t("files.total", { s: formatBytes(fileTotal) })}</span>
            {readOnly && <span>{t("files.readOnly")}</span>}
            <span className="keys">{t("files.keys")}</span>
          </div>

          {selected.size > 0 && (
            <div className="selbar">
              <b>
                {t("files.selected", { n: selected.size })}
                {selSize > 0 ? ` · ${formatBytes(selSize)}` : ""}
              </b>
              <button className="btn small primary" onClick={() => download([...selected])}>
                <IconDownload size={15} /> {t("files.download")}
              </button>
              {!readOnly && (
                <button className="btn small danger" onClick={() => remove([...selected])}>
                  <IconTrash size={15} /> {t("files.delete")}
                </button>
              )}
              <button className="btn small" onClick={() => setSelected(new Set())}>
                {t("files.clear")}
              </button>
            </div>
          )}

          <div className="panel-head">
            <h2>{t("files.recent")}</h2>
            <button className="btn ghost small" onClick={props.onShowTransfers}>
              {t("files.all")} →
            </button>
          </div>
          {recent.length === 0 ? <p className="muted small">{t("transfers.empty")}</p> : <TransferList transfers={recent} drives={props.drives} lang={props.lang} compact />}
        </>
      )}
      {toast && <div className="toast">{toast}</div>}
    </div>
  );
}

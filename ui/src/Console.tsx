import { useEffect, useRef, useState } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import { api, DriveView, ErrorKind, onPayload } from "./api";
import { errorText, useT } from "./i18n";
import { IconAlert, IconPlus, IconTerminal } from "./icons";

type Phase = "connecting" | "open" | "ended" | "failed";

interface Tab {
  key: number;
  driveId: string;
  phase: Phase;
}

function b64ToBytes(s: string): Uint8Array {
  const bin = atob(s);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

/** One terminal + one SSH session. Stays mounted while hidden so the session lives on. */
function ConsoleTab(props: { drive: DriveView; active: boolean; onPhase: (p: Phase) => void }) {
  const t = useT();
  const host = useRef<HTMLDivElement>(null);
  const term = useRef<Terminal | null>(null);
  const fit = useRef<FitAddon | null>(null);
  const sid = useRef<number | null>(null);
  const [phase, setPhaseState] = useState<Phase>("connecting");
  const [error, setError] = useState<string | null>(null);
  const onPhase = useRef(props.onPhase);
  onPhase.current = props.onPhase;
  const setPhase = (p: Phase) => {
    setPhaseState(p);
    onPhase.current(p);
  };

  const connect = async () => {
    const tm = term.current;
    if (!tm) return;
    if (sid.current != null) await api.sshClose(sid.current).catch(() => {});
    sid.current = null;
    setError(null);
    setPhase("connecting");
    try {
      fit.current?.fit();
    } catch {}
    tm.write(`\x1b[90m${t("console.connecting")} ${props.drive.config.username}@${props.drive.config.host}\x1b[0m\r\n`);
    try {
      sid.current = await api.sshOpen(props.drive.config.id, tm.cols, tm.rows);
      setPhase("open");
      tm.focus();
    } catch (e) {
      // Backend errors read "<Kind>: <detail>" (e.g. "Unsupported: …", "Auth: …").
      const s = String(e);
      const kind = s.split(":")[0];
      const camel = (kind.charAt(0).toLowerCase() + kind.slice(1)) as ErrorKind;
      setError(kind === "Unsupported" ? t("console.noShell") : `${errorText(t, camel)} (${s})`);
      setPhase("failed");
    }
  };

  useEffect(() => {
    if (!host.current) return;
    const dark = window.matchMedia("(prefers-color-scheme: dark)").matches;
    const tm = new Terminal({
      cursorBlink: true,
      fontFamily: 'ui-monospace, "Cascadia Mono", Consolas, "D2Coding", "Malgun Gothic", monospace',
      fontSize: 13,
      scrollback: 5000,
      theme: dark ? { background: "#111318", foreground: "#e8eaef" } : { background: "#0f172a", foreground: "#e2e8f0" },
    });
    const f = new FitAddon();
    tm.loadAddon(f);
    tm.open(host.current);
    term.current = tm;
    fit.current = f;
    const sub = tm.onData((d) => {
      if (sid.current != null) api.sshWrite(sid.current, d).catch(() => {});
    });
    const ro = new ResizeObserver(() => {
      if (!host.current?.offsetWidth) return; // hidden tab: keep the last size
      try {
        f.fit();
      } catch {}
      if (sid.current != null) api.sshResize(sid.current, tm.cols, tm.rows).catch(() => {});
    });
    ro.observe(host.current);
    const unData = onPayload<{ sid: number; data: string }>("ssh-data", (p) => {
      if (p.sid === sid.current) tm.write(b64ToBytes(p.data));
    });
    const unExit = onPayload<{ sid: number; code: number | null }>("ssh-exit", (p) => {
      if (p.sid !== sid.current) return;
      sid.current = null;
      tm.write(`\r\n\x1b[90m— ${t("console.ended")}${p.code != null ? ` (exit ${p.code})` : ""} —\x1b[0m\r\n`);
      setPhase("ended");
    });
    connect();
    return () => {
      sub.dispose();
      ro.disconnect();
      unData.then((u) => u());
      unExit.then((u) => u());
      if (sid.current != null) api.sshClose(sid.current).catch(() => {});
      tm.dispose();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Shown again: it had no size while hidden.
  useEffect(() => {
    if (!props.active) return;
    requestAnimationFrame(() => {
      try {
        fit.current?.fit();
      } catch {}
      const tm = term.current;
      if (tm && sid.current != null) api.sshResize(sid.current, tm.cols, tm.rows).catch(() => {});
      tm?.focus();
    });
  }, [props.active]);

  return (
    <div className="tab-body" style={{ display: props.active ? undefined : "none" }}>
      {(phase === "ended" || phase === "failed") && (
        <div className={`tab-bar-msg ${phase}`}>
          {error ? (
            <>
              <IconAlert /> <span>{error}</span>
            </>
          ) : (
            <span>{t("console.ended")}</span>
          )}
          <button className="btn small" onClick={connect}>
            {t("console.reconnect")}
          </button>
        </div>
      )}
      <div className="term-wrap">
        <div ref={host} className="term" />
      </div>
    </div>
  );
}

/** Tabs of SSH consoles. Stays mounted while another page is shown. */
export default function Console(props: { drives: DriveView[]; visible: boolean; onCount?: (open: number) => void }) {
  const t = useT();
  const sftp = props.drives.filter((d) => d.config.kind === "sftp");
  const [tabs, setTabs] = useState<Tab[]>([]);
  const [active, setActive] = useState<number | null>(null);
  // "+" menu position (fixed: the tab strip scrolls and would clip it).
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const nextKey = useRef(1);

  const open = (driveId: string) => {
    const key = nextKey.current++;
    setTabs((ts) => [...ts, { key, driveId, phase: "connecting" }]);
    setActive(key);
    setMenu(null);
  };

  const close = (key: number) => {
    setTabs((ts) => {
      const i = ts.findIndex((x) => x.key === key);
      const rest = ts.filter((x) => x.key !== key);
      if (active === key) setActive(rest.length ? rest[Math.min(i, rest.length - 1)].key : null);
      return rest;
    });
  };

  const setPhase = (key: number, phase: Phase) => setTabs((ts) => ts.map((x) => (x.key === key ? { ...x, phase } : x)));

  const onCount = useRef(props.onCount);
  onCount.current = props.onCount;
  const live = tabs.filter((x) => x.phase === "open").length;
  useEffect(() => onCount.current?.(live), [live]);

  // Ctrl+Shift+T new tab (same server), Ctrl+Shift+W close, Ctrl+Tab / Ctrl+Shift+Tab switch.
  useEffect(() => {
    if (!props.visible) return;
    const h = (e: KeyboardEvent) => {
      if (!e.ctrlKey) return;
      const cur = tabs.find((x) => x.key === active);
      if (e.shiftKey && e.key.toLowerCase() === "t") {
        const id = cur?.driveId ?? sftp[0]?.config.id;
        if (id) open(id);
      } else if (e.shiftKey && e.key.toLowerCase() === "w") {
        if (cur) close(cur.key);
      } else if (e.key === "Tab" && tabs.length > 1) {
        const i = tabs.findIndex((x) => x.key === active);
        setActive(tabs[(i + (e.shiftKey ? tabs.length - 1 : 1)) % tabs.length].key);
      } else return;
      e.preventDefault();
      e.stopPropagation();
    };
    window.addEventListener("keydown", h, true);
    return () => window.removeEventListener("keydown", h, true);
  });

  // Tab titles: drive name, numbered when the same server is open twice.
  const title = (tab: Tab) => {
    const d = props.drives.find((x) => x.config.id === tab.driveId);
    const same = tabs.filter((x) => x.driveId === tab.driveId);
    const n = same.length > 1 ? ` (${same.indexOf(tab) + 1})` : "";
    return (d?.config.name ?? "?") + n;
  };

  return (
    <div className="page console-page" style={{ display: props.visible ? undefined : "none" }}>
      <header className="page-head">
        <div>
          <h1>{t("console.title")}</h1>
          <p className="muted">{t("console.subtitle")}</p>
        </div>
      </header>

      {sftp.length === 0 && tabs.length === 0 ? (
        <div className="empty slim">
          <IconTerminal size={36} />
          <p className="muted">{t("console.none")}</p>
        </div>
      ) : (
        <>
          <div className="tabs" role="tablist">
            {tabs.map((tab) => (
              <div
                key={tab.key}
                role="tab"
                aria-selected={tab.key === active}
                className={`tab ${tab.key === active ? "on" : ""}`}
                onClick={() => setActive(tab.key)}
                onMouseDown={(e) => {
                  if (e.button === 1) {
                    e.preventDefault();
                    close(tab.key);
                  }
                }}
                title={title(tab)}
              >
                <span className={`dot ${tab.phase === "open" ? "ok" : tab.phase === "connecting" ? "busy" : tab.phase === "failed" ? "err" : ""}`} />
                <span className="tab-title">{title(tab)}</span>
                <button
                  className="tab-x"
                  aria-label={t("console.closeTab")}
                  title={`${t("console.closeTab")} (Ctrl+Shift+W)`}
                  onClick={(e) => {
                    e.stopPropagation();
                    close(tab.key);
                  }}
                >
                  ×
                </button>
              </div>
            ))}
            <div className="tab-add">
              <button
                className="icon-btn"
                title={`${t("console.newTab")} (Ctrl+Shift+T)`}
                onClick={(e) => {
                  const r = e.currentTarget.getBoundingClientRect();
                  setMenu((m) => (m ? null : { x: Math.min(r.left, window.innerWidth - 260), y: r.bottom + 4 }));
                }}
              >
                <IconPlus />
              </button>
              {menu && (
                <>
                  <div className="menu-backdrop" onClick={() => setMenu(null)} />
                  <div className="menu" style={{ left: menu.x, top: menu.y }}>
                    {sftp.map((d) => (
                      <button key={d.config.id} onClick={() => open(d.config.id)}>
                        <strong>{d.config.name}</strong>
                        <span className="muted small">
                          {d.config.username}@{d.config.host}
                          {d.config.port ? `:${d.config.port}` : ""}
                        </span>
                      </button>
                    ))}
                  </div>
                </>
              )}
            </div>
          </div>

          {tabs.length === 0 && (
            <div className="console-start">
              <p className="muted">{t("console.empty")}</p>
              <div className="start-list">
                {sftp.map((d) => (
                  <button key={d.config.id} className="kind-card" onClick={() => open(d.config.id)}>
                    <IconTerminal size={22} />
                    <div>
                      <strong>{d.config.name}</strong>
                      <span className="muted">
                        {d.config.username}@{d.config.host}
                        {d.config.port ? `:${d.config.port}` : ""}
                      </span>
                    </div>
                  </button>
                ))}
              </div>
            </div>
          )}

          {tabs.map((tab) => {
            const d = props.drives.find((x) => x.config.id === tab.driveId);
            return d ? <ConsoleTab key={tab.key} drive={d} active={tab.key === active && props.visible} onPhase={(p) => setPhase(tab.key, p)} /> : null;
          })}
        </>
      )}
    </div>
  );
}

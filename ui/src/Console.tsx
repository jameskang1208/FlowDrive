import { useEffect, useRef, useState } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import { api, DriveView, ErrorKind, onPayload } from "./api";
import { errorText, useT } from "./i18n";
import { IconAlert, IconPower, IconTerminal } from "./icons";

type Phase = "idle" | "connecting" | "open" | "ended" | "failed";

function b64ToBytes(s: string): Uint8Array {
  const bin = atob(s);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

/** Stays mounted while hidden so the session survives switching pages. */
export default function Console(props: { drives: DriveView[]; visible: boolean }) {
  const t = useT();
  const sftp = props.drives.filter((d) => d.config.kind === "sftp");
  const [driveId, setDriveId] = useState("");
  const [phase, setPhase] = useState<Phase>("idle");
  const [error, setError] = useState<string | null>(null);
  const host = useRef<HTMLDivElement>(null);
  const term = useRef<Terminal | null>(null);
  const fit = useRef<FitAddon | null>(null);
  const sid = useRef<number | null>(null);

  useEffect(() => {
    if (!driveId || !sftp.some((d) => d.config.id === driveId)) setDriveId(sftp[0]?.config.id ?? "");
  }, [sftp, driveId]);

  // One terminal for the page's lifetime.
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

  // Becoming visible: the host had no size while hidden.
  useEffect(() => {
    if (!props.visible) return;
    requestAnimationFrame(() => {
      try {
        fit.current?.fit();
      } catch {}
      term.current?.focus();
    });
  }, [props.visible]);

  const connect = async () => {
    const tm = term.current;
    if (!tm || !driveId) return;
    if (sid.current != null) await api.sshClose(sid.current).catch(() => {});
    sid.current = null;
    setError(null);
    setPhase("connecting");
    tm.reset();
    try {
      fit.current?.fit();
    } catch {}
    try {
      sid.current = await api.sshOpen(driveId, tm.cols, tm.rows);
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

  const disconnect = () => {
    if (sid.current != null) api.sshClose(sid.current).catch(() => {});
  };

  const drive = sftp.find((d) => d.config.id === driveId);
  return (
    <div className="page console-page" style={{ display: props.visible ? undefined : "none" }}>
      <header className="page-head">
        <div>
          <h1>{t("console.title")}</h1>
          <p className="muted">{t("console.subtitle")}</p>
        </div>
        {sftp.length > 0 && (
          <div className="row">
            <select value={driveId} disabled={phase === "open" || phase === "connecting"} onChange={(e) => setDriveId(e.target.value)}>
              {sftp.map((d) => (
                <option key={d.config.id} value={d.config.id}>
                  {d.config.name} — {d.config.username}@{d.config.host}
                </option>
              ))}
            </select>
            {phase === "open" ? (
              <button className="btn" onClick={disconnect}>
                <IconPower /> {t("console.close")}
              </button>
            ) : (
              <button className="btn primary" disabled={!drive || phase === "connecting"} onClick={connect}>
                {phase === "connecting" ? <span className="spinner" /> : <IconTerminal size={16} />}{" "}
                {phase === "connecting" ? t("console.connecting") : phase === "ended" || phase === "failed" ? t("console.reconnect") : t("console.open")}
              </button>
            )}
          </div>
        )}
      </header>
      {sftp.length === 0 && (
        <div className="empty slim">
          <IconTerminal size={36} />
          <p className="muted">{t("console.none")}</p>
        </div>
      )}
      {error && (
        <div className="inline-error banner">
          <IconAlert /> {error}
        </div>
      )}
      <div className="term-wrap" style={{ display: sftp.length ? undefined : "none" }}>
        <div ref={host} className="term" />
      </div>
    </div>
  );
}

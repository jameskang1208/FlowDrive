import { useEffect, useRef, useState } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import { api, DriveView, onPayload, shellError, ShellTarget } from "./api";
import { errorText, useT } from "./i18n";
import { IconPlus, IconTerminal } from "./icons";

type Phase = "local" | "connecting" | "open" | "ended" | "failed";

interface Tab {
  key: number;
  target: ShellTarget | null;
  phase: Phase;
  title: string;
}

function b64ToBytes(s: string): Uint8Array {
  const bin = atob(s);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

/** Terminal columns a character takes (Hangul, CJK, full-width = 2). */
const cols = (ch: string) => (/[ᄀ-ᅟ⺀-꓏가-힣豈-﫿︰-﹏＀-｠￠-￦]/.test(ch) ? 2 : 1);

/** "[user@]host[:port]" → parts (IPv6 in [brackets] keeps its colons). */
export function parseAddress(s: string): { username?: string; host: string; port?: number } | null {
  const m = /^(?:([^@\s]+)@)?(\[[^\]]+\]|[^:\s]+)(?::(\d{1,5}))?$/.exec(s.trim());
  if (!m) return null;
  return { username: m[1], host: m[2].replace(/^\[|\]$/g, ""), port: m[3] ? Number(m[3]) : undefined };
}

/** `ssh [-p port] [-i key] [-l user] dest` → target (drive by name / number, or address). */
export function parseSsh(args: string[], drives: DriveView[]): ShellTarget | null {
  let port: number | undefined;
  let key: string | undefined;
  let user: string | undefined;
  let dest: string | undefined;
  for (let i = 0; i < args.length; i++) {
    const a = args[i];
    if (a === "-p") port = Number(args[++i]);
    else if (a === "-i") key = args[++i];
    else if (a === "-l") user = args[++i];
    else if (!a.startsWith("-")) dest = a;
  }
  if (!dest) return null;
  const sftp = drives.filter((d) => d.config.kind === "sftp");
  const byName = sftp.find((d) => d.config.name.toLowerCase() === dest!.toLowerCase()) ?? (/^\d+$/.test(dest) ? sftp[Number(dest) - 1] : undefined);
  if (byName) return { driveId: byName.config.id, port, username: user, keyPath: key };
  const a = parseAddress(dest);
  if (!a || (port !== undefined && !(port > 0 && port < 65536))) return null;
  return { host: a.host, port: port ?? a.port, username: user ?? a.username, keyPath: key };
}

/**
 * One tab: a terminal that is either a local `flowdrive>` prompt (type `ssh …`)
 * or an SSH session. When a connection fails it asks again, like an ssh client:
 * password, host-key yes/no, another address.
 */
function ConsoleTab(props: {
  drives: DriveView[];
  initial: ShellTarget | null;
  active: boolean;
  onState: (phase: Phase, title: string) => void;
  onClose: () => void;
}) {
  const t = useT();
  const host = useRef<HTMLDivElement>(null);
  const term = useRef<Terminal | null>(null);
  const fit = useRef<FitAddon | null>(null);
  const sid = useRef<number | null>(null);
  // Local line editor.
  const mode = useRef<"local" | "ask" | "busy" | "remote">("busy");
  const line = useRef("");
  const secret = useRef(false);
  const asking = useRef<((v: string | null) => void) | null>(null);
  const history = useRef<string[]>([]);
  const histAt = useRef(0);
  const last = useRef<ShellTarget | null>(null);
  const justEnded = useRef(false);
  const [save, setSave] = useState<ShellTarget | null>(null);
  const [saved, setSaved] = useState(false);
  // Fresh values for the long-lived terminal callbacks.
  const drivesRef = useRef(props.drives);
  drivesRef.current = props.drives;
  const onState = useRef(props.onState);
  onState.current = props.onState;
  const onClose = useRef(props.onClose);
  onClose.current = props.onClose;

  const w = (s: string) => term.current?.write(s);
  const dim = (s: string) => w(`\x1b[90m${s}\x1b[0m\r\n`);
  const red = (s: string) => w(`\x1b[31m${s}\x1b[0m\r\n`);
  const yellow = (s: string) => w(`\x1b[33m${s}\x1b[0m\r\n`);

  const driveOf = (tg: ShellTarget) => drivesRef.current.find((d) => d.config.id === tg.driveId);
  const who = (tg: ShellTarget) => {
    const c = driveOf(tg)?.config;
    const user = tg.username ?? c?.username ?? "";
    const h = tg.host ?? c?.host ?? "?";
    const p = tg.port ?? c?.port;
    return `${user ? user + "@" : ""}${h}${p && p !== 22 ? ":" + p : ""}`;
  };
  const titleOf = (tg: ShellTarget | null) => (tg ? driveOf(tg)?.config.name ?? who(tg) : t("console.local"));

  const prompt = () => {
    mode.current = "local";
    line.current = "";
    w("\x1b[1;36mflowdrive\x1b[0m\x1b[90m>\x1b[0m ");
  };

  const ask = (label: string, hidden = false) =>
    new Promise<string | null>((resolve) => {
      w(label);
      line.current = "";
      secret.current = hidden;
      mode.current = "ask";
      asking.current = resolve;
    });

  const toLocal = (phase: Phase) => {
    onState.current(phase, titleOf(last.current));
    prompt();
  };

  const connect = async (target: ShellTarget) => {
    const tm = term.current;
    if (!tm) return;
    mode.current = "busy";
    setSave(null);
    setSaved(false);
    let tg: ShellTarget = { ...target };
    // Something typed here differs from what is saved: offer to keep it.
    let changed = !tg.driveId;
    const isKey = () => !!tg.keyPath || driveOf(tg)?.config.sftpAuth === "key";
    if (!tg.driveId) {
      if (!tg.username) {
        const u = await ask(t("term.loginAsEmpty"));
        if (!u) return toLocal("failed");
        tg.username = u.trim();
      }
      if (!isKey() && tg.password === undefined) {
        const p = await ask(t("term.password", { who: who(tg) }), true);
        if (p === null) return toLocal("failed");
        tg.password = p;
      }
    }
    last.current = tg;
    onState.current("connecting", titleOf(tg));
    for (;;) {
      mode.current = "busy";
      dim(t("term.connecting", { who: who(tg) }));
      try {
        try {
          fit.current?.fit();
        } catch {}
        sid.current = await api.sshOpen(tg, tm.cols, tm.rows);
        mode.current = "remote";
        last.current = tg;
        justEnded.current = false;
        onState.current("open", titleOf(tg));
        if (changed) setSave(tg);
        tm.focus();
        return;
      } catch (e) {
        const r = shellError(e);
        if (r.kind === "auth") {
          if (isKey()) {
            red(t("term.deniedKey"));
            const pp = await ask(t("term.passphrase"), true);
            if (pp === null) return toLocal("failed");
            tg = { ...tg, passphrase: pp };
          } else {
            red(t("term.denied"));
            const cur = tg.username ?? driveOf(tg)?.config.username ?? "";
            const u = await ask(cur ? t("term.loginAs", { u: cur }) : t("term.loginAsEmpty"));
            if (u === null) return toLocal("failed");
            const user = u.trim() || cur;
            const p = await ask(t("term.password", { who: who({ ...tg, username: user }) }), true);
            if (p === null) return toLocal("failed");
            tg = { ...tg, username: user, password: p };
          }
          changed = true;
        } else if (r.kind === "hostKeyUnknown" && r.fingerprint) {
          yellow(t("term.hostUnknown", { host: who(tg) }));
          w(`  \x1b[1m${r.fingerprint}\x1b[0m\r\n`);
          const a = await ask(t("term.continue"));
          if (!a || !/^y(es)?$/i.test(a.trim())) {
            dim(t("term.cancelled"));
            return toLocal("failed");
          }
          tg = { ...tg, trustFingerprint: r.fingerprint };
          changed = true;
        } else if (r.kind === "hostKeyMismatch" && r.fingerprint) {
          w("\x1b[1;31m@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\x1b[0m\r\n");
          red(t("term.mismatch"));
          w(`  \x1b[1m${r.fingerprint}\x1b[0m\r\n`);
          const a = await ask(t("term.mismatchAsk"));
          if (a?.trim() !== "yes") {
            dim(t("term.cancelled"));
            return toLocal("failed");
          }
          tg = { ...tg, trustFingerprint: r.fingerprint };
          changed = true;
        } else if (r.kind === "hostUnreachable" || r.kind === "network" || r.kind === "timeout") {
          red(`${t("term.unreach")}: ${errorText(t, r.kind)} (${r.message})`);
          dim(t("term.retry"));
          const a = await ask("\x1b[90maddress>\x1b[0m ");
          if (a === null) return toLocal("failed");
          if (a.trim()) {
            const addr = parseAddress(a);
            if (!addr) {
              red(t("term.usage"));
              continue;
            }
            const sameHost = addr.host === (tg.host ?? driveOf(tg)?.config.host);
            tg = { ...tg, host: addr.host, port: addr.port ?? (sameHost ? tg.port : undefined), username: addr.username ?? tg.username };
            if (!sameHost) delete tg.trustFingerprint;
            changed = true;
          }
        } else if (r.kind === "unsupported") {
          red(t("console.noShell"));
          return toLocal("failed");
        } else {
          red(`${errorText(t, r.kind)} (${r.message})`);
          return toLocal("failed");
        }
      }
    }
  };

  const run = async (cmdline: string) => {
    // Words, or "quoted words" (drive names with spaces).
    const parts = [...cmdline.matchAll(/"([^"]*)"|'([^']*)'|(\S+)/g)].map((m) => m[1] ?? m[2] ?? m[3]);
    const [cmd, ...args] = parts;
    if (!cmd) {
      if (justEnded.current && last.current) return connect(last.current);
      return prompt();
    }
    justEnded.current = false;
    switch (cmd.toLowerCase()) {
      case "help":
      case "?":
        w(t("term.help") + "\r\n");
        return prompt();
      case "clear":
      case "cls":
        term.current?.clear();
        return prompt();
      case "drives":
      case "ls": {
        const sftp = drivesRef.current.filter((d) => d.config.kind === "sftp");
        if (!sftp.length) dim(t("term.noDrives"));
        sftp.forEach((d, i) =>
          w(`  \x1b[1m${i + 1}\x1b[0m  ${d.config.name}  \x1b[90m${d.config.username}@${d.config.host}${d.config.port ? ":" + d.config.port : ""}\x1b[0m\r\n`),
        );
        return prompt();
      }
      case "exit":
      case "quit":
        return onClose.current();
      case "ssh":
      case "connect":
      case "open": {
        const tg = parseSsh(args, drivesRef.current);
        if (!tg) {
          red(t("term.usage"));
          return prompt();
        }
        return connect(tg);
      }
      default:
        red(t("term.notFound", { c: cmd }));
        return prompt();
    }
  };

  /** Keystrokes while there is no SSH session (prompt / questions). */
  const local = (data: string) => {
    if (mode.current === "busy") return;
    const tm = term.current!;
    // Arrow keys: history at the prompt.
    if (data === "\x1b[A" || data === "\x1b[B") {
      if (mode.current !== "local" || !history.current.length) return;
      histAt.current = Math.max(0, Math.min(history.current.length, histAt.current + (data === "\x1b[A" ? -1 : 1)));
      const next = history.current[histAt.current] ?? "";
      w("\b \b".repeat([...line.current].reduce((a, c) => a + cols(c), 0)) + next);
      line.current = next;
      return;
    }
    if (data.startsWith("\x1b")) return;
    for (const ch of data) {
      if (ch === "\r" || ch === "\n") {
        w("\r\n");
        const v = line.current;
        line.current = "";
        if (mode.current === "ask") {
          const r = asking.current;
          asking.current = null;
          mode.current = "busy";
          secret.current = false;
          r?.(v);
        } else {
          if (v.trim()) {
            history.current.push(v);
            histAt.current = history.current.length;
          }
          run(v);
        }
        return;
      } else if (ch === "\x7f" || ch === "\b") {
        const chars = [...line.current];
        const gone = chars.pop();
        if (gone !== undefined) {
          line.current = chars.join("");
          if (!secret.current) w("\b \b".repeat(cols(gone)));
        }
      } else if (ch === "\x03") {
        w("^C\r\n");
        line.current = "";
        if (mode.current === "ask") {
          const r = asking.current;
          asking.current = null;
          mode.current = "busy";
          secret.current = false;
          r?.(null);
        } else prompt();
        return;
      } else if (ch === "\x0c") {
        tm.clear();
      } else if (ch >= " ") {
        line.current += ch;
        if (!secret.current) w(ch);
      }
    }
  };

  useEffect(() => {
    if (!host.current) return;
    const tm = new Terminal({
      cursorBlink: true,
      fontFamily: 'ui-monospace, "Cascadia Mono", Consolas, "D2Coding", "Malgun Gothic", monospace',
      fontSize: 13,
      scrollback: 5000,
      theme: { background: "#0d1220", foreground: "#e2e8f0", cursor: "#7aa2ff", selectionBackground: "#2a3a66" },
    });
    const f = new FitAddon();
    tm.loadAddon(f);
    tm.open(host.current);
    term.current = tm;
    fit.current = f;
    try {
      f.fit();
    } catch {}
    const sub = tm.onData((d) => {
      if (mode.current === "remote" && sid.current != null) api.sshWrite(sid.current, d).catch(() => {});
      else local(d);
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
      dim(t("term.again"));
      justEnded.current = true;
      toLocal("ended");
    });
    if (props.initial) connect(props.initial);
    else {
      dim(t("term.banner"));
      onState.current("local", t("console.local"));
      prompt();
    }
    return () => {
      sub.dispose();
      ro.disconnect();
      unData.then((u) => u());
      unExit.then((u) => u());
      asking.current?.(null);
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

  const saveNow = async () => {
    if (!save) return;
    try {
      await api.sshSave(save);
      setSaved(true);
      window.setTimeout(() => setSave(null), 1600);
    } catch (e) {
      setSave(null);
      red(String(e));
    }
  };

  const saveDrive = save && driveOf(save);
  return (
    <div className="tab-body" style={{ display: props.active ? undefined : "none" }}>
      {save && (
        <div className="tab-bar-msg">
          <span>{saved ? t("console.saved") : saveDrive ? t("console.saveDrive", { name: saveDrive.config.name }) : t("console.saveNew", { who: who(save) })}</span>
          {!saved && (
            <>
              <button className="btn small primary" onClick={saveNow}>
                {t("console.save")}
              </button>
              <button className="btn small" onClick={() => setSave(null)}>
                {t("console.no")}
              </button>
            </>
          )}
        </div>
      )}
      <div className="term-wrap">
        <div ref={host} className="term" />
      </div>
    </div>
  );
}

/** Tabs of SSH consoles. Stays mounted while another page is shown. */
export default function Console(props: {
  drives: DriveView[];
  visible: boolean;
  onCount?: (open: number) => void;
  /** From a drive card's "Console" button: open a tab for that drive. */
  openRequest?: { driveId: string; n: number } | null;
}) {
  const t = useT();
  const sftp = props.drives.filter((d) => d.config.kind === "sftp");
  const [tabs, setTabs] = useState<Tab[]>([]);
  const [active, setActive] = useState<number | null>(null);
  // "+" menu position (fixed: the tab strip scrolls and would clip it).
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const nextKey = useRef(1);

  const open = (target: ShellTarget | null) => {
    const key = nextKey.current++;
    const d = props.drives.find((x) => x.config.id === target?.driveId);
    setTabs((ts) => [...ts, { key, target, phase: target ? "connecting" : "local", title: d?.config.name ?? t("console.local") }]);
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

  const lastReq = useRef(0);
  useEffect(() => {
    const r = props.openRequest;
    if (r && r.n !== lastReq.current) {
      lastReq.current = r.n;
      open({ driveId: r.driveId });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.openRequest]);

  const setState = (key: number, phase: Phase, title: string) => setTabs((ts) => ts.map((x) => (x.key === key ? { ...x, phase, title } : x)));

  const onCount = useRef(props.onCount);
  onCount.current = props.onCount;
  const live = tabs.filter((x) => x.phase === "open").length;
  useEffect(() => onCount.current?.(live), [live]);

  // Ctrl+Shift+T new tab (same target), Ctrl+Shift+W close, Ctrl+Tab / Ctrl+Shift+Tab switch.
  useEffect(() => {
    if (!props.visible) return;
    const h = (e: KeyboardEvent) => {
      if (!e.ctrlKey) return;
      const cur = tabs.find((x) => x.key === active);
      if (e.shiftKey && e.key.toLowerCase() === "t") open(cur?.target ?? null);
      else if (e.shiftKey && e.key.toLowerCase() === "w") {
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

  // Same title twice: number them.
  const label = (tab: Tab) => {
    const same = tabs.filter((x) => x.title === tab.title);
    return tab.title + (same.length > 1 ? ` (${same.indexOf(tab) + 1})` : "");
  };

  const address = (d: DriveView) => `${d.config.username}@${d.config.host}${d.config.port ? `:${d.config.port}` : ""}`;

  return (
    <div className="page console-page" style={{ display: props.visible ? undefined : "none" }}>
      <header className="page-head">
        <div>
          <h1>{t("console.title")}</h1>
          <p className="muted">{t("console.subtitle")}</p>
        </div>
      </header>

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
            title={label(tab)}
          >
            <span className={`dot ${tab.phase === "open" ? "ok" : tab.phase === "connecting" ? "busy" : tab.phase === "failed" ? "err" : ""}`} />
            <span className="tab-title">{label(tab)}</span>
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
              setMenu((m) => (m ? null : { x: Math.min(r.left, window.innerWidth - 270), y: r.bottom + 4 }));
            }}
          >
            <IconPlus />
          </button>
          {menu && (
            <>
              <div className="menu-backdrop" onClick={() => setMenu(null)} />
              <div className="menu" style={{ left: menu.x, top: menu.y }}>
                <button onClick={() => open(null)}>
                  <strong>{t("console.direct")}</strong>
                  <span className="muted small">{t("console.directDesc")}</span>
                </button>
                {sftp.length > 0 && <div className="menu-sep" />}
                {sftp.map((d) => (
                  <button key={d.config.id} onClick={() => open({ driveId: d.config.id })}>
                    <strong>{d.config.name}</strong>
                    <span className="muted small">{address(d)}</span>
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
            <button className="kind-card" onClick={() => open(null)}>
              <IconTerminal size={22} />
              <div>
                <strong>{t("console.direct")}</strong>
                <span className="muted mono">ssh user@host</span>
              </div>
            </button>
            {sftp.map((d) => (
              <button key={d.config.id} className="kind-card" onClick={() => open({ driveId: d.config.id })}>
                <IconTerminal size={22} />
                <div>
                  <strong>{d.config.name}</strong>
                  <span className="muted">{address(d)}</span>
                </div>
              </button>
            ))}
          </div>
        </div>
      )}

      {tabs.map((tab) => (
        <ConsoleTab
          key={tab.key}
          drives={props.drives}
          initial={tab.target}
          active={tab.key === active && props.visible}
          onState={(p, title) => setState(tab.key, p, title)}
          onClose={() => close(tab.key)}
        />
      ))}
      {tabs.length > 0 && <div className="console-hint">{t("console.keys")}</div>}
    </div>
  );
}

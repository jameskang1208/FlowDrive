import { useEffect, useMemo, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, DriveConfig, DriveKind, newDrive, PlatformInfo, S3Preset, Secrets, TestResult } from "./api";
import { errorText, Key, useT } from "./i18n";
import { IconAlert, IconCheck, IconShield, KindBadge } from "./icons";

const KINDS: DriveKind[] = ["sftp", "webdav", "ftp", "s3"];
const KIND_NAME: Record<DriveKind, string> = { sftp: "SFTP", webdav: "WebDAV", ftp: "FTP · FTPS", s3: "S3" };

function Field(props: { label: string; error?: string; children: React.ReactNode; hint?: string; wide?: boolean }) {
  return (
    <label className={`field ${props.wide ? "wide" : ""} ${props.error ? "has-error" : ""}`}>
      <span className="label">{props.label}</span>
      {props.children}
      {props.error ? <span className="field-error">{props.error}</span> : props.hint ? <span className="hint">{props.hint}</span> : null}
    </label>
  );
}

function validate(c: DriveConfig): Record<string, Key> {
  const e: Record<string, Key> = {};
  const req = (k: keyof DriveConfig, v: string) => {
    if (!v.trim()) e[k] = "f.required";
  };
  req("name", c.name);
  if (c.kind === "sftp" || c.kind === "ftp") req("host", c.host);
  if (c.kind === "sftp") {
    req("username", c.username);
    if (c.sftpAuth === "key") req("keyPath", c.keyPath);
  }
  if (c.kind === "webdav") {
    req("url", c.url);
    if (c.url.trim() && !/^https?:\/\/.+/i.test(c.url.trim())) e.url = "f.invalid";
  }
  if (c.kind === "s3") {
    req("endpoint", c.endpoint);
    req("bucket", c.bucket);
    req("username", c.username);
    if (c.endpoint.trim() && !/^https?:\/\/.+/i.test(c.endpoint.trim())) e.endpoint = "f.invalid";
  }
  if (c.proxy.mode === "http" && !/^https?:\/\/.+/i.test(c.proxy.url)) e.proxy = "f.invalid";
  return e;
}

export default function DriveWizard(props: { info: PlatformInfo; edit: DriveConfig | null; onClose: () => void; onSaved: () => void }) {
  const t = useT();
  const editing = !!props.edit;
  const [step, setStep] = useState<1 | 2>(editing ? 2 : 1);
  const [cfg, setCfg] = useState<DriveConfig>(props.edit ?? newDrive("sftp"));
  const [password, setPassword] = useState("");
  const [passphrase, setPassphrase] = useState("");
  const [stored, setStored] = useState({ hasPassword: false, hasPassphrase: false });
  const [presets, setPresets] = useState<S3Preset[]>([]);
  const [account, setAccount] = useState("");
  const [advanced, setAdvanced] = useState(false);
  const [touched, setTouched] = useState(false);
  const [testing, setTesting] = useState(false);
  const [result, setResult] = useState<TestResult | null>(null);
  const [fingerprint, setFingerprint] = useState<{ fp: string; mismatch: boolean; then: "test" | "save" } | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    api.s3Presets().then(setPresets);
    if (props.edit) api.secretStatus(props.edit.id).then(setStored);
  }, [props.edit]);

  const errors = useMemo(() => validate(cfg), [cfg]);
  const set = <K extends keyof DriveConfig>(k: K, v: DriveConfig[K]) => {
    setCfg((c) => ({ ...c, [k]: v }));
    setResult(null);
  };

  const preset = presets.find((p) => p.id === cfg.s3Provider);
  const applyPreset = (p: S3Preset, region = p.defaultRegion, acct = account) => {
    setCfg((c) => ({
      ...c,
      s3Provider: p.id,
      region,
      pathStyle: p.pathStyle,
      endpoint: p.endpoint ? p.endpoint.split("{region}").join(region).split("{account}").join(acct || "ACCOUNT_ID") : c.s3Provider === p.id ? c.endpoint : "",
    }));
    setResult(null);
  };

  const chooseKind = (k: DriveKind) => {
    const base = newDrive(k);
    setCfg((c) => ({ ...base, name: c.name }));
    if (k === "s3") {
      const aws = presets.find((p) => p.id === "aws");
      if (aws) setTimeout(() => applyPreset(aws), 0);
    }
    setStep(2);
  };

  // New drive: always send secrets. Edit: only when the user typed something.
  const secrets = (): Secrets | null => {
    if (!editing || password || passphrase) return { password, passphrase };
    return null;
  };

  const runTest = async (c = cfg) => {
    setTouched(true);
    if (Object.keys(validate(c)).length) return null;
    setTesting(true);
    setResult(null);
    try {
      const r = await api.testConnection(c, secrets());
      setResult(r);
      if (r.kind === "hostKeyUnknown" || r.kind === "hostKeyMismatch") {
        setFingerprint({ fp: r.fingerprint!, mismatch: r.kind === "hostKeyMismatch", then: "test" });
      }
      return r;
    } finally {
      setTesting(false);
    }
  };

  const save = async (connect: boolean, c = cfg) => {
    setTouched(true);
    if (Object.keys(validate(c)).length) return;
    setSaving(true);
    try {
      const saved = await api.saveDrive(c, secrets());
      setCfg(saved);
      if (connect) {
        const r = await api.connect(saved.id);
        if (!r.ok) {
          setResult(r);
          if (r.kind === "hostKeyUnknown" || r.kind === "hostKeyMismatch") {
            setFingerprint({ fp: r.fingerprint!, mismatch: r.kind === "hostKeyMismatch", then: "save" });
          }
          return;
        }
      }
      props.onSaved();
    } catch (e) {
      setResult({ ok: false, kind: "invalidConfig", message: String(e), fingerprint: null, entries: null, elapsedMs: 0 });
    } finally {
      setSaving(false);
    }
  };

  const trust = async () => {
    if (!fingerprint) return;
    const next = { ...cfg, hostKeySha256: fingerprint.fp };
    const then = fingerprint.then;
    setFingerprint(null);
    setCfg(next);
    if (then === "test") await runTest(next);
    else await save(true, next);
  };

  const err = (k: string) => (touched && errors[k] ? t(errors[k]) : undefined);
  const pwLabel = cfg.kind === "s3" ? t("f.secretKey") : t("f.password");
  const pwPlaceholder = editing && stored.hasPassword ? t("f.password.keep") : "";

  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && props.onClose()}>
      <div className="modal wizard" role="dialog" aria-modal>
        <header className="modal-head">
          <h2>{editing ? t("wizard.title.edit") : t("wizard.title.new")}</h2>
          {!editing && (
            <ol className="steps">
              <li className={step === 1 ? "cur" : "done"}>1. {t("wizard.step1")}</li>
              <li className={step === 2 ? "cur" : ""}>2. {t("wizard.step2")}</li>
            </ol>
          )}
        </header>

        {step === 1 && (
          <div className="modal-body">
            <div className="kind-grid">
              {KINDS.map((k) => (
                <button key={k} className="kind-card" onClick={() => chooseKind(k)}>
                  <KindBadge kind={k} size={44} />
                  <div>
                    <strong>{KIND_NAME[k]}</strong>
                    <span className="muted">{t(`wizard.kind.${k}` as Key)}</span>
                  </div>
                </button>
              ))}
            </div>
            <p className="muted small soon">{t("wizard.kind.soon")}</p>
          </div>
        )}

        {step === 2 && (
          <div className="modal-body form">
            <div className="form-kind">
              <KindBadge kind={cfg.kind} size={28} /> <strong>{KIND_NAME[cfg.kind]}</strong>
            </div>
            <div className="grid">
              <Field label={t("f.name")} error={err("name")} wide>
                <input autoFocus value={cfg.name} placeholder={t("f.name.ph")} onChange={(e) => set("name", e.target.value)} />
              </Field>

              {cfg.kind === "s3" && (
                <>
                  <Field label={t("f.provider")} wide>
                    <select value={cfg.s3Provider} onChange={(e) => {
                      const p = presets.find((x) => x.id === e.target.value);
                      if (p) applyPreset(p);
                    }}>
                      {presets.map((p) => (
                        <option key={p.id} value={p.id}>{p.name}</option>
                      ))}
                    </select>
                  </Field>
                  {preset?.needsAccount && (
                    <Field label={t("f.account")}>
                      <input value={account} onChange={(e) => {
                        setAccount(e.target.value);
                        applyPreset(preset, cfg.region, e.target.value);
                      }} />
                    </Field>
                  )}
                  <Field label={t("f.region")}>
                    {preset && preset.regions.length > 0 ? (
                      <select value={cfg.region} onChange={(e) => applyPreset(preset, e.target.value)}>
                        {preset.regions.map((r) => <option key={r}>{r}</option>)}
                      </select>
                    ) : (
                      <input value={cfg.region} onChange={(e) => set("region", e.target.value)} />
                    )}
                  </Field>
                  <Field label={t("f.endpoint")} error={err("endpoint")} wide>
                    <input value={cfg.endpoint} placeholder="https://" onChange={(e) => set("endpoint", e.target.value)} />
                  </Field>
                  <Field label={t("f.bucket")} error={err("bucket")}>
                    <input value={cfg.bucket} onChange={(e) => set("bucket", e.target.value)} />
                  </Field>
                  <Field label={t("f.accessKey")} error={err("username")}>
                    <input value={cfg.username} autoComplete="off" onChange={(e) => set("username", e.target.value)} />
                  </Field>
                </>
              )}

              {cfg.kind === "webdav" && (
                <Field label={t("f.url")} error={err("url")} wide>
                  <input value={cfg.url} placeholder={t("f.url.ph")} onChange={(e) => set("url", e.target.value)} />
                </Field>
              )}

              {(cfg.kind === "sftp" || cfg.kind === "ftp") && (
                <>
                  <Field label={t("f.host")} error={err("host")}>
                    <input value={cfg.host} placeholder="nas.example.com" onChange={(e) => set("host", e.target.value)} />
                  </Field>
                  <Field label={t("f.port")}>
                    <input
                      inputMode="numeric"
                      value={cfg.port ?? ""}
                      placeholder={cfg.kind === "sftp" ? "22" : cfg.ftpTls === "implicit" ? "990" : "21"}
                      onChange={(e) => set("port", e.target.value ? Math.min(65535, Number(e.target.value.replace(/\D/g, "")) || 0) || null : null)}
                    />
                  </Field>
                </>
              )}

              {cfg.kind === "ftp" && (
                <Field label={t("f.ftpTls")} wide>
                  <select value={cfg.ftpTls} onChange={(e) => set("ftpTls", e.target.value as DriveConfig["ftpTls"])}>
                    <option value="none">{t("f.ftpTls.none")}</option>
                    <option value="explicit">{t("f.ftpTls.explicit")}</option>
                    <option value="implicit">{t("f.ftpTls.implicit")}</option>
                  </select>
                </Field>
              )}

              {cfg.kind !== "s3" && (
                <Field label={t("f.username")} error={err("username")}>
                  <input value={cfg.username} autoComplete="off" onChange={(e) => set("username", e.target.value)} />
                </Field>
              )}

              {cfg.kind === "sftp" && (
                <Field label={t("f.auth")}>
                  <div className="seg">
                    {(["password", "key"] as const).map((m) => (
                      <button key={m} type="button" className={cfg.sftpAuth === m ? "on" : ""} onClick={() => set("sftpAuth", m)}>
                        {t(m === "password" ? "f.auth.password" : "f.auth.key")}
                      </button>
                    ))}
                  </div>
                </Field>
              )}

              {cfg.kind === "sftp" && cfg.sftpAuth === "key" ? (
                <>
                  <Field label={t("f.keyPath")} error={err("keyPath")} wide>
                    <div className="row">
                      <input value={cfg.keyPath} placeholder="~/.ssh/id_ed25519" onChange={(e) => set("keyPath", e.target.value)} />
                      <button type="button" className="btn" onClick={async () => {
                        const f = await open({ multiple: false, directory: false });
                        if (typeof f === "string") set("keyPath", f);
                      }}>{t("f.browse")}</button>
                    </div>
                  </Field>
                  <Field label={t("f.passphrase")} wide>
                    <input type="password" value={passphrase} placeholder={editing && stored.hasPassphrase ? t("f.password.keep") : ""} onChange={(e) => { setPassphrase(e.target.value); setResult(null); }} />
                  </Field>
                </>
              ) : (
                <Field label={pwLabel} wide={cfg.kind !== "sftp"}>
                  <input type="password" value={password} placeholder={pwPlaceholder} autoComplete="new-password" onChange={(e) => { setPassword(e.target.value); setResult(null); }} />
                </Field>
              )}

              {(cfg.kind === "webdav" || cfg.kind === "ftp") && (cfg.kind === "ftp" ? cfg.ftpTls !== "none" : true) && (
                <label className="check wide">
                  <input type="checkbox" checked={cfg.insecureTls} onChange={(e) => set("insecureTls", e.target.checked)} />
                  {t("f.insecure")}
                </label>
              )}
            </div>

            <button type="button" className={`disclosure ${advanced ? "open" : ""}`} onClick={() => setAdvanced(!advanced)}>
              {t("f.advanced")}
            </button>
            {advanced && (
              <div className="grid">
                <Field label={t("f.remoteRoot")} wide>
                  <input value={cfg.remoteRoot} placeholder={t("f.remoteRoot.ph")} onChange={(e) => set("remoteRoot", e.target.value)} />
                </Field>
                {props.info.mountStyle === "volume" ? (
                  <Field label={t("f.mount.volume")}>
                    <input value={cfg.mountPoint} placeholder={cfg.name || "FlowDrive"} onChange={(e) => set("mountPoint", e.target.value.replace(/[/:]/g, ""))} />
                  </Field>
                ) : (
                  <Field label={t("f.mount.letter")}>
                    <select value={cfg.mountPoint} onChange={(e) => set("mountPoint", e.target.value)}>
                      <option value="">{t("f.mount.auto")}</option>
                      {props.info.freeLetters.map((l) => <option key={l}>{l}</option>)}
                    </select>
                  </Field>
                )}
                {cfg.kind === "ftp" && (
                  <Field label={t("f.encoding")}>
                    <select value={cfg.ftpEncoding} onChange={(e) => set("ftpEncoding", e.target.value as DriveConfig["ftpEncoding"])}>
                      <option value="utf8">{t("f.encoding.utf8")}</option>
                      <option value="cp949">{t("f.encoding.cp949")}</option>
                    </select>
                  </Field>
                )}
                {cfg.kind === "s3" && (
                  <label className="check wide">
                    <input type="checkbox" checked={cfg.pathStyle} onChange={(e) => set("pathStyle", e.target.checked)} />
                    {t("f.pathStyle")}
                  </label>
                )}
                {(cfg.kind === "webdav" || cfg.kind === "s3") && (
                  <Field label={t("f.proxy")} error={err("proxy")} hint={t("f.proxy.only")} wide>
                    <div className="row">
                      <select value={cfg.proxy.mode} onChange={(e) => {
                        const m = e.target.value;
                        set("proxy", m === "http" ? { mode: "http", url: "http://" } : ({ mode: m } as DriveConfig["proxy"]));
                      }}>
                        <option value="system">{t("f.proxy.system")}</option>
                        <option value="none">{t("f.proxy.none")}</option>
                        <option value="http">{t("f.proxy.http")}</option>
                      </select>
                      {cfg.proxy.mode === "http" && (
                        <input value={cfg.proxy.url} placeholder="http://proxy.company.com:3128" onChange={(e) => set("proxy", { mode: "http", url: e.target.value })} />
                      )}
                    </div>
                  </Field>
                )}
                <label className="check">
                  <input type="checkbox" checked={cfg.readOnly} onChange={(e) => set("readOnly", e.target.checked)} />
                  {t("f.readOnly")}
                </label>
                <label className="check">
                  <input type="checkbox" checked={cfg.autoMount} onChange={(e) => set("autoMount", e.target.checked)} />
                  {t("f.autoMount")}
                </label>
              </div>
            )}

            {result && (
              <div className={`result ${result.ok ? "ok" : "bad"}`} role="status">
                {result.ok ? <IconCheck /> : <IconAlert />}
                <div>
                  <strong>{result.ok ? t("test.ok", { n: result.entries ?? 0, ms: result.elapsedMs }) : errorText(t, result.kind)}</strong>
                  {!result.ok && <div className="muted small mono">{result.message}</div>}
                </div>
              </div>
            )}
          </div>
        )}

        <footer className="modal-foot">
          {step === 2 && !editing ? (
            <button className="btn ghost" onClick={() => { setStep(1); setResult(null); }}>{t("btn.back")}</button>
          ) : <span />}
          <div className="spacer" />
          <button className="btn ghost" onClick={props.onClose}>{t("btn.cancel")}</button>
          {step === 2 && (
            <>
              <button className="btn" disabled={testing || saving} onClick={() => runTest()}>
                {testing ? <><span className="spinner" /> {t("btn.testing")}</> : t("btn.test")}
              </button>
              <button className="btn" disabled={saving || testing} onClick={() => save(false)}>{t("btn.save")}</button>
              <button className="btn primary" disabled={saving || testing} onClick={() => save(true)}>
                {saving && <span className="spinner" />} {t("btn.saveConnect")}
              </button>
            </>
          )}
        </footer>

        {fingerprint && (
          <div className="modal-backdrop inner">
            <div className="modal small" role="alertdialog">
              <div className="modal-body center">
                <div className={`shield ${fingerprint.mismatch ? "warn" : ""}`}><IconShield size={28} /></div>
                <h3>{t(fingerprint.mismatch ? "fp.mismatch.title" : "fp.title")}</h3>
                <p className="muted">{cfg.host}:{cfg.port ?? 22}</p>
                <code className="fp">{fingerprint.fp}</code>
                <p className="muted small">{t(fingerprint.mismatch ? "fp.mismatch.body" : "fp.body")}</p>
              </div>
              <footer className="modal-foot">
                <div className="spacer" />
                <button className="btn ghost" onClick={() => setFingerprint(null)}>{t("btn.cancel")}</button>
                <button className={`btn ${fingerprint.mismatch ? "danger" : "primary"}`} onClick={trust}>{t("fp.trust")}</button>
              </footer>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

import { invoke } from "@tauri-apps/api/core";
import { listen, UnlistenFn } from "@tauri-apps/api/event";

export type DriveKind = "sftp" | "webdav" | "ftp" | "s3";
export type Proxy = { mode: "none" } | { mode: "system" } | { mode: "http"; url: string };

export interface DriveConfig {
  id: string;
  name: string;
  kind: DriveKind;
  host: string;
  port: number | null;
  username: string;
  remoteRoot: string;
  mountPoint: string;
  readOnly: boolean;
  autoMount: boolean;
  sftpAuth: "password" | "key";
  keyPath: string;
  hostKeySha256: string | null;
  url: string;
  insecureTls: boolean;
  ftpTls: "none" | "explicit" | "implicit";
  ftpEncoding: "utf8" | "cp949";
  s3Provider: string;
  endpoint: string;
  region: string;
  bucket: string;
  pathStyle: boolean;
  proxy: Proxy;
}

export interface Secrets {
  password: string;
  passphrase: string;
}

export type ErrorKind =
  | "notFound" | "exists" | "notEmpty" | "permissionDenied" | "readOnly" | "auth" | "hostUnreachable"
  | "network" | "timeout" | "tls" | "hostKeyUnknown" | "hostKeyMismatch" | "invalidConfig" | "unsupported" | "other";

export interface TestResult {
  ok: boolean;
  kind: ErrorKind | null;
  message: string;
  fingerprint: string | null;
  entries: number | null;
  elapsedMs: number;
}

export type DriveState = "disconnected" | "connecting" | "connected" | "disconnecting" | "error";

export interface DriveView {
  config: DriveConfig;
  state: DriveState;
  link: "connected" | "reconnecting" | "offline" | null;
  location: string | null;
  pendingUploads: number;
  error: TestResult | null;
  hasPassword: boolean;
}

export interface Transfer {
  id: number;
  driveId: string;
  path: string;
  size: number;
  sent: number;
  state: "queued" | "uploading" | "waiting" | "done" | "failed";
  error: string | null;
  updated: number;
}

export interface PlatformInfo {
  os: "macos" | "windows";
  mountStyle: "volume" | "letter";
  freeLetters: string[];
  fileManager: string;
  secretStore: string;
}

export interface Settings {
  language: "auto" | "ko" | "en";
  launchAtLogin: boolean;
  closeToTray: boolean;
  cacheMb: number;
}

export interface SettingsView extends Settings {
  launchAtLoginActive: boolean;
  version: string;
}

export interface S3Preset {
  id: string;
  name: string;
  endpoint: string;
  defaultRegion: string;
  regions: string[];
  pathStyle: boolean;
  needsAccount: boolean;
}

export const api = {
  platformInfo: () => invoke<PlatformInfo>("platform_info"),
  listDrives: () => invoke<DriveView[]>("list_drives"),
  saveDrive: (config: DriveConfig, secrets: Secrets | null) => invoke<DriveConfig>("save_drive", { config, secrets }),
  deleteDrive: (id: string) => invoke<void>("delete_drive", { id }),
  testConnection: (config: DriveConfig, secrets: Secrets | null) => invoke<TestResult>("test_connection", { config, secrets }),
  connect: (id: string) => invoke<TestResult>("connect_drive", { id }),
  disconnect: (id: string) => invoke<void>("disconnect_drive", { id }),
  reveal: (id: string) => invoke<void>("reveal_drive", { id }),
  transfers: () => invoke<Transfer[]>("list_transfers"),
  getSettings: () => invoke<SettingsView>("get_settings"),
  saveSettings: (settings: Settings) => invoke<void>("save_settings", { settings }),
  s3Presets: () => invoke<S3Preset[]>("s3_presets"),
  secretStatus: (id: string) => invoke<{ hasPassword: boolean; hasPassphrase: boolean }>("secret_status", { id }),
  quit: () => invoke<void>("quit_app"),
};

export function on(event: string, fn: () => void): Promise<UnlistenFn> {
  return listen(event, () => fn());
}

export function newDrive(kind: DriveKind): DriveConfig {
  return {
    id: "",
    name: "",
    kind,
    host: "",
    port: null,
    username: "",
    remoteRoot: "",
    mountPoint: "",
    readOnly: false,
    autoMount: false,
    sftpAuth: "password",
    keyPath: "",
    hostKeySha256: null,
    url: "",
    insecureTls: false,
    ftpTls: "none",
    ftpEncoding: "utf8",
    s3Provider: "aws",
    endpoint: "",
    region: "",
    bucket: "",
    pathStyle: false,
    proxy: { mode: "system" },
  };
}

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  const u = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < u.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(v < 10 ? 1 : 0)} ${u[i]}`;
}

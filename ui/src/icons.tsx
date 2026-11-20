import type { DriveKind } from "./api";

type P = { size?: number };
const svg = (size: number, children: React.ReactNode) => (
  <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.8} strokeLinecap="round" strokeLinejoin="round" aria-hidden>
    {children}
  </svg>
);

export const IconDrive = ({ size = 18 }: P) =>
  svg(size, <>
    <rect x="3" y="13" width="18" height="7" rx="2" />
    <path d="M5.5 13 8 5h8l2.5 8" />
    <circle cx="17" cy="16.5" r="0.9" fill="currentColor" />
  </>);
export const IconTransfer = ({ size = 18 }: P) => svg(size, <><path d="M7 17V5M3.5 8.5 7 5l3.5 3.5" /><path d="M17 7v12M13.5 15.5 17 19l3.5-3.5" /></>);
export const IconSettings = ({ size = 18 }: P) =>
  svg(size, <>
    <circle cx="12" cy="12" r="3" />
    <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.6 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.6a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
  </>);
export const IconFiles = ({ size = 18 }: P) => svg(size, <><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" /><path d="M8 13h8" /></>);
export const IconTerminal = ({ size = 18 }: P) => svg(size, <><rect x="3" y="4" width="18" height="16" rx="2" /><path d="m7 9 3 3-3 3M12 15h5" /></>);
export const IconUpload = ({ size = 16 }: P) => svg(size, <><path d="M12 16V4M7.5 8.5 12 4l4.5 4.5" /><path d="M4 16v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2" /></>);
export const IconDownload = ({ size = 16 }: P) => svg(size, <><path d="M12 4v12M7.5 11.5 12 16l4.5-4.5" /><path d="M4 16v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2" /></>);
export const IconRefresh = ({ size = 16 }: P) => svg(size, <><path d="M20 11a8 8 0 0 0-14.9-3.5M4 4v4h4" /><path d="M4 13a8 8 0 0 0 14.9 3.5M20 20v-4h-4" /></>);
export const IconUp = ({ size = 16 }: P) => svg(size, <path d="M12 19V5M5.5 11.5 12 5l6.5 6.5" />);
export const IconFile = ({ size = 16 }: P) => svg(size, <><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z" /><path d="M14 3v5h5" /></>);
export const IconPlus =({ size = 16 }: P) => svg(size, <path d="M12 5v14M5 12h14" />);
export const IconFolder = ({ size = 16 }: P) => svg(size, <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />);
export const IconEdit = ({ size = 16 }: P) => svg(size, <><path d="M12 20h9" /><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z" /></>);
export const IconTrash = ({ size = 16 }: P) => svg(size, <><path d="M3 6h18M8 6V4h8v2M19 6l-1 14H6L5 6" /></>);
export const IconPower = ({ size = 16 }: P) => svg(size, <><path d="M12 3v9" /><path d="M5.6 6.6a9 9 0 1 0 12.8 0" /></>);
export const IconCheck = ({ size = 16 }: P) => svg(size, <path d="m5 12.5 4.5 4.5L19 7.5" />);
export const IconAlert = ({ size = 16 }: P) => svg(size, <><path d="M12 9v4M12 17h.01" /><path d="M10.3 3.9 2.4 18a2 2 0 0 0 1.7 3h15.8a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z" /></>);
export const IconShield = ({ size = 16 }: P) => svg(size, <path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z" />);
export const IconLock = ({ size = 14 }: P) => svg(size, <><rect x="4" y="11" width="16" height="10" rx="2" /><path d="M8 11V7a4 4 0 0 1 8 0v4" /></>);

const kindColor: Record<DriveKind, string> = { sftp: "#0ea5e9", webdav: "#8b5cf6", ftp: "#f59e0b", s3: "#ef4444" };

export function KindBadge({ kind, size = 40 }: { kind: DriveKind; size?: number }) {
  const label = { sftp: "SFTP", webdav: "DAV", ftp: "FTP", s3: "S3" }[kind];
  return (
    <div className="kind-badge" style={{ width: size, height: size, background: kindColor[kind] }}>
      <span style={{ fontSize: size * (label.length > 3 ? 0.26 : 0.3) }}>{label}</span>
    </div>
  );
}

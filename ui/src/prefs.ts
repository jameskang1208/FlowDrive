// Per-PC look preferences (theme, zoom). Kept in localStorage: they only
// affect this window, never the drives, so they don't belong in settings.json.

export type Theme = "system" | "light" | "dark";
export const ZOOMS = [0.8, 0.9, 1, 1.1, 1.25, 1.4, 1.6];

function read(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}
function write(key: string, v: string) {
  try {
    localStorage.setItem(key, v);
  } catch {}
}

export function loadTheme(): Theme {
  const v = read("fd.theme");
  return v === "light" || v === "dark" ? v : "system";
}

export function loadZoom(): number {
  const v = Number(read("fd.zoom"));
  return ZOOMS.includes(v) ? v : 1;
}

export function applyTheme(t: Theme) {
  if (t === "system") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = t;
  write("fd.theme", t);
}

export async function applyZoom(z: number) {
  write("fd.zoom", String(z));
  try {
    const { getCurrentWebview } = await import("@tauri-apps/api/webview");
    await getCurrentWebview().setZoom(z);
    (document.documentElement.style as CSSStyleDeclaration & { zoom: string }).zoom = "";
  } catch {
    // Dev bridge / plain browser: CSS zoom.
    (document.documentElement.style as CSSStyleDeclaration & { zoom: string }).zoom = String(z);
  }
}

export function stepZoom(z: number, dir: 1 | -1): number {
  const i = ZOOMS.findIndex((x) => x >= z - 0.001);
  const at = i < 0 ? ZOOMS.indexOf(1) : i;
  return ZOOMS[Math.max(0, Math.min(ZOOMS.length - 1, at + dir))];
}

/** "방금", "3분 전" … from unix seconds. */
export function timeAgo(secs: number, lang: "ko" | "en"): string {
  const d = Math.max(0, Date.now() / 1000 - secs);
  const ko = lang === "ko";
  if (d < 45) return ko ? "방금" : "just now";
  if (d < 3600) return ko ? `${Math.round(d / 60)}분 전` : `${Math.round(d / 60)} min ago`;
  if (d < 86400) return ko ? `${Math.round(d / 3600)}시간 전` : `${Math.round(d / 3600)} h ago`;
  return new Date(secs * 1000).toLocaleDateString();
}

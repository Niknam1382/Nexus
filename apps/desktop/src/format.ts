// Small presentation helpers. Everything the UI shows as a number goes through
// here so units stay consistent (MiB for planner values, GB for disk sizes).

export const CTX_OPTIONS = [8192, 16384, 32768, 65536, 131072] as const;

export function fmtCtx(tokens: number): string {
  if (tokens >= 1024) {
    const k = tokens / 1024;
    return `${Number.isInteger(k) ? k : k.toFixed(1)}K`;
  }
  return String(tokens);
}

export function fmtMb(mb: number): string {
  if (mb >= 1024) return `${(mb / 1024).toFixed(1)} GB`;
  return `${Math.round(mb)} MB`;
}

export function fmtBytes(bytes: number): string {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(2)} GB`;
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(0)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${bytes} B`;
}

export function fmtSpeed(bytesPerSec: number): string {
  if (bytesPerSec <= 0) return "—";
  return `${(bytesPerSec / 1024 ** 2).toFixed(1)} MB/s`;
}

/** Show one pair of byte counts in the same unit, so "0.00 / 2.33 GB" never reads
 *  as "2 MB / 2.33 GB". */
export function fmtPair(done: number, total: number): string {
  if (total >= 1024 ** 3) {
    const gb = (n: number) => (n / 1024 ** 3).toFixed(2);
    return `${gb(done)} / ${gb(total)} GB`;
  }
  if (total >= 1024 ** 2) {
    const mb = (n: number) => String(Math.round(n / 1024 ** 2));
    return `${mb(done)} / ${mb(total)} MB`;
  }
  return `${done} / ${total} B`;
}

/** One separator style for paths: Windows reports `%APPDATA%\Nexus` but the data
 *  dir we build from an env var keeps its forward slashes, which used to render as
 *  `D:/GitHub Desktop/Nexus/.local-data\models`. */
export function displayPath(path: string | null | undefined): string {
  if (!path) return "—";
  return path.replace(/\\/g, "/");
}

export function fmtTokS(tokPerSec: number): string {
  return `${tokPerSec.toFixed(1)} tok/s`;
}

export function fmtParams(total: number, active: number): string {
  if (Math.abs(total - active) < 0.05) return `${total.toFixed(1)}B`;
  return `${total.toFixed(0)}B total · ${active.toFixed(1)}B active`;
}

export function fmtUptime(readySince: number | null): string {
  if (!readySince) return "—";
  const secs = Math.max(0, Math.floor(Date.now() / 1000) - readySince);
  if (secs < 60) return `${secs}s`;
  if (secs < 3600) return `${Math.floor(secs / 60)}m ${secs % 60}s`;
  return `${Math.floor(secs / 3600)}h ${Math.floor((secs % 3600) / 60)}m`;
}

export function ratio(used: number, total: number): number {
  if (total <= 0) return 0;
  return Math.min(1.5, used / total);
}

export type Level = "ok" | "warn" | "bad";

export function levelFor(r: number): Level {
  if (r >= 0.95) return "bad";
  if (r >= 0.8) return "warn";
  return "ok";
}

export function fmtEta(downloaded: number, total: number | null, speed: number): string {
  if (!total || speed <= 0) return "—";
  const remaining = Math.max(0, total - downloaded);
  const secs = Math.round(remaining / speed);
  if (secs < 60) return `${secs}s left`;
  if (secs < 3600) return `${Math.floor(secs / 60)}m left`;
  return `${(secs / 3600).toFixed(1)}h left`;
}

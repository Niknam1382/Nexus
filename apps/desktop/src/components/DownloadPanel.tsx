import { useEffect, useRef, useState } from "react";
import type { DownloadProgress, LocalModels } from "../types";
import { fmtBytes, fmtEta, fmtPair, fmtSpeed, displayPath } from "../format";
import { api } from "../api";

interface Props {
  local: LocalModels | null;
  downloads: DownloadProgress[];
  onRefresh: () => void;
  onImported: (message: string) => void;
  onError: (message: string) => void;
}

// The API serialises DownloadState as snake_case (see nexus-download::downloader).
const STATE_CLASS: Record<string, string> = {
  done: "ok",
  failed: "bad",
  cancelled: "warn",
  verifying: "warn",
};

export default function DownloadPanel({ local, downloads, onRefresh, onImported, onError }: Props) {
  const [path, setPath] = useState("");
  const [busy, setBusy] = useState(false);
  const dropRef = useRef<HTMLDivElement | null>(null);

  const importFile = async (source: string) => {
    const trimmed = source.trim();
    if (!trimmed) return;
    setBusy(true);
    try {
      const res = await api.importPath(trimmed);
      onImported(`Imported ${res.model.model_id} (${res.model.quant}) — it is ready to load.`);
      setPath("");
      onRefresh();
    } catch (e) {
      onError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  // Tauri hands us real filesystem paths through its native drag-drop event; the
  // browser cannot, so outside Tauri the path field is the way in.
  useEffect(() => {
    if (!("__TAURI_INTERNALS__" in window)) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;

    void (async () => {
      try {
        const { getCurrentWebview } = await import("@tauri-apps/api/webview");
        const off = await getCurrentWebview().onDragDropEvent((event) => {
          const payload = event.payload as { type: string; paths?: string[] };
          if (payload.type === "drop" && payload.paths && payload.paths.length > 0) {
            void importFile(payload.paths[0]);
          }
        });
        if (disposed) off();
        else unlisten = off;
      } catch {
        // Not running inside Tauri (plain vite dev) — the path field still works.
      }
    })();

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  return (
    <section className="panel">
      <header className="panel-head">
        <h2>Models on disk</h2>
        <span className="pill">{local ? `${local.models.filter((m) => m.present).length} present` : "…"}</span>
      </header>

      <div className="panel-body">
        <div className="dir-row">
          <code title={displayPath(local?.models_dir)}>{displayPath(local?.models_dir)}</code>
          <button
            type="button"
            className="ghost small"
            onClick={() => {
              if (local) void navigator.clipboard.writeText(displayPath(local.models_dir));
            }}
          >
            Copy
          </button>
        </div>

        {downloads.length === 0 ? (
          <div className="empty small">No downloads yet. Pick a model above and press Download.</div>
        ) : (
          <ul className="downloads">
            {downloads.map((d) => {
              const [modelId, quant] = d.file.split(":");
              const total = d.total ?? 0;
              const pct = total > 0 ? Math.min(100, (d.downloaded / total) * 100) : 0;
              return (
                <li key={d.file}>
                  <div className="dl-top">
                    <span className="dl-name">
                      {modelId} <em>{quant}</em>
                    </span>
                    <span className={`dl-state ${STATE_CLASS[d.state] ?? ""}`}>{d.state}</span>
                  </div>
                  <div className="meter">
                    <i className={d.state === "failed" ? "bad" : "ok"} style={{ width: `${pct}%` }} />
                  </div>
                  <div className="dl-meta mono">
                    <span>
                      {total > 0 ? fmtPair(d.downloaded, total) : fmtBytes(d.downloaded)}
                    </span>
                    <span>
                      {d.state === "downloading"
                        ? `${fmtSpeed(d.bytes_per_sec)} · ${fmtEta(d.downloaded, d.total, d.bytes_per_sec)}`
                        : d.state === "done"
                          ? "verified"
                          : ""}
                    </span>
                  </div>
                  {d.error ? <div className="alert bad small">{d.error}</div> : null}
                </li>
              );
            })}
          </ul>
        )}

        <div
          className="dropzone"
          ref={dropRef}
          onDragOver={(e) => e.preventDefault()}
          onDrop={(e) => {
            e.preventDefault();
            const file = e.dataTransfer.files?.[0] as (File & { path?: string }) | undefined;
            if (file?.path) void importFile(file.path);
            else onError("The webview hides local paths — paste the .gguf path below instead.");
          }}
        >
          <strong>Import a GGUF</strong>
          <span className="hint">
            Drop a file here (desktop app) or paste its path. Interrupted downloads resume automatically.
          </span>
          <div className="import-row">
            <input
              type="text"
              value={path}
              placeholder="D:\models\gpt-oss-20b-MXFP4.gguf"
              onChange={(e) => setPath(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void importFile(path);
              }}
              spellCheck={false}
            />
            <button type="button" className="primary small" disabled={busy || path.trim() === ""} onClick={() => void importFile(path)}>
              {busy ? "Importing…" : "Import"}
            </button>
          </div>
        </div>

        {local && local.missing > 0 ? (
          <p className="hint">
            {local.missing} manifest entr{local.missing === 1 ? "y" : "ies"} point at missing files — re-download
            or remove the entry.
          </p>
        ) : null}
      </div>
    </section>
  );
}

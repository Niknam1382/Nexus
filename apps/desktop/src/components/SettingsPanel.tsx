import { useEffect, useState } from "react";
import type { KvType, Pinning, Settings, SystemInfo } from "../types";
import { api } from "../api";
import { displayPath } from "../format";

interface Props {
  settings: Settings;
  onChange: (patch: Partial<Settings>) => void;
  system: SystemInfo | null;
  onNotice: (message: string) => void;
  onError: (message: string) => void;
}

export default function SettingsPanel({ settings, onChange, system, onNotice, onError }: Props) {
  const [threads, setThreads] = useState<string>(String(settings.threads));
  const [modelsDir, setModelsDir] = useState<string>("");
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (system) setModelsDir(system.models_dir);
  }, [system]);

  const saveModelsDir = async () => {
    if (modelsDir.trim() === "") {
      onError("Models folder cannot be empty.");
      return;
    }
    setSaving(true);
    try {
      await api.saveConfig({ models_dir: modelsDir.trim() });
      onNotice("Models folder saved to config.json — restart Nexus to use it.");
    } catch (e) {
      onError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  };

  const saveThreads = async () => {
    const value = Number(threads);
    if (!Number.isFinite(value) || value < 0 || value > 512) {
      onError("Thread count must be between 0 (auto) and 512.");
      return;
    }
    setSaving(true);
    try {
      await api.saveConfig({ threads: value });
      onChange({ threads: value });
      onNotice("Thread count saved to config.json — restart Nexus for it to take effect.");
    } catch (e) {
      onError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <section className="panel">
      <header className="panel-head">
        <h2>Settings</h2>
        <span className="pill">apply on next load</span>
      </header>

      <div className="panel-body settings">
        <label className="field">
          <span className="field-label">KV cache quantization</span>
          <select
            value={settings.kv}
            onChange={(e) => onChange({ kv: e.target.value as KvType })}
          >
            <option value="q8_0">q8_0 — default (half of f16)</option>
            <option value="q4_0">q4_0 — smallest, slight quality loss</option>
            <option value="f16">f16 — full precision, doubles KV memory</option>
          </select>
        </label>
        {settings.kv === "f16" ? (
          <div className="alert warn small">
            f16 KV doubles the cache. At 64K that is typically an extra gigabyte or more, which will
            force a shorter context on a 4 GB card.
          </div>
        ) : null}

        <label className="field row">
          <span>
            <span className="field-label">Speculative decoding</span>
            <span className="hint">Qwen3-0.6B drafts tokens ahead; needs the draft GGUF downloaded.</span>
          </span>
          <input
            type="checkbox"
            checked={settings.speculative}
            onChange={(e) => onChange({ speculative: e.target.checked })}
          />
        </label>

        <label className="field">
          <span className="field-label">Expert pinning aggressiveness</span>
          <select
            value={settings.pinning}
            onChange={(e) => onChange({ pinning: e.target.value as Pinning })}
          >
            <option value="conservative">conservative — 70% of free VRAM</option>
            <option value="balanced">balanced — 90% (default)</option>
            <option value="aggressive">aggressive — fill VRAM</option>
          </select>
        </label>
        <p className="hint">
          Pinning is static for the engine's lifetime: whole expert layers stay in VRAM, so a long
          session never re-reads them from RAM.
        </p>

        <label className="field">
          <span className="field-label">CPU threads</span>
          <div className="inline">
            <input
              type="number"
              min={0}
              max={512}
              value={threads}
              onChange={(e) => setThreads(e.target.value)}
            />
            <button type="button" className="ghost small" onClick={() => void saveThreads()} disabled={saving}>
              {saving ? "Saving…" : "Save"}
            </button>
          </div>
          <span className="hint">
            0 = auto ({system ? system.config.threads || "physical cores minus one" : "auto"}). Written to
            config.json; the engine reads it at process start.
          </span>
        </label>

        <label className="field">
          <span className="field-label">Models folder</span>
          <div className="inline">
            <input
              type="text"
              value={displayPath(modelsDir)}
              onChange={(e) => setModelsDir(e.target.value)}
              spellCheck={false}
              title={displayPath(modelsDir)}
            />
            <button type="button" className="ghost small" onClick={() => void saveModelsDir()} disabled={saving}>
              Save
            </button>
          </div>
          <span className="hint">
            Written to config.json and applied on the next start. Existing GGUFs are not moved — copy
            them yourself, or point this at the folder that already has them.
          </span>
        </label>

        <dl className="mini">
          <div>
            <dt>Config</dt>
            <dd className="mono">{displayPath(system?.data_dir)}</dd>
          </div>
          <div>
            <dt>Engine port</dt>
            <dd className="mono">{system?.engine_port ?? "—"}</dd>
          </div>
          <div>
            <dt>API</dt>
            <dd className="mono">{system?.base_url ?? "—"}</dd>
          </div>
        </dl>
      </div>
    </section>
  );
}

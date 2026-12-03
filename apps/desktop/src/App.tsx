import { useCallback, useEffect, useRef, useState } from "react";
import type {
  CatalogResponse,
  DownloadProgress,
  EngineResponse,
  Hardware,
  LocalModels,
  Plan,
  Settings,
  SystemInfo,
} from "./types";
import { api, baseUrl, NexusApiError } from "./api";
import { loadSettings, saveSettings } from "./settings";
import { CTX_OPTIONS, fmtCtx } from "./format";
import HardwarePanel from "./components/HardwarePanel";
import EngineBar from "./components/EngineBar";
import ContextSlider from "./components/ContextSlider";
import ModelGrid from "./components/ModelGrid";
import ChatPanel from "./components/ChatPanel";
import DownloadPanel from "./components/DownloadPanel";
import SettingsPanel from "./components/SettingsPanel";

const CTX_KEY = "nexus.ctx";

interface Toast {
  text: string;
  kind: "ok" | "bad";
}

function message(e: unknown): string {
  if (e instanceof NexusApiError) return e.message;
  return e instanceof Error ? e.message : String(e);
}

function initialCtx(): number {
  const stored = Number(localStorage.getItem(CTX_KEY));
  return (CTX_OPTIONS as readonly number[]).includes(stored) ? stored : 65_536;
}

// Track speed for external downloads that report bytes_per_sec: 0.0
// We sample the download size at each poll interval and compute speed client-side.
type SpeedSample = { size: number; ts: number };
const speedSamples = useRef<Map<string, SpeedSample>>(new Map());

export default function App() {
  const [hw, setHw] = useState<Hardware | null>(null);
  const [system, setSystem] = useState<SystemInfo | null>(null);
  const [catalog, setCatalog] = useState<CatalogResponse | null>(null);
  const [local, setLocal] = useState<LocalModels | null>(null);
  const [engine, setEngine] = useState<EngineResponse | null>(null);
  const [downloads, setDownloads] = useState<DownloadProgress[]>([]);

  const [ctx, setCtx] = useState<number>(initialCtx);
  const [selected, setSelected] = useState<string | null>(null);
  const [settings, setSettings] = useState<Settings>(() => loadSettings());

  const [plan, setPlan] = useState<Plan | null>(null);
  const [planError, setPlanError] = useState<string | null>(null);
  const [planLoading, setPlanLoading] = useState(false);

  const [loadingId, setLoadingId] = useState<string | null>(null);
  const [restarting, setRestarting] = useState(false);
  const [bootError, setBootError] = useState<string | null>(null);
  const [toast, setToast] = useState<Toast | null>(null);

  const ctxRef = useRef(ctx);
  ctxRef.current = ctx;

  const notify = useCallback((text: string, kind: "ok" | "bad" = "ok") => {
    setToast({ text, kind });
  }, []);

  // ---- bootstrap ---------------------------------------------------------
  const bootstrap = useCallback(async () => {
    setBootError(null);
    try {
      const [hardware, sys] = await Promise.all([api.hardware(), api.system()]);
      setHw(hardware);
      setSystem(sys);

      const cat = await api.catalog(ctxRef.current);
      setCatalog(cat);
      setSelected((prev) => prev ?? cat.best);

      const [models, dls] = await Promise.all([api.localModels(), api.downloads()]);
      setLocal(models);
      setDownloads(dls.downloads);
    } catch (e) {
      setBootError(message(e));
    }
  }, []);

  useEffect(() => {
    void bootstrap();
  }, [bootstrap]);

  // The desktop shell may still be starting the backend when the window paints.
  // Keep retrying quietly instead of making the user press Retry.
  useEffect(() => {
    if (!bootError) return;
    let tries = 0;
    const id = window.setInterval(() => {
      tries += 1;
      if (tries > 20) {
        window.clearInterval(id);
        return;
      }
      void bootstrap();
    }, 1_500);
    return () => window.clearInterval(id);
  }, [bootError, bootstrap]);

  // ---- polling -----------------------------------------------------------
  useEffect(() => {
    let alive = true;
    const tick = async () => {
      try {
        const status = await api.engine();
        if (alive) setEngine(status);
      } catch {
        // Transient: the backend may be restarting itself.
      }
    };
    void tick();
    const id = window.setInterval(() => void tick(), 2_000);
    return () => {
      alive = false;
      window.clearInterval(id);
    };
  }, []);

  useEffect(() => {
    let alive = true;
    const tick = async () => {
      try {
        const res = await api.downloads();
        if (!alive) return;
        // Update speed samples from this poll interval and compute speed for external downloads
        const now = Date.now();
        const pollDownloads = res.downloads;
        for (const d of pollDownloads) {
          const existing = speedSamples.current.get(d.file);
          if (existing) {
            const dt = (now - existing.ts) / 1000; // seconds
            if (dt > 0 && d.downloaded > existing.size) {
              const speed = (d.downloaded - existing.size) / dt; // bytes/sec
              if (d.bytes_per_sec <= 0) {
                // Prefer backend speed if it's already non-zero; otherwise use client-computed
                d.bytes_per_sec = speed;
              }
            }
          }
          speedSamples.current.set(d.file, { size: d.downloaded, ts: now });
        }
        setDownloads(pollDownloads);
        if (pollDownloads.some((d) => d.state === "done")) {
          const models = await api.localModels();
          if (alive) setLocal(models);
        }
      } catch {
        // ignore: polled endpoint
      }
    };
    const id = window.setInterval(() => void tick(), 1_500);
    return () => {
      alive = false;
      window.clearInterval(id);
    };
  }, []);

  // ---- live plan preview -------------------------------------------------
  const planTarget = selected ?? catalog?.best ?? null;
  useEffect(() => {
    if (!planTarget) return;
    let cancelled = false;
    setPlanLoading(true);
    const timer = window.setTimeout(async () => {
      try {
        const next = await api.plan({
          model_id: planTarget,
          ctx,
          kv: settings.kv,
          speculative: settings.speculative,
          pinning: settings.pinning,
        });
        if (cancelled) return;
        setPlan(next);
        setPlanError(null);
      } catch (e) {
        if (cancelled) return;
        setPlan(null);
        setPlanError(message(e));
      } finally {
        if (!cancelled) setPlanLoading(false);
      }
    }, 220);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [planTarget, ctx, settings.kv, settings.speculative, settings.pinning, catalog?.best]);

  useEffect(() => {
    if (!toast) return;
    const id = window.setTimeout(() => setToast(null), 6_000);
    return () => window.clearTimeout(id);
  }, [toast]);

  const updateSettings = (patch: Partial<Settings>) => {
    setSettings((prev) => {
      const next = { ...prev, ...patch };
      saveSettings(next);
      return next;
    });
  };

  const changeCtx = (value: number) => {
    setCtx(value);
    localStorage.setItem(CTX_KEY, String(value));
  };

  const refreshCatalog = async (forCtx: number) => {
    try {
      const cat = await api.catalog(forCtx);
      setCatalog(cat);
      setSelected((prev) => prev ?? cat.best);
    } catch {
      // keep the previous catalog
    }
  };

  const loadModel = async (id: string) => {
    setLoadingId(id);
    try {
      const res = await api.load({
        model_id: id,
        ctx,
        kv: settings.kv,
        speculative: settings.speculative,
        pinning: settings.pinning,
      });
      const applied = res.plan?.ctx as number | undefined;
      notify(
        `Loading ${id}${applied ? ` at ${fmtCtx(applied)}` : ""} — the engine reports ready within a few seconds to a few minutes.`,
      );
      void refreshCatalog(ctx);
    } catch (e) {
      notify(message(e), "bad");
    } finally {
      setLoadingId(null);
    }
  };

  const downloadModel = async (id: string) => {
    const quant = catalog?.recommendation.find((c) => c.model_id === id)?.plan?.quant;
    try {
      await api.download(id, quant);
      notify(`${id} ${quant ?? ""} queued. Downloads resume where they stopped if interrupted.`);
      const dls = await api.downloads();
      setDownloads(dls.downloads);
    } catch (e) {
      notify(message(e), "bad");
    }
  };

  const restartEngine = async () => {
    setRestarting(true);
    try {
      await api.restart();
      notify("Engine restart requested — the supervisor relaunches the last known good config.");
    } catch (e) {
      notify(message(e), "bad");
    } finally {
      setRestarting(false);
    }
  };

  const stopEngine = async () => {
    try {
      await api.stop();
      notify("Engine stopping.");
    } catch (e) {
      notify(message(e), "bad");
    }
  };

  const refreshLocal = async () => {
    try {
      const models = await api.localModels();
      setLocal(models);
      const cat = await api.catalog(ctxRef.current);
      setCatalog(cat);
    } catch (e) {
      notify(message(e), "bad");
    }
  };

  const copyBase = async () => {
    try {
      await navigator.clipboard.writeText(`${baseUrl()}/v1`);
      notify("API base URL copied.");
    } catch {
      notify("Clipboard unavailable.", "bad");
    }
  };

  const modelName =
    catalog?.models.find((m) => m.id === planTarget)?.name ?? planTarget ?? null;

  if (bootError) {
    return (
      <div className="boot">
        <div className="boot-mark">N</div>
        <h1>Nexus backend is not reachable</h1>
        <p className="hint">
          The UI talks to the local orchestrator at <code>{baseUrl()}</code>. Start it with{" "}
          <code>nexus serve</code>, then retry.
        </p>
        <pre className="boot-error">{bootError}</pre>
        <button type="button" className="primary" onClick={() => void bootstrap()}>
          Retry
        </button>
      </div>
    );
  }

  return (
    <div className="app">
      <header className="topbar">
        <div className="brand">
          <div className="brand-mark">N</div>
          <div>
            <div className="brand-name">NEXUS</div>
            <div className="brand-sub">large MoE models, on your laptop</div>
          </div>
        </div>
        <div className="topbar-right">
          {hw ? (
            <span className="pill tier">
              {hw.tier} · {hw.gpu.name}
            </span>
          ) : null}
          <button type="button" className="ghost small mono" onClick={() => void copyBase()}>
            {baseUrl()}/v1
          </button>
        </div>
      </header>

      <main className="layout">
        <div className="col">
          <EngineBar
            engine={engine}
            restarting={restarting}
            onRestart={() => void restartEngine()}
            onStop={() => void stopEngine()}
          />
          <HardwarePanel hw={hw} />
          <ContextSlider
            hw={hw}
            ctx={ctx}
            onChange={changeCtx}
            plan={plan}
            planError={planError}
            planLoading={planLoading}
            modelName={modelName}
          />
          <ModelGrid
            catalog={catalog}
            local={local}
            selected={planTarget}
            loadingId={loadingId}
            engine={engine}
            ctx={ctx}
            downloads={downloads}
            onSelect={setSelected}
            onLoad={(id) => void loadModel(id)}
            onDownload={(id) => void downloadModel(id)}
          />
        </div>

        <div className="col">
          <ChatPanel engine={engine} />
          <DownloadPanel
            local={local}
            downloads={downloads}
            onRefresh={() => void refreshLocal()}
            onImported={(m) => notify(m)}
            onError={(m) => notify(m, "bad")}
          />
          <SettingsPanel
            settings={settings}
            onChange={updateSettings}
            system={system}
            onNotice={(m) => notify(m)}
            onError={(m) => notify(m, "bad")}
          />
        </div>
      </main>

      {toast ? <div className={`toast ${toast.kind}`}>{toast.text}</div> : null}
    </div>
  );
}
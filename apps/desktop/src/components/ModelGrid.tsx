import type { CatalogResponse, DownloadProgress, EngineResponse, LocalModels, ModelSpec } from "../types";
import { fmtCtx, fmtMb, fmtParams, fmtSpeed, fmtEta } from "../format";

interface Props {
  catalog: CatalogResponse | null;
  local: LocalModels | null;
  selected: string | null;
  loadingId: string | null;
  engine: EngineResponse | null;
  ctx: number;
  downloads: DownloadProgress[];
  onSelect: (id: string) => void;
  onLoad: (id: string) => void;
  onDownload: (id: string) => void;
}

const STATUS_LABEL: Record<string, string> = {
  Recommended: "Recommended",
  Fits: "Fits",
  Experimental: "Experimental",
  TooBig: "Does not fit",
};

function Card({
  model,
  choice,
  onDisk,
  selected,
  loaded,
  loading,
  progress,
  onSelect,
  onLoad,
  onDownload,
}: {
  model: ModelSpec;
  choice: CatalogResponse["recommendation"][number] | undefined;
  onDisk: boolean;
  selected: boolean;
  loaded: boolean;
  loading: boolean;
  progress: DownloadProgress | undefined;
  onSelect: () => void;
  onLoad: () => void;
  onDownload: () => void;
}) {
  const status = choice?.status ?? "TooBig";
  const plan = choice?.plan ?? null;
  const quant = plan?.quant ?? model.variants.find((v) => v.quant)?.quant ?? "?";
  const sizeMb = model.variants.find((v) => v.quant === quant)?.size_mb ?? 0;

  return (
    <article
      className={`card ${selected ? "selected" : ""} ${status === "TooBig" ? "dim" : ""}`}
      onClick={onSelect}
      role="button"
      tabIndex={0}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onSelect();
        }
      }}
    >
      <div className="card-top">
        <div>
          <h3>{model.name}</h3>
          <div className="card-params">{fmtParams(model.total_params_b, model.active_params_b)}</div>
        </div>
        <span className={`badge ${status.toLowerCase()}`}>{STATUS_LABEL[status]}</span>
      </div>

      <div className="card-meta">
        <span className="chip">{quant}</span>
        <span className="chip">{fmtMb(sizeMb)}</span>
        {model.arch === "moe" && (
          <span className="chip">{model.experts_per_tok}/{model.n_experts} experts</span>
        )}
        <span className="chip">{fmtCtx(model.native_ctx)} native</span>
      </div>

      {plan ? (
        <>

          <div className="card-rows">
            <div>
              <span>Speed</span>
              <span className="mono">{plan.estimated_tok_s} <em>est.</em> tok/s</span>
            </div>
            <div>
              <span>Memory</span>
              <span className="mono">
                {fmtMb(plan.vram_mb)} VRAM + {fmtMb(plan.ram_mb)} RAM
              </span>
            </div>
            <div>
              <span>Context</span>
              <span className="mono">
                {fmtCtx(plan.ctx)}
                {plan.fell_back ? ` (asked ${fmtCtx(plan.ctx_requested)})` : ""}
              </span>
            </div>
          </div>
          {plan.disk_streaming && (
            <div className="flag warn">Streams expert weights from disk</div>
          )}
          {plan.experimental && !plan.disk_streaming && (
            <div className="flag warn">Below the speed floor — usable, but slow</div>
          )}

          {plan.estimated_tok_s > 0 && plan.experimental && !plan.disk_streaming && (
            <div className="flag warn">Below speed floor</div>
          )}

        </>
      ) : (
        <p className="card-reason">{choice?.reason ?? "Not enough memory for this model."}</p>
      )}

      <div className="card-actions">
        {loaded ? (
          <span className="loaded">● Loaded</span>
        ) : onDisk ? (
          <button
            type="button"
            className="primary small"
            disabled={loading || status === "TooBig"}
            onClick={(e) => {
              e.stopPropagation();
              onLoad();
            }}
          >
            {loading ? "Loading…" : "Load model"}
          </button>
        ) : progress ? (
          // A download is already moving: show where it is instead of offering a
          // button that would queue the same file again.
          <span className="downloading mono">
            {progress.state === "verifying"
              ? "Verifying…"
              : progress.total
                ? progress.downloaded > 0
                  ? `Downloading ${Math.floor((progress.downloaded / progress.total) * 100)}%`
                  : `Downloading… ${progress.bytes_per_sec > 0 ? `at ${fmtSpeed(progress.bytes_per_sec)}` : ``}${fmtEta(progress.downloaded, progress.total, progress.bytes_per_sec)}`
                : "Downloading…"}
          </span>
        ) : (
          <button
            type="button"
            className="primary small"
            onClick={(e) => {
              e.stopPropagation();
              onDownload();
            }}
          >
            Download {quant}
          </button>
        )}
        {onDisk ? <span className="on-disk">on disk</span> : null}
      </div>
    </article>
  );
}

export default function ModelGrid({
  catalog,
  local,
  selected,
  loadingId,
  engine,
  downloads,
  onSelect,
  onLoad,
  onDownload,
}: Props) {
  if (!catalog) {
    return (
      <section className="panel">
        <header className="panel-head">
          <h2>Models</h2>
        </header>
        <div className="empty">Ranking the catalog for this machine…</div>
      </section>
    );
  }

  const byId = new Map(catalog.recommendation.map((c) => [c.model_id, c]));
  const inFlight = new Map<string, DownloadProgress>();
  for (const d of downloads) {
    if (d.state === "downloading" || d.state === "verifying" || d.state === "queued") {
      inFlight.set(d.file.split(":")[0], d);
    }
  }
  const loadedId = engine?.engine.state === "ready" ? engine.engine.model_id : null;
  const ordered = catalog.recommendation
    .map((c) => catalog.models.find((m) => m.id === c.model_id))
    .filter((m): m is ModelSpec => Boolean(m));

  return (
    <section className="panel">
      <header className="panel-head">
        <h2>Models</h2>
        <span className="panel-sub">
          best fit: <strong>{byId.get(catalog.best ?? "")?.name ?? "none"}</strong>
        </span>
      </header>
      <div className="panel-body">
        <div className="cards">
          {ordered.map((model) => (
            <Card
              key={model.id}
              model={model}
              choice={byId.get(model.id)}
              onDisk={local?.models.some((l) => l.model_id === model.id && l.present) ?? false}
              selected={selected === model.id}
              loaded={loadedId === model.id}
              loading={loadingId === model.id}
              progress={inFlight.get(model.id)}
              onSelect={() => onSelect(model.id)}
              onLoad={() => onLoad(model.id)}
              onDownload={() => onDownload(model.id)}
            />
          ))}
        </div>
      </div>
    </section>
  );
}
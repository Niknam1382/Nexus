import type { Hardware, Plan, PlanWarning } from "../types";
import { CTX_OPTIONS, fmtCtx, fmtMb, fmtTokS, levelFor, ratio } from "../format";

interface Props {
  hw: Hardware | null;
  ctx: number;
  onChange: (ctx: number) => void;
  plan: Plan | null;
  planError: string | null;
  planLoading: boolean;
  modelName: string | null;
}

function Meter({
  label,
  used,
  total,
}: {
  label: string;
  used: number;
  total: number;
}) {
  const r = ratio(used, total);
  return (
    <div className="meter-row">
      <div className="meter-label">
        <span>{label}</span>
        <span className="mono">
          {fmtMb(used)} / {fmtMb(total)}
        </span>
      </div>
      <div className="meter">
        <i className={levelFor(r)} style={{ width: `${Math.min(100, r * 100)}%` }} />
      </div>
    </div>
  );
}

function WarningList({ warnings }: { warnings: PlanWarning[] }) {
  if (warnings.length === 0) return null;
  return (
    <ul className="warns">
      {warnings.map((w, i) => (
        <li key={`${w.code}-${i}`} className={w.severity.toLowerCase()}>
          {w.message}
        </li>
      ))}
    </ul>
  );
}

export default function ContextSlider({
  hw,
  ctx,
  onChange,
  plan,
  planError,
  planLoading,
  modelName,
}: Props) {
  const index = Math.max(
    0,
    CTX_OPTIONS.findIndex((o) => o === ctx),
  );

  const reduced = plan?.fell_back ?? false;
  const needMore = plan?.warnings.find((w) => w.code === "ContextReduced");

  return (
    <section className="panel">
      <header className="panel-head">
        <h2>Context length</h2>
        <span className="pill strong">{fmtCtx(ctx)}</span>
      </header>

      <div className="panel-body">
        <input
          className="slider"
          type="range"
          min={0}
          max={CTX_OPTIONS.length - 1}
          step={1}
          value={index}
          onChange={(e) => onChange(CTX_OPTIONS[Number(e.target.value)])}
          aria-label="Context length in tokens"
        />
        <div className="ticks">
          {CTX_OPTIONS.map((o) => (
            <button
              key={o}
              type="button"
              className={`tick ${o === ctx ? "on" : ""}`}
              onClick={() => onChange(o)}
            >
              {fmtCtx(o)}
            </button>
          ))}
        </div>

        {planLoading ? <div className="empty small">Estimating memory…</div> : null}

        {planError ? (
          <div className="alert bad">
            <strong>{modelName ?? "This model"} cannot run at {fmtCtx(ctx)}:</strong> {planError}
          </div>
        ) : null}

        {plan ? (
          <>
            <div className="preview">
              <div>
                <span className="preview-k">Quant</span>
                <span className="preview-v mono">{plan.quant}</span>
              </div>
              <div>
                <span className="preview-k">Speed</span>
                <span className={`preview-v mono `}>
                  {fmtTokS(plan.estimated_tok_s)}
                </span>
              </div>
              <div>
                <span className="preview-k">First token</span>
                <span className="preview-v mono">{plan.estimated_ttft_ms} ms</span>
              </div>
              <div>
                <span className="preview-k">GPU layers</span>
                <span className="preview-v mono">{plan.n_gpu_layers}</span>
              </div>
              <div>
                <span className="preview-k">Experts on CPU</span>
                <span className="preview-v mono">
                  {plan.n_cpu_moe}/{plan.n_moe_layers}
                </span>
              </div>
              <div>
                <span className="preview-k">Storage</span>
                <span className="preview-v mono">{plan.disk_streaming ? "SSD stream" : "resident"}</span>
              </div>
            </div>

            {hw ? (
              <div className="meters">
                <Meter label="VRAM" used={plan.vram_mb} total={hw.gpu.vram_mb} />
                <Meter label="RAM" used={plan.ram_mb} total={hw.ram_total_mb} />
              </div>
            ) : null}

            {plan.estimated_tok_s < plan.speed_floor_tok_s ? (
              <div className="alert warn">
                Estimated {fmtTokS(plan.estimated_tok_s)} is below the {plan.speed_floor_tok_s} tok/s
                floor for this model class. Lower the context or use a smaller quantization.
              </div>
            ) : null}

            <WarningList warnings={plan.warnings} />

            {reduced && needMore ? (
              <div className="alert warn fallback">
                <div>
                  <strong>{fmtCtx(ctx)} does not fit on this machine.</strong> Nexus would run at{" "}
                  {fmtCtx(plan.ctx)} instead.
                </div>
                <button type="button" className="primary small" onClick={() => onChange(plan.ctx)}>
                  Use {fmtCtx(plan.ctx)}
                </button>
              </div>
            ) : null}
          </>
        ) : null}
      </div>
    </section>
  );
}

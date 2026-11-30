import type { EngineResponse } from "../types";
import { fmtCtx, fmtUptime } from "../format";

const STATE_LABEL: Record<string, string> = {
  stopped: "No model loaded",
  starting: "Loading model…",
  ready: "Engine ready",
  restarting: "Restarting engine…",
  failed: "Engine failed",
};

interface Props {
  engine: EngineResponse | null;
  restarting: boolean;
  onRestart: () => void;
  onStop: () => void;
}

export default function EngineBar({ engine, restarting, onRestart, onStop }: Props) {
  const status = engine?.engine;
  const state = status?.state ?? "stopped";
  const budget = engine ? Math.round(engine.recovery_budget_ms / 1000) : 5;

  const title =
    state === "ready" && status?.model_name
      ? `${status.model_name} ${status.quant ?? ""} @ ${fmtCtx(status.ctx ?? 0)}`
      : STATE_LABEL[state];

  const sub =
    state === "ready"
      ? `KV ${status?.kv ?? "?"} · generation ${status?.generation ?? 0}${
          status?.restarts ? ` · ${status.restarts} restart(s)` : ""
        } · up ${fmtUptime(status?.ready_since ?? null)}`
      : state === "restarting" || state === "starting"
        ? `auto-restart within ${budget}s · attempt ${status?.restarts ?? 0}`
        : "Pick a model below and press Load";

  return (
    <section className={`engine panel ${state}`}>
      <div className="engine-row">
        <span className={`dot ${state}`} aria-hidden />
        <div className="engine-main">
          <div className="engine-title">{title}</div>
          <div className="engine-sub">{sub}</div>
        </div>
        <div className="engine-actions">
          <button
            type="button"
            className="ghost"
            onClick={onRestart}
            disabled={restarting || state === "stopped"}
            title="Kill and relaunch with the last known good configuration"
          >
            {restarting ? "Restarting…" : "Restart engine"}
          </button>
          <button
            type="button"
            className="ghost"
            onClick={onStop}
            disabled={restarting || state === "stopped"}
          >
            Stop
          </button>
        </div>
      </div>

      {status?.last_error ? (
        <div className="alert bad">
          <strong>Last error:</strong> {status.last_error}
        </div>
      ) : null}

      {status && status.log_tail.length > 0 ? (
        <details className="log">
          <summary>Engine log (tail)</summary>
          <pre>{status.log_tail.join("\n")}</pre>
        </details>
      ) : null}
    </section>
  );
}

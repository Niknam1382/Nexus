import type { Hardware, Tier } from "../types";
import { fmtMb } from "../format";

const TIER_LABEL: Record<Tier, string> = {
  T0: "4 GB VRAM class",
  T1: "6–8 GB VRAM class",
  T2: "12–16 GB VRAM class",
  T3: "24 GB+ VRAM class",
};

/// Sub-millisecond reads are normal on NVMe; "0.0 ms" reads as a bug.
function formatLatency(us: number): string {
  return us < 1000 ? `${us} µs` : `${(us / 1000).toFixed(1)} ms`;
}

function Cell({ label, value, note }: { label: string; value: string; note?: string }) {
  return (
    <div className="cell">
      <div className="cell-label">{label}</div>
      <div className="cell-value" title={value}>
        {value}
      </div>
      {note ? <div className="cell-note">{note}</div> : null}
    </div>
  );
}

export default function HardwarePanel({ hw }: { hw: Hardware | null }) {
  return (
    <section className="panel">
      <header className="panel-head">
        <h2>Hardware</h2>
        {hw ? (
          <span className="pill tier">
            {hw.tier} · {TIER_LABEL[hw.tier]}
          </span>
        ) : (
          <span className="pill">probing…</span>
        )}
      </header>

      {!hw ? (
        <div className="empty">Reading GPU, RAM, CPU and disk…</div>
      ) : (
        <div className="panel-body">
          <div className="stats">
            <Cell
              label="GPU"
              value={hw.gpu.name}
              note={`${fmtMb(hw.gpu.vram_mb)} · ${hw.gpu.backend}${hw.gpu.shared_memory ? " · shared memory" : ""}`}
            />
            <Cell
              label="CPU"
              value={hw.cpu}
              note={`${hw.physical_cores} cores · ${hw.logical_cores} threads`}
            />
            <Cell
              label="RAM"
              value={fmtMb(hw.ram_total_mb)}
              note={`${hw.ram_available_mb} MB free · ${hw.ram_bandwidth_gbps.toFixed(0)} GB/s est.`}
            />
            <Cell
              label="Disk"
              value={hw.disk.kind.toUpperCase()}
              note={`${formatLatency(hw.disk.read_latency_us)} random · ${hw.disk.seq_read_mbps} MB/s`}
            />
          </div>

          {hw.warnings.length > 0 ? (
            <ul className="notes">
              {hw.warnings.map((w) => (
                <li key={w}>{w}</li>
              ))}
            </ul>
          ) : null}
        </div>
      )}
    </section>
  );
}

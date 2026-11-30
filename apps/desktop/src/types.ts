// Wire types mirrored from the Rust API (serde field names, snake_case).
// Everything here is what the backend actually serialises — see
// crates/nexus-api/src/routes.rs and crates/nexus-core/src/{plan,hardware}.

export type Tier = "T0" | "T1" | "T2" | "T3";
export type Severity = "Info" | "Warning" | "Critical";
export type KvType = "f16" | "q8_0" | "q4_0";
export type Pinning = "conservative" | "balanced" | "aggressive";
export type EngineState = "stopped" | "starting" | "ready" | "restarting" | "failed";
export type ChoiceStatus = "Recommended" | "Fits" | "Experimental" | "TooBig";

export interface GpuInfo {
  name: string;
  vram_mb: number;
  vendor: string;
  backend: string;
  driver: string | null;
  shared_memory: boolean;
  integrated: boolean;
  bandwidth_gbps: number;
}

export interface DiskInfo {
  kind: string;
  read_latency_us: number;
  seq_read_mbps: number;
  probed_path: string;
}

export interface Hardware {
  cpu: string;
  physical_cores: number;
  logical_cores: number;
  ram_total_mb: number;
  ram_available_mb: number;
  ram_bandwidth_gbps: number;
  gpu: GpuInfo;
  disk: DiskInfo;
  tier: Tier;
  summary: string;
  warnings: string[];
}

export interface Variant {
  quant: string;
  file_glob: string;
  size_mb: number;
  bpw: number;
  quality: number;
}

export interface ModelSpec {
  id: string;
  name: string;
  family: string;
  hf_repo: string;
  license: string;
  arch: string;
  total_params_b: number;
  active_params_b: number;
  non_expert_params_b: number;
  n_layers: number;
  n_kv_heads: number;
  head_dim: number;
  n_experts: number;
  experts_per_tok: number;
  n_moe_layers: number;
  native_ctx: number;
  yarn_orig_ctx: number | null;
  supports_tools: boolean;
  quality_rank: number;
  recommended_for: string[];
  tier_variant: Record<string, string>;
  summary: string;
  variants: Variant[];
  floor: Record<string, { vram_mb: number; ram_mb: number }>;
}

export interface DraftSpec {
  id: string;
  name: string;
  hf_repo: string;
  file_glob: string;
  size_mb: number;
  n_layers: number;
  purpose?: string;
}

export interface PlanWarning {
  code: string;
  severity: Severity;
  message: string;
}

export interface Plan {
  model_id: string;
  model_name: string;
  quant: string;
  ctx: number;
  ctx_requested: number;
  kv: KvType;
  n_gpu_layers: number;
  n_cpu_moe: number;
  n_moe_layers: number;
  tier: Tier;
  weights_mb: number;
  kv_mb: number;
  overhead_mb: number;
  vram_mb: number;
  ram_mb: number;
  required_ram_mb: number;
  disk_streaming: boolean;
  experimental: boolean;
  speculative: boolean;
  fits_gpu: boolean;
  estimated_tok_s: number;
  estimated_ttft_ms: number;
  speed_floor_tok_s: number;
  warnings: PlanWarning[];
  fell_back: boolean;
}

export interface ModelChoice {
  model_id: string;
  name: string;
  status: ChoiceStatus;
  score: number;
  plan: Plan | null;
  reason: string | null;
}

export interface CatalogResponse {
  tier: Tier;
  requested_ctx: number;
  best: string | null;
  models: ModelSpec[];
  draft_models: DraftSpec[];
  recommendation: ModelChoice[];
}

export interface EngineStatus {
  state: EngineState;
  model_id: string | null;
  model_name: string | null;
  quant: string | null;
  ctx: number | null;
  kv: string | null;
  port: number | null;
  pid: number | null;
  generation: number;
  restarts: number;
  last_error: string | null;
  ready_since: number | null;
  log_tail: string[];
}

export interface EngineResponse {
  engine: EngineStatus;
  recovery_budget_ms: number;
  port: number;
  generation: number;
}

export interface DownloadProgress {
  /** "model_id:quant" */
  file: string;
  downloaded: number;
  total: number | null;
  bytes_per_sec: number;
  /** Queued | Downloading | Verifying | Done | Failed | Cancelled */
  state: string;
  error: string | null;
}

export interface LocalModel {
  model_id: string;
  quant: string;
  file: string;
  size_bytes: number;
  present: boolean;
  imported: boolean;
  source: string;
}

export interface LocalModels {
  models_dir: string;
  models: LocalModel[];
  missing: number;
}

export interface SystemInfo {
  version: string;
  os: string;
  tier: Tier;
  bind: string;
  port: number;
  engine_port: number;
  api_key_required: boolean;
  models_dir: string;
  data_dir: string;
  base_url: string;
  config: {
    context: number;
    kv: string;
    speculative: boolean;
    pinning: string;
    threads: number;
    flash_attention: boolean;
    prefetch: boolean;
    hf_endpoint: string;
  };
}

export interface Settings {
  kv: KvType;
  speculative: boolean;
  pinning: Pinning;
  threads: number;
}

export interface ChatMessage {
  role: "system" | "user" | "assistant";
  content: string;
}

export interface LoadBody {
  model_id: string;
  quant?: string;
  ctx?: number;
  kv?: KvType;
  speculative?: boolean;
  pinning?: Pinning;
}

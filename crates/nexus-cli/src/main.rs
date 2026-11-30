//! `nexus` — the headless Nexus binary.
//!
//! The desktop app is a shell around exactly these operations, so anything the UI
//! can do must be reachable here. Argument parsing is hand-rolled: nine subcommands
//! do not justify a dependency, and this keeps `cargo install` fast.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use nexus_core::catalog::{Catalog, KvType, ModelSpec};
use nexus_core::config::{NexusConfig, PinningAggressiveness};
use nexus_core::hardware::HardwareInfo;
use nexus_core::plan::{plan, recommend, Plan, PlanRequest};
use nexus_download::{DownloadState, HfClient, ModelStore};
use nexus_engine::{
    build_args, format_args, resolve_binary, LaunchRequest, LaunchSpec, Supervisor,
};
use serde_json::json;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or("help");

    // `serve` builds its own runtime with more threads; everything else is fine on
    // the default multi-thread runtime.
    match command {
        "serve" => run_async(serve(&args[1..])),
        "doctor" => doctor(&args[1..]),
        "plan" => plan_cmd(&args[1..]),
        "flags" => flags_cmd(&args[1..]),
        "models" => models_cmd(&args[1..]),
        "download" => run_async(download_cmd(&args[1..])),
        "session" => run_async(session_cmd(&args[1..])),
        "bench" => bench_cmd(&args[1..]),
        "help" | "--help" | "-h" => {
            print_help();
            Ok(())
        }
        "version" | "--version" | "-V" => {
            println!("nexus {}", nexus_core::VERSION);
            Ok(())
        }
        other => {
            print_help();
            bail!("unknown command '{other}'");
        }
    }
}

fn run_async<F>(fut: F) -> Result<()>
where
    F: std::future::Future<Output = Result<()>>,
{
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to start the async runtime")?
        .block_on(fut)
}

fn init_logging(level: &str) {
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| format!("nexus={level},info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
}

fn print_help() {
    println!(
        "nexus {} — run big MoE models on small machines

USAGE
  nexus <command> [options]

COMMANDS
  serve                        Start the OpenAI-compatible API on port 11435
  doctor                       Probe hardware, tier, engine and paths
  plan <model> [--ctx N]       Show the placement plan for this machine
  flags <model> [--ctx N]      Print the llama-server command line Nexus would use
  models                       List the catalog and the tier recommendation
  download <model> [--quant Q] Download a GGUF (resumable)
  session list|show|resume     Inspect the Session Guard database
  bench <model> [--ctx N]      Time a short generation against a running server
  help | version

OPTIONS
  --ctx N          Context length to request (ladder negotiates down)
  --model ID       Model to load at startup (serve)
  --quant Q        Quantization (default: tier policy)
  --kv f16|q8_0|q4_0
  --no-speculative
  --threads N
  --pinning conservative|balanced|aggressive
  --simulate-t0     Plan against the reference T0 laptop instead of this machine
  --port N
  --json
",
        nexus_core::VERSION
    );
}

// ---------------------------------------------------------------------------
// Argument helpers
// ---------------------------------------------------------------------------

struct Opts {
    positional: Vec<String>,
    flags: std::collections::HashMap<String, Option<String>>,
}

impl Opts {
    fn parse(args: &[String]) -> Self {
        let mut positional = Vec::new();
        let mut flags = std::collections::HashMap::new();
        let mut i = 0;
        while i < args.len() {
            let arg = &args[i];
            if let Some(name) = arg.strip_prefix("--") {
                if let Some((k, v)) = name.split_once('=') {
                    flags.insert(k.to_string(), Some(v.to_string()));
                } else if i + 1 < args.len() && !args[i + 1].starts_with('-') {
                    flags.insert(name.to_string(), Some(args[i + 1].clone()));
                    i += 1;
                } else {
                    flags.insert(name.to_string(), None);
                }
            } else {
                positional.push(arg.clone());
            }
            i += 1;
        }
        Opts { positional, flags }
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.flags.get(key).and_then(|v| v.as_deref())
    }

    fn has(&self, key: &str) -> bool {
        self.flags.contains_key(key)
    }

    fn ctx(&self, cfg: &NexusConfig, model: &ModelSpec) -> u32 {
        self.get("ctx")
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| cfg.context.min(model.native_ctx))
    }

    fn kv(&self, cfg: &NexusConfig) -> KvType {
        match self.get("kv") {
            Some("f16") => KvType::F16,
            Some("q4_0") => KvType::Q4_0,
            Some("q8_0") => KvType::Q8_0,
            _ => cfg.kv,
        }
    }

    fn request(&self, cfg: &NexusConfig, model: &ModelSpec) -> PlanRequest {
        let mut req = PlanRequest::new(model.id.clone(), self.ctx(cfg, model));
        req.variant = self.get("quant").map(str::to_string);
        req.kv = self.kv(cfg);
        req.speculative = !self.has("no-speculative") && cfg.speculative;
        if let Some(p) = self.get("pinning").and_then(|p| p.parse().ok()) {
            req.pinning = p;
        }
        req.reserve_os_mb = cfg.reserve_os_mb;
        req.vram_reserve_mb = cfg.vram_reserve_mb;
        req
    }
}

/// Hardware for planning: the real machine, or the reference T0 laptop when
/// `--simulate-t0` is passed. The simulation is what CI (and anyone without a GPU)
/// uses to check the tier policy against the product's target machine.
fn hardware_for(opts: &Opts) -> HardwareInfo {
    if opts.has("simulate-t0") {
        HardwareInfo::reference_t0()
    } else {
        HardwareInfo::detect()
    }
}

fn model_or_exit<'a>(cat: &'a Catalog, id: &str) -> Result<&'a ModelSpec> {
    cat.get(id)
        .ok_or_else(|| anyhow::anyhow!("unknown model '{id}'. Try `nexus models`."))
}

// ---------------------------------------------------------------------------
// doctor
// ---------------------------------------------------------------------------

fn doctor(args: &[String]) -> Result<()> {
    let opts = Opts::parse(args);
    init_logging("warn");
    let cfg = NexusConfig::load().unwrap_or_default();
    let hw = hardware_for(&opts);
    let cat = Catalog::load_effective();
    let rec = recommend(&hw, &cat, cfg.context);

    if opts.has("json") {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "version": nexus_core::VERSION,
                "hardware": hw,
                "tier": hw.tier.as_str(),
                "recommendation": rec,
                "paths": {
                    "data": nexus_core::paths::data_dir(),
                    "models": cfg.models_dir,
                    "config": nexus_core::paths::config_path(),
                    "sessions": nexus_core::paths::db_path(),
                },
                "engine": resolve_binary(cfg.llama_server.as_deref()).map(|p| p.display().to_string()).ok(),
            }))?
        );
        return Ok(());
    }

    println!("Nexus {} — {}", nexus_core::VERSION, hw.os);
    println!(
        "CPU      {} ({} cores / {} threads)",
        hw.cpu_model, hw.physical_cores, hw.logical_cores
    );
    println!(
        "RAM      {} total, {} available (~{} GB/s effective)",
        fmt_mb(hw.ram_total_mb),
        fmt_mb(hw.ram_available_mb),
        hw.ram_bandwidth_gbps.round()
    );
    println!(
        "GPU      {} — {} [{}], ~{} GB/s",
        hw.gpu.name,
        fmt_mb(hw.gpu.vram_mb),
        hw.gpu.backend.as_str(),
        hw.gpu.bandwidth_gbps.round()
    );
    println!(
        "Disk     {} — {:.2} ms random read, {} MB/s sequential",
        hw.disk.kind,
        hw.disk.read_latency_us as f64 / 1000.0,
        hw.disk.seq_read_mbps
    );
    println!("Tier     {}", hw.tier);
    for w in &hw.warnings {
        println!("  ! {w}");
    }

    match &rec.best {
        Some(best) => {
            let plan = rec.best_plan().expect("recommendation carries a plan");
            println!(
                "\nRecommended: {} {} @ {} tokens\n  {} tok/s estimated, {:.1} GB VRAM, {:.1} GB RAM{}",
                plan.model_name,
                plan.quant,
                plan.ctx,
                plan.estimated_tok_s,
                plan.vram_mb as f64 / 1024.0,
                plan.ram_mb as f64 / 1024.0,
                if plan.disk_streaming { " (SSD streaming)" } else { "" }
            );
            if plan.model_id != *best {
                println!("  (best = {best})");
            }
        }
        None => println!("\nNo model fits this machine yet — free up RAM or run a smaller model."),
    }

    println!("\nPaths");
    println!("  data     {}", nexus_core::paths::data_dir().display());
    println!("  models   {}", cfg.models_dir.display());
    println!("  config   {}", nexus_core::paths::config_path().display());
    println!("  sessions {}", nexus_core::paths::db_path().display());

    match resolve_binary(cfg.llama_server.as_deref()) {
        Ok(path) => println!("\nllama-server: {}", path.display()),
        Err(e) => println!("\nllama-server: NOT FOUND\n  {e}"),
    }

    let probe = cfg.models_dir.join(".nexus-doctor-probe");
    if std::fs::write(&probe, b"probe").is_ok() {
        let direct = nexus_engine::ssd::supports_direct_io(&probe);
        let _ = std::fs::remove_file(&probe);
        println!(
            "Direct I/O: {}",
            if direct {
                "available"
            } else {
                "unavailable (buffered streaming)"
            }
        );
    }
    Ok(())
}

fn fmt_mb(mb: u64) -> String {
    if mb >= 1024 {
        format!("{:.1} GB", mb as f64 / 1024.0)
    } else {
        format!("{mb} MB")
    }
}

// ---------------------------------------------------------------------------
// plan / flags / models
// ---------------------------------------------------------------------------

fn plan_cmd(args: &[String]) -> Result<()> {
    let opts = Opts::parse(args);
    let model_id = opts
        .positional
        .first()
        .context("usage: nexus plan <model> [--ctx N]")?;
    let cfg = NexusConfig::load().unwrap_or_default();
    let hw = hardware_for(&opts);
    let cat = Catalog::load_effective();
    let model = model_or_exit(&cat, model_id)?;
    let req = opts.request(&cfg, model);
    let plan = plan(&hw, &cat, &req)?;

    if opts.has("json") {
        println!("{}", serde_json::to_string_pretty(&plan)?);
        return Ok(());
    }
    print_plan(&plan);
    Ok(())
}

fn print_plan(plan: &Plan) {
    println!("{} ({})", plan.model_name, plan.model_id);
    println!("  quant            {}", plan.quant);
    println!(
        "  context          {} requested → {} planned{}",
        plan.ctx_requested,
        plan.ctx,
        if plan.fell_back { " (fell back)" } else { "" }
    );
    println!(
        "  KV cache         {} ({:.1} GB per lane)",
        plan.kv.as_str(),
        plan.kv_mb as f64 / 1024.0
    );
    println!("  GPU layers       -ngl {}", plan.n_gpu_layers);
    if plan.n_moe_layers > 0 {
        println!(
            "  CPU MoE layers   -ncmoe {} of {}",
            plan.n_cpu_moe, plan.n_moe_layers
        );
    }
    println!("  VRAM estimate    {:.1} GB", plan.vram_mb as f64 / 1024.0);
    println!("  RAM estimate     {:.1} GB", plan.ram_mb as f64 / 1024.0);
    println!(
        "  throughput       {} tok/s estimated (floor {})",
        plan.estimated_tok_s, plan.speed_floor_tok_s
    );
    println!("  TTFT estimate    {} ms", plan.estimated_ttft_ms);
    if plan.disk_streaming {
        println!("  storage          SSD streaming (experts exceed RAM)");
    }
    for w in &plan.warnings {
        println!("  [{:?}] {}", w.severity, w.message);
    }
}

fn flags_cmd(args: &[String]) -> Result<()> {
    let opts = Opts::parse(args);
    let model_id = opts
        .positional
        .first()
        .context("usage: nexus flags <model> [--ctx N]")?;
    let cfg = NexusConfig::load().unwrap_or_default();
    let hw = hardware_for(&opts);
    let cat = Catalog::load_effective();
    let model = model_or_exit(&cat, model_id)?;
    let plan = plan(&hw, &cat, &opts.request(&cfg, model))?;
    let store = ModelStore::open(&cfg.models_dir);
    let path = store
        .resolve(&model.id, &plan.quant)
        .or_else(|| store.any_for_model(&model.id))
        .unwrap_or_else(|| {
            cfg.models_dir
                .join(format!("{}-{}.gguf", model.id, plan.quant))
        });
    let args = build_args(&LaunchRequest {
        model,
        plan: &plan,
        cfg: &cfg,
        hw: &hw,
        model_path: path,
        draft_path: store.any_for_model("qwen3-0.6b"),
        port: cfg.port + 1,
    });
    println!("{}", format_args(&args));
    Ok(())
}

fn models_cmd(args: &[String]) -> Result<()> {
    let opts = Opts::parse(args);
    init_logging("warn");
    let cfg = NexusConfig::load().unwrap_or_default();
    let hw = hardware_for(&opts);
    let cat = Catalog::load_effective();
    let ctx = opts
        .get("ctx")
        .and_then(|v| v.parse().ok())
        .unwrap_or(cfg.context);
    let rec = recommend(&hw, &cat, ctx);
    let store = ModelStore::open(&cfg.models_dir);

    if opts.has("json") {
        println!("{}", serde_json::to_string_pretty(&rec)?);
        return Ok(());
    }

    println!("Tier {} — requesting {} tokens\n", hw.tier, ctx);
    for choice in &rec.choices {
        let marker = match choice.status {
            nexus_core::plan::ChoiceStatus::Recommended => "→",
            nexus_core::plan::ChoiceStatus::Fits => " ",
            nexus_core::plan::ChoiceStatus::Experimental => "~",
            nexus_core::plan::ChoiceStatus::TooBig => "x",
        };
        let local = store.any_for_model(&choice.model_id).is_some();
        match &choice.plan {
            Some(plan) => println!(
                "{marker} {:<22} {:<9} @{:<7} {:>5.1} tok/s  {}  {}",
                choice.model_id,
                plan.quant,
                plan.ctx,
                plan.estimated_tok_s,
                if plan.disk_streaming {
                    "stream"
                } else {
                    "resident"
                },
                if local { "[downloaded]" } else { "" }
            ),
            None => println!(
                "{marker} {:<22} — {}",
                choice.model_id,
                choice.reason.clone().unwrap_or_default()
            ),
        }
    }
    println!("\n→ recommended   ~ experimental   x does not fit");
    Ok(())
}

// ---------------------------------------------------------------------------
// serve
// ---------------------------------------------------------------------------

async fn serve(args: &[String]) -> Result<()> {
    let opts = Opts::parse(args);
    let mut cfg = NexusConfig::load()?;
    if let Some(port) = opts.get("port").and_then(|v| v.parse().ok()) {
        cfg.port = port;
    }
    if let Some(kv) = opts.get("kv") {
        cfg.kv = match kv {
            "f16" => KvType::F16,
            "q4_0" => KvType::Q4_0,
            _ => KvType::Q8_0,
        };
    }
    if let Some(threads) = opts.get("threads").and_then(|v| v.parse().ok()) {
        cfg.threads = threads;
    }
    if let Some(p) = opts
        .get("pinning")
        .and_then(|v| v.parse::<PinningAggressiveness>().ok())
    {
        cfg.pinning = p;
    }
    if opts.has("no-speculative") {
        cfg.speculative = false;
    }
    init_logging(&cfg.log_level);
    cfg.validate()?;

    let hw = Arc::new(HardwareInfo::detect());
    let cat = Arc::new(Catalog::load_effective());
    tracing::info!(hardware = %hw.summary(), "hardware probed");

    let store = ModelStore::open(&cfg.models_dir);
    let sessions = Arc::new(nexus_api::SessionStore::open(&nexus_core::paths::db_path())?);
    let _ = sessions.purge_older_than_days(30);

    let want_model = opts
        .get("model")
        .map(str::to_string)
        .or_else(|| cfg.model.clone());
    let initial = match want_model {
        Some(id) => {
            let model = model_or_exit(&cat, &id)?;
            let ctx = opts
                .get("ctx")
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(|| cfg.context.min(model.native_ctx));
            let mut req = PlanRequest::new(model.id.clone(), ctx);
            req.variant = opts
                .get("quant")
                .map(str::to_string)
                .or_else(|| cfg.variant.clone());
            req.kv = cfg.kv;
            req.speculative = cfg.speculative;
            req.pinning = cfg.pinning;
            req.reserve_os_mb = cfg.reserve_os_mb;
            req.vram_reserve_mb = cfg.vram_reserve_mb;
            let plan = plan(&hw, &cat, &req)?;
            match store
                .resolve(&model.id, &plan.quant)
                .or_else(|| store.any_for_model(&model.id))
            {
                Some(model_path) => {
                    print_plan(&plan);
                    Some(LaunchSpec {
                        model: model.clone(),
                        plan,
                        model_path,
                        draft_path: store.any_for_model("qwen3-0.6b"),
                    })
                }
                None => {
                    eprintln!(
                        "! {} ({}) is not downloaded; starting with the engine stopped.\n  Download it in the app, or run: nexus download {} --quant {}",
                        model.id, plan.quant, model.id, plan.quant
                    );
                    None
                }
            }
        }
        None => None,
    };

    let cfg = Arc::new(cfg);
    let supervisor = Supervisor::start(cfg.clone(), hw.clone(), cat.clone(), initial);
    let state = nexus_api::AppState::new(
        cfg.clone(),
        hw.clone(),
        cat.clone(),
        supervisor.clone(),
        sessions,
        store,
    );

    println!(
        "Nexus {} — tier {}, API at http://127.0.0.1:{}/v1{}",
        nexus_core::VERSION,
        hw.tier,
        cfg.port,
        if cfg.api_key.is_some() {
            " (API key required)"
        } else {
            ""
        }
    );

    let mut shutdown = supervisor.subscribe();
    let serve_task = tokio::spawn(nexus_api::serve(state.clone()));
    tokio::select! {
        result = serve_task => {
            result??;
        }
        _ = tokio::signal::ctrl_c() => {
            println!("\nshutting down");
        }
        _ = async {
            while let Ok(event) = shutdown.recv().await {
                tracing::debug!(?event, "engine event");
            }
        } => {}
    }
    let _ = supervisor.stop().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    Ok(())
}

// ---------------------------------------------------------------------------
// download
// ---------------------------------------------------------------------------

async fn download_cmd(args: &[String]) -> Result<()> {
    let opts = Opts::parse(args);
    let model_id = opts
        .positional
        .first()
        .context("usage: nexus download <model> [--quant Q]")?;
    let cfg = NexusConfig::load().unwrap_or_default();
    init_logging("info");
    let hw = HardwareInfo::detect();
    let cat = Catalog::load_effective();
    let model = model_or_exit(&cat, model_id)?;

    let quant = match opts.get("quant") {
        Some(q) => q.to_string(),
        None => plan(&hw, &cat, &opts.request(&cfg, model))?.quant,
    };
    let variant = model
        .variant(&quant)
        .with_context(|| format!("{} has no quant '{quant}'", model.id))?
        .clone();

    let hf = HfClient::new(cfg.hf_endpoint.clone(), cfg.hf_token.clone());
    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .build()?;
    let (tx, _) = nexus_download::progress_channel(
        format!("{}:{}", model.id, variant.quant),
        Some(variant.size_mb * 1024 * 1024),
    );
    let mut rx = tx.subscribe();
    let model_clone = model.clone();
    let variant_clone = variant.clone();
    let root = cfg.models_dir.clone();

    println!(
        "Fetching {} {} (~{:.1} GB) into {}",
        model.id,
        variant.quant,
        variant.size_mb as f64 / 1024.0,
        root.display()
    );

    let progress_printer = tokio::spawn(async move {
        loop {
            if rx.changed().await.is_err() {
                break;
            }
            let p = rx.borrow().clone();
            let pct = p
                .fraction()
                .map(|f| format!("{:>5.1}%", f * 100.0))
                .unwrap_or_else(|| "  ?  ".into());
            print!(
                "\r  {pct}  {:.1}/{:.1} GB  {:.1} MB/s   ",
                p.downloaded as f64 / 1e9,
                p.total.unwrap_or(0) as f64 / 1e9,
                p.bytes_per_sec / 1e6
            );
            use std::io::Write;
            let _ = std::io::stdout().flush();
            if matches!(
                p.state,
                DownloadState::Done | DownloadState::Failed | DownloadState::Cancelled
            ) {
                println!();
                break;
            }
        }
    });

    let path = nexus_download::download_into(
        &root,
        &hf,
        http,
        &model_clone,
        &variant_clone,
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
        tx,
    )
    .await;
    let _ = progress_printer.await;

    match path {
        Ok(path) => {
            println!("Ready: {}", path.display());
            Ok(())
        }
        Err(e) => Err(anyhow::anyhow!(e.to_string())),
    }
}

// ---------------------------------------------------------------------------
// session
// ---------------------------------------------------------------------------

async fn session_cmd(args: &[String]) -> Result<()> {
    let opts = Opts::parse(args);
    let sub = opts
        .positional
        .first()
        .map(String::as_str)
        .unwrap_or("list");
    let path = nexus_core::paths::db_path();
    let store = nexus_api::SessionStore::open(&path)?;
    match sub {
        "list" => {
            let list = store.list(50)?;
            if list.is_empty() {
                println!("No sessions yet ({} not found or empty)", path.display());
            }
            for s in list {
                println!(
                    "{:<28} {:>3} turns  {:<20} {}",
                    s.session_id,
                    s.turns,
                    s.model,
                    s.preview.replace('\n', " ")
                );
            }
        }
        "show" | "resume" => {
            let id = opts
                .positional
                .get(1)
                .context("usage: nexus session show <id>")?;
            let messages = store.replay(id, 20)?;
            if messages.is_empty() {
                bail!("no session '{id}' in {}", path.display());
            }
            println!("{}", serde_json::to_string_pretty(&messages)?);
        }
        "delete" => {
            let id = opts
                .positional
                .get(1)
                .context("usage: nexus session delete <id>")?;
            println!("deleted {} turns", store.delete(id)?);
        }
        other => bail!("unknown session command '{other}' (list|show|resume|delete)"),
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// bench (thin wrapper; the real harness is bench/bench.py)
// ---------------------------------------------------------------------------

fn bench_cmd(args: &[String]) -> Result<()> {
    let opts = Opts::parse(args);
    if opts.positional.is_empty() {
        bail!("usage: nexus bench <model> [--ctx N] — see bench/bench.py for the full harness");
    }
    println!("Use bench/bench.py for TTFT/decode/memory/recovery measurements.");
    let python = PathBuf::from("bench/bench.py");
    if python.exists() {
        println!("  python {}", python.display());
    } else {
        println!("  (bench/bench.py not found — run from the repository root)");
    }
    Ok(())
}

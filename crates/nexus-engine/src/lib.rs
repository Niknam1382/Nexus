//! llama.cpp orchestration: flags, process lifecycle, SSD helpers, expert prefetch
//! and the supervisor that keeps an agent session alive across engine crashes.

pub mod args;
pub mod error;
pub mod prefetch;
pub mod process;
pub mod ssd;
pub mod supervisor;

pub use args::{build_args, format_args, LaunchRequest, ENGINE_HOST};
pub use error::{EngineError, Result};
pub use prefetch::ExpertHeat;
pub use process::{probe_health, resolve_binary, EngineProcess};
pub use supervisor::{
    degrade, EngineState, EngineStatus, Event, LaunchSpec, Supervisor,
};

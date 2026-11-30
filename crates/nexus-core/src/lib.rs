//! Core of Nexus: what the machine is, what the models are, and where the bytes go.
//!
//! Nothing here spawns a process or touches the network, which is what makes the
//! planner unit-testable across hardware tiers by fabricating [`hardware::HardwareInfo`].

pub mod catalog;
pub mod config;
pub mod error;
pub mod gguf;
pub mod hardware;
pub mod paths;
pub mod plan;

pub use catalog::{Catalog, KvType, ModelSpec, Variant};
pub use config::{NexusConfig, PinningAggressiveness};
pub use error::{Error, Result};
pub use gguf::GgufInfo;
pub use hardware::{GpuBackend, GpuInfo, HardwareInfo, Tier, Vendor};
pub use plan::{Plan, PlanRequest, Warning, WarningCode};

/// Version string reported by the API and the UI.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Default port for the OpenAI-compatible API.
pub const DEFAULT_PORT: u16 = 11435;

/// Context sizes the planner is allowed to negotiate, largest first.
pub const CONTEXT_LADDER: [u32; 5] = [131_072, 65_536, 32_768, 16_384, 8_192];

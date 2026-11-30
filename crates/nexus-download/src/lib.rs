//! Model acquisition: HF resolution, resumable downloads, local manifest, import.

pub mod downloader;
pub mod error;
pub mod hf;
pub mod import;
pub mod manifest;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use nexus_core::catalog::{ModelSpec, Variant};

pub use downloader::{
    download, progress_channel, sha256_file, DownloadState, Progress, ProgressSender,
};
pub use error::{DownloadError, Result};
pub use hf::{glob_match, HfClient, ResolvedFile};
pub use import::{detect_quant, import_gguf, import_gguf_async, verify_against_catalog};
pub use manifest::{Manifest, ManifestEntry};

/// The GGUF cache: files on disk plus the manifest that indexes them.
pub struct ModelStore {
    pub root: PathBuf,
    pub manifest: Manifest,
}

impl ModelStore {
    pub fn open(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let manifest = Manifest::load(&root);
        ModelStore { root, manifest }
    }

    pub fn reload(&mut self) {
        self.manifest = Manifest::load(&self.root);
    }

    pub fn save(&self) -> Result<()> {
        self.manifest.save(&self.root)
    }

    /// Path of an already-present file for this model/quant.
    pub fn resolve(&self, model_id: &str, quant: &str) -> Option<PathBuf> {
        let entry = self.manifest.find(model_id, quant)?;
        let path = entry.absolute(&self.root);
        if path.is_file() {
            Some(path)
        } else {
            None
        }
    }

    /// Any present file for this model, regardless of quant (used for display).
    pub fn any_for_model(&self, model_id: &str) -> Option<PathBuf> {
        self.manifest
            .for_model(model_id)
            .into_iter()
            .map(|e| e.absolute(&self.root))
            .find(|p| p.is_file())
    }

    /// Download (or find) a specific variant, verify it, and index it.
    pub async fn ensure(
        &mut self,
        hf: &HfClient,
        http: reqwest::Client,
        model: &ModelSpec,
        variant: &Variant,
        cancel: Arc<AtomicBool>,
        progress: ProgressSender,
    ) -> Result<PathBuf> {
        if let Some(path) = self.resolve(&model.id, &variant.quant) {
            progress.send_modify(|p| {
                p.state = DownloadState::Done;
                p.total = Some(variant.size_mb * 1024 * 1024);
                p.downloaded = variant.size_mb * 1024 * 1024;
            });
            return Ok(path);
        }

        let path = download_into(&self.root, hf, http, model, variant, cancel, progress).await?;
        self.reload();
        Ok(path)
    }

    /// Drag-and-drop / path import.
    pub fn import(
        &mut self,
        src: &Path,
        model_hint: Option<&str>,
        cat: Option<&nexus_core::catalog::Catalog>,
        hash: bool,
    ) -> Result<ManifestEntry> {
        let entry = import::import_gguf(src, &self.root, model_hint, cat, hash)?;
        self.manifest.upsert(entry.clone());
        self.save()?;
        Ok(entry)
    }
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Resolve → download → verify → index, without holding a `ModelStore` borrow (a
/// 60 GB download must not block the API).
pub async fn download_into(
    root: &Path,
    hf: &HfClient,
    http: reqwest::Client,
    model: &ModelSpec,
    variant: &Variant,
    cancel: Arc<AtomicBool>,
    progress: ProgressSender,
) -> Result<PathBuf> {
    let resolved = hf.resolve(&model.hf_repo, &variant.file_glob).await?;
    let file_name = Path::new(&resolved.path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| format!("{}-{}.gguf", model.id, variant.quant));
    let dest = root.join(&file_name);

    let path = download(http, resolved.clone(), dest, cancel, progress.clone()).await?;

    {
        let path_clone = path.clone();
        let model_clone = model.clone();
        tokio::task::spawn_blocking(move || verify_against_catalog(&path_clone, &model_clone))
            .await
            .map_err(|e| DownloadError::Other(format!("verification task failed: {e}")))??;
    }

    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let mut manifest = Manifest::load(root);
    manifest.upsert(ManifestEntry {
        model_id: model.id.clone(),
        quant: variant.quant.clone(),
        file: file_name,
        size_bytes: size,
        sha256: resolved.sha256.clone(),
        source: format!("huggingface:{}/{}", model.hf_repo, resolved.path),
        added_at: now_unix(),
        imported: false,
    });
    manifest.save(root)?;
    Ok(path)
}

//! Local manifest of what is actually on disk.
//!
//! The cache is the truth, the manifest is the index. If the manifest is lost the
//! files are still loadable (the UI rescans), and if a file disappears the manifest
//! entry is reported as missing rather than pretending the model is available.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{DownloadError, Result};

pub const MANIFEST_FILE: &str = "manifest.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestEntry {
    pub model_id: String,
    pub quant: String,
    /// File name relative to the models dir, so the cache can move.
    pub file: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub sha256: Option<String>,
    /// `"huggingface:<repo>/<path>"` or `"import:<original path>"`.
    pub source: String,
    #[serde(default)]
    pub added_at: u64,
    #[serde(default)]
    pub imported: bool,
}

impl ManifestEntry {
    pub fn absolute(&self, models_dir: &Path) -> PathBuf {
        models_dir.join(&self.file)
    }

    pub fn exists(&self, models_dir: &Path) -> bool {
        self.absolute(models_dir).is_file()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    #[serde(default = "one")]
    pub version: u32,
    #[serde(default)]
    pub entries: Vec<ManifestEntry>,
}

fn one() -> u32 {
    1
}

impl Default for Manifest {
    fn default() -> Self {
        Manifest {
            version: 1,
            entries: Vec::new(),
        }
    }
}

impl Manifest {
    pub fn load(models_dir: &Path) -> Self {
        let path = models_dir.join(MANIFEST_FILE);
        match std::fs::read_to_string(&path) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|e| {
                tracing::warn!(error = %e, "manifest is corrupt; starting a fresh index");
                Manifest::default()
            }),
            Err(_) => Manifest::default(),
        }
    }

    pub fn save(&self, models_dir: &Path) -> Result<()> {
        std::fs::create_dir_all(models_dir)
            .map_err(|e| DownloadError::io(models_dir.display().to_string(), e))?;
        let path = models_dir.join(MANIFEST_FILE);
        let raw = serde_json::to_string_pretty(self)
            .map_err(|e| DownloadError::Other(format!("manifest is not serializable: {e}")))?;
        std::fs::write(&path, raw)
            .map_err(|e| DownloadError::io(path.display().to_string(), e))
    }

    pub fn upsert(&mut self, entry: ManifestEntry) {
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|e| e.model_id == entry.model_id && e.quant == entry.quant)
        {
            *existing = entry;
        } else {
            self.entries.push(entry);
        }
        self.entries.sort_by(|a, b| {
            a.model_id
                .cmp(&b.model_id)
                .then_with(|| a.quant.cmp(&b.quant))
        });
    }

    pub fn find(&self, model_id: &str, quant: &str) -> Option<&ManifestEntry> {
        self.entries
            .iter()
            .find(|e| e.model_id.eq_ignore_ascii_case(model_id) && e.quant.eq_ignore_ascii_case(quant))
    }

    pub fn for_model(&self, model_id: &str) -> Vec<&ManifestEntry> {
        self.entries
            .iter()
            .filter(|e| e.model_id.eq_ignore_ascii_case(model_id))
            .collect()
    }

    pub fn remove_path(&mut self, file: &str) {
        self.entries.retain(|e| e.file != file);
    }

    /// Entries whose file vanished (user deleted it) or shrank (interrupted copy).
    pub fn missing(&self, models_dir: &Path) -> Vec<&ManifestEntry> {
        self.entries
            .iter()
            .filter(|e| {
                let path = e.absolute(models_dir);
                match std::fs::metadata(&path) {
                    Ok(meta) => meta.len() != e.size_bytes,
                    Err(_) => true,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, quant: &str, file: &str) -> ManifestEntry {
        ManifestEntry {
            model_id: id.into(),
            quant: quant.into(),
            file: file.into(),
            size_bytes: 10,
            sha256: None,
            source: "test".into(),
            added_at: 0,
            imported: false,
        }
    }

    #[test]
    fn upsert_replaces_the_same_quant() {
        let mut m = Manifest::default();
        m.upsert(entry("gpt-oss-20b", "IQ3_XXS", "a.gguf"));
        m.upsert(entry("gpt-oss-20b", "IQ3_XXS", "b.gguf"));
        assert_eq!(m.entries.len(), 1);
        assert_eq!(m.entries[0].file, "b.gguf");
    }

    #[test]
    fn round_trips_on_disk() {
        let dir = std::env::temp_dir().join(format!("nexus-manifest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut m = Manifest::default();
        m.upsert(entry("qwen3-4b", "Q4_K_M", "q.gguf"));
        m.save(&dir).unwrap();
        let back = Manifest::load(&dir);
        assert_eq!(back.entries.len(), 1);
        assert_eq!(back.entries[0].model_id, "qwen3-4b");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_detects_deleted_and_truncated_files() {
        let dir = std::env::temp_dir().join(format!("nexus-manifest2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut m = Manifest::default();
        m.upsert(entry("a", "Q4_K_M", "present.gguf"));
        m.upsert(entry("b", "Q4_K_M", "gone.gguf"));
        std::fs::write(dir.join("present.gguf"), vec![0u8; 10]).unwrap();
        assert_eq!(m.missing(&dir).len(), 1);
        std::fs::write(dir.join("present.gguf"), vec![0u8; 3]).unwrap();
        assert_eq!(m.missing(&dir).len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

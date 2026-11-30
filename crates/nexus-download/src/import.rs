//! Importing a GGUF the user already has (drag-and-drop, or a path from disk).
//!
//! Import is a *validation* step, not a copy-for-copy's-sake: the header must parse,
//! the tensor table must fit inside the file, and the architecture must match the
//! catalog entry we are going to file it under. A 4B file dropped on the 120B card
//! is rejected with a useful message instead of failing at load time.

use std::path::{Path, PathBuf};

use nexus_core::catalog::{Catalog, ModelSpec};
use nexus_core::gguf::GgufInfo;
use nexus_core::paths::human_bytes;

use crate::error::{DownloadError, Result};
use crate::manifest::ManifestEntry;

/// Quant tags we can recognise in a filename, longest first.
const QUANT_TAGS: [&str; 30] = [
    "IQ1_S", "IQ1_M", "IQ2_XXS", "IQ2_XS", "IQ2_S", "IQ2_M", "IQ3_XXS", "IQ3_XS", "IQ3_S", "IQ3_M",
    "IQ4_XS", "IQ4_NL", "Q2_K", "Q2_K_S", "Q3_K_S", "Q3_K_M", "Q3_K_L", "Q4_0", "Q4_1", "Q4_K_S",
    "Q4_K_M", "Q5_0", "Q5_1", "Q5_K_S", "Q5_K_M", "Q6_K", "Q8_0", "MXFP4", "BF16", "F16",
];

pub fn detect_quant(filename: &str) -> String {
    let upper = filename.to_ascii_uppercase();
    QUANT_TAGS
        .iter()
        .filter(|tag| upper.contains(**tag))
        .max_by_key(|tag| tag.len())
        .map(|t| t.to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

/// Best-effort model id from a filename: drop directory, extension and quant tag.
pub fn guess_model_id(filename: &str, hint: Option<&str>, cat: Option<&Catalog>) -> String {
    if let Some(h) = hint {
        if !h.trim().is_empty() {
            return h.trim().to_string();
        }
    }
    let stem = Path::new(filename)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| filename.to_string());
    let quant = detect_quant(filename);
    let mut base = stem.replace(&quant, "").replace("gguf", "");
    base = base
        .trim_matches(|c: char| c == '-' || c == '_' || c == '.' || c == ' ')
        .to_string();
    let normalized = base.to_lowercase().replace([' ', '_'], "-");
    if let Some(cat) = cat {
        // Prefer a catalog id if the filename obviously names one.
        for model in &cat.models {
            let short = model.id.replace('-', "");
            let file_short = normalized.replace('-', "");
            if !short.is_empty() && file_short.contains(&short) {
                return model.id.clone();
            }
        }
    }
    normalized
}

/// Validate a GGUF and register it in the models dir. Copies the file only if it is
/// outside the cache.
pub fn import_gguf(
    src: &Path,
    models_dir: &Path,
    model_hint: Option<&str>,
    cat: Option<&Catalog>,
    hash: bool,
) -> Result<ManifestEntry> {
    if !src.is_file() {
        return Err(DownloadError::InvalidModel {
            path: src.to_path_buf(),
            reason: "not a file".into(),
        });
    }
    let info = GgufInfo::read(src).map_err(|e| DownloadError::InvalidModel {
        path: src.to_path_buf(),
        reason: e.to_string(),
    })?;
    if !info.is_complete() {
        return Err(DownloadError::InvalidModel {
            path: src.to_path_buf(),
            reason: format!(
                "file is truncated: tensors end past the end of the file ({} on disk)",
                human_bytes(info.file_size)
            ),
        });
    }
    let size = info.file_size;
    let file_name = src
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "imported.gguf".into());

    std::fs::create_dir_all(models_dir)
        .map_err(|e| DownloadError::io(models_dir.display().to_string(), e))?;
    let dest = models_dir.join(&file_name);
    let same_file = match (src.canonicalize(), dest.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if !same_file {
        let existing_ok = std::fs::metadata(&dest)
            .map(|m| m.len() == size)
            .unwrap_or(false);
        if !existing_ok {
            std::fs::copy(src, &dest)
                .map_err(|e| DownloadError::io(dest.display().to_string(), e))?;
        }
    }

    let sha256 = if hash {
        Some(crate::downloader::sha256_file(&dest)?)
    } else {
        None
    };

    let model_id = guess_model_id(&file_name, model_hint, cat);
    let quant = if detect_quant(&file_name) == "unknown" {
        info.name()
            .map(detect_quant)
            .unwrap_or_else(|| "unknown".into())
    } else {
        detect_quant(&file_name)
    };

    Ok(ManifestEntry {
        model_id,
        quant,
        file: file_name,
        size_bytes: size,
        sha256,
        source: format!("import:{}", src.display()),
        added_at: now_unix(),
        imported: true,
    })
}

pub async fn import_gguf_async(
    src: PathBuf,
    models_dir: PathBuf,
    model_hint: Option<String>,
    cat: Option<std::sync::Arc<Catalog>>,
    hash: bool,
) -> Result<ManifestEntry> {
    tokio::task::spawn_blocking(move || {
        import_gguf(
            &src,
            &models_dir,
            model_hint.as_deref(),
            cat.as_deref(),
            hash,
        )
    })
    .await
    .map_err(|e| DownloadError::Other(format!("import task failed: {e}")))?
}

/// Check that the GGUF really is the model the catalog thinks it is.
pub fn verify_against_catalog(path: &Path, model: &ModelSpec) -> Result<()> {
    let info = GgufInfo::read(path).map_err(|e| DownloadError::InvalidModel {
        path: path.to_path_buf(),
        reason: e.to_string(),
    })?;
    if !info.is_complete() {
        return Err(DownloadError::InvalidModel {
            path: path.to_path_buf(),
            reason: "download is truncated".into(),
        });
    }
    if let Some(layers) = info.n_layers() {
        if layers != model.n_layers {
            return Err(DownloadError::InvalidModel {
                path: path.to_path_buf(),
                reason: format!(
                    "file has {layers} layers but {} expects {} — wrong model?",
                    model.id, model.n_layers
                ),
            });
        }
    }
    if model.is_moe() {
        if let Some(experts) = info.n_experts() {
            if experts != model.n_experts {
                return Err(DownloadError::InvalidModel {
                    path: path.to_path_buf(),
                    reason: format!(
                        "file has {experts} experts but {} expects {}",
                        model.id, model.n_experts
                    ),
                });
            }
        }
    }
    Ok(())
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quant_detection_prefers_longest_tag() {
        assert_eq!(detect_quant("model-Q4_K_M.gguf"), "Q4_K_M");
        assert_eq!(detect_quant("gpt-oss-20b-IQ3_XXS.gguf"), "IQ3_XXS");
        assert_eq!(detect_quant("gpt-oss-120b-mxfp4.gguf"), "MXFP4");
        assert_eq!(detect_quant("mystery.gguf"), "unknown");
    }

    #[test]
    fn model_id_guessing_strips_quant_and_extension() {
        let cat = Catalog::embedded().unwrap();
        assert_eq!(
            guess_model_id("gpt-oss-20b-IQ3_XXS.gguf", None, Some(&cat)),
            "gpt-oss-20b"
        );
        assert_eq!(
            guess_model_id("Qwen3-4B-Q4_K_M.gguf", None, Some(&cat)),
            "qwen3-4b"
        );
        assert_eq!(
            guess_model_id("x.gguf", Some("custom-id"), None),
            "custom-id"
        );
    }

    #[test]
    fn import_rejects_non_gguf_files() {
        let dir = std::env::temp_dir().join(format!("nexus-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("fake.gguf");
        std::fs::write(&src, b"definitely not a model").unwrap();
        let err = import_gguf(&src, &dir, None, None, false).unwrap_err();
        assert!(matches!(err, DownloadError::InvalidModel { .. }));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Hugging Face resolution: which file in a repo is the GGUF we want?
//!
//! The catalog stores a glob (`*IQ3_XXS*.gguf`) rather than a filename, because
//! quant filenames differ per uploader (`-00001-of-00002`, `-imatrix`, casing).
//! Resolving through the tree API keeps the catalog stable while repos move on.

use serde::Deserialize;

use crate::error::{DownloadError, Result};

/// One file in a HF repo.
#[derive(Debug, Clone, Deserialize)]
pub struct RepoFile {
    #[serde(rename = "type", default)]
    pub kind: String,
    pub path: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub lfs: Option<LfsInfo>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LfsInfo {
    /// `"sha256:<hex>"` for LFS objects.
    #[serde(default)]
    pub oid: String,
    #[serde(default)]
    pub size: u64,
}

impl RepoFile {
    pub fn sha256(&self) -> Option<String> {
        let oid = self.lfs.as_ref()?.oid.clone();
        oid.strip_prefix("sha256:").map(str::to_string)
    }

    pub fn byte_size(&self) -> u64 {
        match &self.lfs {
            Some(lfs) if lfs.size > 0 => lfs.size,
            _ => self.size,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedFile {
    pub repo: String,
    pub path: String,
    pub url: String,
    pub size: u64,
    pub sha256: Option<String>,
}

/// Client for the (overridable) HF endpoint.
#[derive(Debug, Clone)]
pub struct HfClient {
    pub endpoint: String,
    pub token: Option<String>,
    http: reqwest::Client,
}

impl HfClient {
    pub fn new(endpoint: impl Into<String>, token: Option<String>) -> Self {
        HfClient {
            endpoint: endpoint.into().trim_end_matches('/').to_string(),
            token,
            http: reqwest::Client::builder()
                .user_agent(concat!("Nexus/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(std::time::Duration::from_secs(30))
                .build()
                .expect("reqwest client with a static user agent always builds"),
        }
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.http
    }

    fn authorised(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.token {
            Some(t) if !t.is_empty() => req.bearer_auth(t),
            _ => req,
        }
    }

    /// List the files in a repo's main branch.
    pub async fn list_files(&self, repo: &str) -> Result<Vec<RepoFile>> {
        let url = format!("{}/api/models/{}/tree/main", self.endpoint, repo);
        let resp = self
            .authorised(self.http.get(&url))
            .send()
            .await
            .map_err(|e| DownloadError::Http(format!("{url}: {e}")))?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(DownloadError::NotFound {
                repo: repo.to_string(),
                path: "main".into(),
            });
        }
        if !resp.status().is_success() {
            return Err(DownloadError::Http(format!(
                "{url} returned {}",
                resp.status()
            )));
        }
        resp.json::<Vec<RepoFile>>()
            .await
            .map_err(|e| DownloadError::Http(format!("{url}: {e}")))
    }

    /// Resolve a glob to the largest matching GGUF (multi-part splits aside).
    pub async fn resolve(&self, repo: &str, pattern: &str) -> Result<ResolvedFile> {
        let files = self.list_files(repo).await?;
        let mut matches: Vec<RepoFile> = files
            .into_iter()
            .filter(|f| f.kind != "directory" && f.path.to_ascii_lowercase().ends_with(".gguf"))
            .filter(|f| glob_match(pattern, &f.path))
            .collect();
        // A split model (…-00001-of-00003.gguf) is not loadable by llama.cpp's
        // single-file path; prefer non-split files, then the biggest.
        matches.sort_by_key(|f| {
            let split = f.path.contains("-of-");
            (split, std::cmp::Reverse(f.byte_size()))
        });
        let file = matches
            .into_iter()
            .next()
            .ok_or_else(|| DownloadError::NoMatch {
                repo: repo.to_string(),
                pattern: pattern.to_string(),
            })?;

        Ok(ResolvedFile {
            repo: repo.to_string(),
            url: format!("{}/{}/resolve/main/{}", self.endpoint, repo, file.path),
            path: file.path.clone(),
            size: file.byte_size(),
            sha256: file.sha256(),
        })
    }

    /// Fetch a file's SHA256 from the repo listing (LFS OIDs only).
    pub async fn sha256_for(&self, repo: &str, path: &str) -> Result<Option<String>> {
        let files = self.list_files(repo).await?;
        Ok(files
            .into_iter()
            .find(|f| f.path == path)
            .and_then(|f| f.sha256()))
    }
}

/// Minimal glob matcher: `*` (any run) and `?` (one char), case-insensitive.
pub fn glob_match(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    glob_inner(&p, &n)
}

fn glob_inner(p: &[char], n: &[char]) -> bool {
    if p.is_empty() {
        return n.is_empty();
    }
    match p[0] {
        '*' => {
            // Collapse consecutive stars, then try every split point.
            let rest = &p[1..];
            if rest.is_empty() {
                return true;
            }
            (0..=n.len()).any(|i| glob_inner(rest, &n[i..]))
        }
        '?' => !n.is_empty() && glob_inner(&p[1..], &n[1..]),
        c => !n.is_empty() && n[0] == c && glob_inner(&p[1..], &n[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matches_real_quant_names() {
        assert!(glob_match("*IQ3_XXS*.gguf", "gpt-oss-20b-IQ3_XXS.gguf"));
        assert!(glob_match(
            "*iq3_xxs*.gguf",
            "Qwen3-30B-A3B-IQ3_XXS-00001-of-00002.gguf"
        ));
        assert!(!glob_match("*IQ3_XXS*.gguf", "gpt-oss-20b-Q4_K_M.gguf"));
        assert!(glob_match("*.gguf", "x.gguf"));
        assert!(glob_match("*q4_k_m*.gguf", "Model-Q4_K_M.gguf"));
        assert!(!glob_match("*q4_k_m*.gguf", "Model-Q4_K_M.gguf.txt"));
    }

    #[test]
    fn question_mark_matches_one_character() {
        assert!(glob_match("a?c", "abc"));
        assert!(!glob_match("a?c", "abbc"));
    }

    #[test]
    fn repo_file_prefers_lfs_size_and_oid() {
        let f: RepoFile = serde_json::from_str(
            r#"{"type":"file","path":"m.gguf","size":134,"lfs":{"oid":"sha256:abc123","size":9000000000}}"#,
        )
        .unwrap();
        assert_eq!(f.byte_size(), 9_000_000_000);
        assert_eq!(f.sha256().as_deref(), Some("abc123"));
    }
}

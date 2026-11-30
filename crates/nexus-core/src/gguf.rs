//! Minimal read-only GGUF header parser.
//!
//! Nexus needs three facts from a GGUF that the download catalog cannot know: the
//! real architecture metadata (layer/expert counts of *this* file), the tensor
//! layout (so the prefetcher can warm expert ranges), and whether the file is
//! actually complete. Reading the header is cheap — a few hundred kilobytes at
//! most — so it runs right after a download and before every load.
//!
//! Deliberately not a full GGUF implementation: no tensor data, no mmap, no
//! quantized-type table. Tensor sizes are derived from neighbouring offsets, which
//! GGUF guarantees to be laid out sequentially.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

const MAGIC: u32 = 0x4655_4747; // "GGUF"
const MAX_METADATA: u64 = 1 << 20; // refuse to walk absurd KVs
const MAX_TENSORS: u64 = 1 << 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MetaValue {
    UInt(u64),
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(String),
    Array(Vec<MetaValue>),
}

impl MetaValue {
    /// Numeric view, for the handful of keys the planner reads.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            MetaValue::UInt(v) => Some(*v as f64),
            MetaValue::Int(v) => Some(*v as f64),
            MetaValue::Float(v) => Some(*v),
            MetaValue::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            MetaValue::Text(s) => s.trim().parse().ok(),
            MetaValue::Array(items) => items.first().and_then(|v| v.as_f64()),
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            MetaValue::Text(s) => Some(s.as_str()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TensorInfo {
    pub name: String,
    pub dims: Vec<u64>,
    /// Byte offset relative to the start of the tensor data section.
    pub offset: u64,
    /// Derived from the next tensor's offset (or EOF for the last one).
    pub size: u64,
    pub ggml_type: u32,
}

impl TensorInfo {
    pub fn is_expert(&self) -> bool {
        let n = self.name.to_ascii_lowercase();
        n.contains("expert") || n.contains("exps") || n.contains("_exp.")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GgufInfo {
    pub version: u32,
    pub tensor_count: u64,
    pub metadata: BTreeMap<String, MetaValue>,
    pub tensors: Vec<TensorInfo>,
    /// Absolute file offset where tensor data begins.
    pub data_start: u64,
    pub file_size: u64,
}

impl GgufInfo {
    pub fn read(path: &Path) -> Result<Self> {
        let file = File::open(path).map_err(|e| Error::io(path, e))?;
        let file_size = file.metadata().map_err(|e| Error::io(path, e))?.len();
        Self::read_from(file, file_size).map_err(|e| match e {
            Error::Io { source, .. } => Error::io(path, source),
            other => other,
        })
    }

    fn read_from<R: Read + Seek>(mut reader: R, file_size: u64) -> Result<Self> {
        let magic = read_u32(&mut reader)?;
        if magic != MAGIC {
            return Err(Error::InvalidCatalog(format!(
                "{} is not a GGUF file (magic {magic:#x})",
                "file"
            )));
        }
        let version = read_u32(&mut reader)?;
        if !(2..=3).contains(&version) {
            return Err(Error::InvalidCatalog(format!(
                "unsupported GGUF version {version}"
            )));
        }
        let tensor_count = read_u64(&mut reader)?;
        let kv_count = read_u64(&mut reader)?;
        if tensor_count > MAX_TENSORS || kv_count > MAX_METADATA {
            return Err(Error::InvalidCatalog(format!(
                "implausible GGUF header: {tensor_count} tensors, {kv_count} KVs"
            )));
        }

        let mut metadata = BTreeMap::new();
        for _ in 0..kv_count {
            let key = read_string(&mut reader, 1 << 16)?;
            let value = read_value(&mut reader, 0)?;
            metadata.insert(key, value);
        }

        let mut raw = Vec::with_capacity(tensor_count as usize);
        for _ in 0..tensor_count {
            let name = read_string(&mut reader, 1 << 16)?;
            let n_dims = read_u32(&mut reader)?;
            if n_dims > 8 {
                return Err(Error::InvalidCatalog(format!(
                    "tensor '{name}' declares {n_dims} dimensions"
                )));
            }
            let mut dims = Vec::with_capacity(n_dims as usize);
            for _ in 0..n_dims {
                dims.push(read_u64(&mut reader)?);
            }
            let ggml_type = read_u32(&mut reader)?;
            let offset = read_u64(&mut reader)?;
            raw.push((name, dims, ggml_type, offset));
        }

        let alignment = metadata
            .get("general.alignment")
            .and_then(MetaValue::as_f64)
            .map(|v| v as u64)
            .filter(|v| *v > 0 && v.is_power_of_two())
            .unwrap_or(32);

        let pos = reader.stream_position().map_err(|e| Error::io("gguf", e))?;
        let data_start = pos.div_ceil(alignment) * alignment;

        // Tensor sizes come from the next offset: no quant table needed.
        let mut sorted: Vec<usize> = (0..raw.len()).collect();
        sorted.sort_by_key(|i| raw[*i].3);

        let mut tensors = Vec::with_capacity(raw.len());
        let data_len = file_size.saturating_sub(data_start);
        for (rank, &idx) in sorted.iter().enumerate() {
            let (name, dims, ggml_type, offset) = raw[idx].clone();
            let next = sorted.get(rank + 1).map(|&j| raw[j].3).unwrap_or(data_len);
            let size = next.saturating_sub(offset);
            tensors.push(TensorInfo {
                name,
                dims,
                offset,
                size,
                ggml_type,
            });
        }
        tensors.sort_by_key(|t| t.offset);

        Ok(GgufInfo {
            version,
            tensor_count,
            metadata,
            tensors,
            data_start,
            file_size,
        })
    }

    /// `general.architecture`, e.g. `"qwen3moe"`.
    pub fn architecture(&self) -> Option<&str> {
        self.metadata.get("general.architecture")?.as_str()
    }

    pub fn name(&self) -> Option<&str> {
        self.metadata.get("general.name")?.as_str()
    }

    /// Read `<arch>.<key>`, falling back to a bare `<key>`.
    pub fn arch_u32(&self, key: &str) -> Option<u32> {
        let arch = self.architecture()?;
        self.metadata
            .get(&format!("{arch}.{key}"))
            .or_else(|| self.metadata.get(key))
            .and_then(MetaValue::as_f64)
            .map(|v| v as u32)
    }

    pub fn n_layers(&self) -> Option<u32> {
        self.arch_u32("block_count")
    }

    pub fn n_experts(&self) -> Option<u32> {
        self.arch_u32("expert_count")
    }

    pub fn n_kv_heads(&self) -> Option<u32> {
        self.arch_u32("attention.head_count_kv")
    }

    pub fn context_length(&self) -> Option<u32> {
        self.arch_u32("context_length")
    }

    /// Sum of expert tensor sizes: the bytes that stream on a 120B-class model.
    pub fn expert_bytes(&self) -> u64 {
        self.tensors
            .iter()
            .filter(|t| t.is_expert())
            .map(|t| t.size)
            .sum()
    }

    pub fn expert_tensors(&self) -> impl Iterator<Item = &TensorInfo> {
        self.tensors.iter().filter(|t| t.is_expert())
    }

    /// A cheap sanity check that the file is at least as large as its tensors claim.
    /// Catches truncated downloads before llama.cpp reports a confusing error.
    pub fn is_complete(&self) -> bool {
        let end = self
            .tensors
            .iter()
            .map(|t| self.data_start + t.offset + t.size)
            .max()
            .unwrap_or(self.data_start);
        end <= self.file_size
    }
}

fn read_exact_n<R: Read>(reader: &mut R, n: usize) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; n];
    reader
        .read_exact(&mut buf)
        .map_err(|e| Error::io("gguf", e))?;
    Ok(buf)
}

fn read_u32<R: Read>(reader: &mut R) -> Result<u32> {
    let b = read_exact_n(reader, 4)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_u64<R: Read>(reader: &mut R) -> Result<u64> {
    let b = read_exact_n(reader, 8)?;
    Ok(u64::from_le_bytes([
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
    ]))
}

fn read_string<R: Read>(reader: &mut R, max: u64) -> Result<String> {
    let len = read_u64(reader)?;
    if len > max {
        return Err(Error::InvalidCatalog(format!(
            "GGUF string of {len} bytes exceeds {max}"
        )));
    }
    let bytes = read_exact_n(reader, len as usize)?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

fn read_value<R: Read>(reader: &mut R, depth: u32) -> Result<MetaValue> {
    if depth > 8 {
        return Err(Error::InvalidCatalog("GGUF array nesting too deep".into()));
    }
    let ty = read_u32(reader)?;
    Ok(match ty {
        0 => MetaValue::UInt(read_exact_n(reader, 1)?[0] as u64),
        1 => MetaValue::Int(read_exact_n(reader, 1)?[0] as i8 as i64),
        2 => {
            let b = read_exact_n(reader, 2)?;
            MetaValue::UInt(u16::from_le_bytes([b[0], b[1]]) as u64)
        }
        3 => {
            let b = read_exact_n(reader, 2)?;
            MetaValue::Int(i16::from_le_bytes([b[0], b[1]]) as i64)
        }
        4 => MetaValue::UInt(read_u32(reader)? as u64),
        5 => MetaValue::Int(read_u32(reader)? as i32 as i64),
        6 => {
            let b = read_exact_n(reader, 4)?;
            MetaValue::Float(f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64)
        }
        7 => MetaValue::Bool(read_exact_n(reader, 1)?[0] != 0),
        8 => MetaValue::Text(read_string(reader, 1 << 22)?),
        9 => {
            let elem_ty = read_u32(reader)?;
            let count = read_u64(reader)?;
            if count > 1 << 20 {
                return Err(Error::InvalidCatalog(format!(
                    "GGUF array of {count} elements is implausible"
                )));
            }
            let mut items = Vec::with_capacity(count.min(4096) as usize);
            for i in 0..count {
                let v = read_value_inner(reader, elem_ty, depth + 1)?;
                if i < 4096 {
                    items.push(v);
                }
            }
            MetaValue::Array(items)
        }
        10 => MetaValue::UInt(read_u64(reader)?),
        11 => MetaValue::Int(read_u64(reader)? as i64),
        12 => {
            let b = read_exact_n(reader, 8)?;
            MetaValue::Float(f64::from_le_bytes([
                b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
            ]))
        }
        other => {
            return Err(Error::InvalidCatalog(format!(
                "unknown GGUF metadata value type {other}"
            )))
        }
    })
}

fn read_value_inner<R: Read>(reader: &mut R, ty: u32, depth: u32) -> Result<MetaValue> {
    if depth > 8 {
        return Err(Error::InvalidCatalog("GGUF array nesting too deep".into()));
    }
    if ty == 9 {
        // Nested arrays carry their own element type.
        let elem_ty = read_u32(reader)?;
        let count = read_u64(reader)?;
        if count > 1 << 20 {
            return Err(Error::InvalidCatalog("GGUF nested array too large".into()));
        }
        let mut items = Vec::new();
        for i in 0..count {
            let v = read_value_inner(reader, elem_ty, depth + 1)?;
            if i < 4096 {
                items.push(v);
            }
        }
        return Ok(MetaValue::Array(items));
    }
    // Re-dispatch on the known scalar types without re-reading the type tag.
    Ok(match ty {
        0 | 2 | 4 => {
            let bytes = match ty {
                0 => 1,
                2 => 2,
                _ => 4,
            };
            let b = read_exact_n(reader, bytes)?;
            let v = match bytes {
                1 => b[0] as u64,
                2 => u16::from_le_bytes([b[0], b[1]]) as u64,
                _ => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64,
            };
            MetaValue::UInt(v)
        }
        1 | 3 | 5 => {
            let b = read_exact_n(
                reader,
                if ty == 1 {
                    1
                } else if ty == 3 {
                    2
                } else {
                    4
                },
            )?;
            MetaValue::Int(match ty {
                1 => b[0] as i8 as i64,
                3 => i16::from_le_bytes([b[0], b[1]]) as i64,
                _ => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as i64,
            })
        }
        6 => {
            let b = read_exact_n(reader, 4)?;
            MetaValue::Float(f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64)
        }
        7 => MetaValue::Bool(read_exact_n(reader, 1)?[0] != 0),
        8 => MetaValue::Text(read_string(reader, 1 << 22)?),
        10 => MetaValue::UInt(read_u64(reader)?),
        11 => MetaValue::Int(read_u64(reader)? as i64),
        12 => {
            let b = read_exact_n(reader, 8)?;
            MetaValue::Float(f64::from_le_bytes([
                b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
            ]))
        }
        other => {
            return Err(Error::InvalidCatalog(format!(
                "unknown GGUF array element type {other}"
            )))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    fn push_str(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&(s.len() as u64).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    }

    fn push_str_kv(out: &mut Vec<u8>, key: &str, value: &str) {
        push_str(out, key);
        out.extend_from_slice(&8u32.to_le_bytes());
        push_str(out, value);
    }

    fn push_u32_kv(out: &mut Vec<u8>, key: &str, value: u32) {
        push_str(out, key);
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn push_tensor(out: &mut Vec<u8>, name: &str, dims: &[u64], ty: u32, offset: u64) {
        push_str(out, name);
        out.extend_from_slice(&(dims.len() as u32).to_le_bytes());
        for d in dims {
            out.extend_from_slice(&d.to_le_bytes());
        }
        out.extend_from_slice(&ty.to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
    }

    fn build_sample() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&MAGIC.to_le_bytes());
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&3u64.to_le_bytes()); // tensors
        out.extend_from_slice(&5u64.to_le_bytes()); // kvs
        push_str_kv(&mut out, "general.architecture", "qwen3moe");
        push_str_kv(&mut out, "general.name", "Synthetic MoE");
        push_u32_kv(&mut out, "qwen3moe.block_count", 28);
        push_u32_kv(&mut out, "qwen3moe.expert_count", 64);
        push_u32_kv(&mut out, "qwen3moe.context_length", 40960);

        push_tensor(&mut out, "token_embd.weight", &[128, 64], 1, 0);
        push_tensor(
            &mut out,
            "blk.0.ffn_gate_exps.weight",
            &[128, 64],
            8,
            16_384,
        );
        push_tensor(
            &mut out,
            "blk.0.ffn_down_exps.weight",
            &[128, 64],
            8,
            98_304,
        );
        // Pad tensor data to a plausible file size.
        out.resize(out.len() + 128, 0);
        let data_start = (out.len() as u64).div_ceil(32) * 32;
        out.resize(data_start as usize + 200_000, 0);
        out
    }

    #[test]
    fn parses_header_metadata_and_tensor_layout() {
        let bytes = build_sample();
        let size = bytes.len() as u64;
        let info = GgufInfo::read_from(Cursor::new(bytes), size).unwrap();
        assert_eq!(info.version, 3);
        assert_eq!(info.tensor_count, 3);
        assert_eq!(info.architecture(), Some("qwen3moe"));
        assert_eq!(info.n_layers(), Some(28));
        assert_eq!(info.n_experts(), Some(64));
        assert_eq!(info.context_length(), Some(40960));
        assert_eq!(info.tensors.len(), 3);
        // Sizes are inferred from neighbouring offsets.
        let embd = info
            .tensors
            .iter()
            .find(|t| t.name == "token_embd.weight")
            .unwrap();
        assert_eq!(embd.size, 16_384);
        assert!(info.is_complete());
    }

    #[test]
    fn finds_expert_tensors_for_prefetch() {
        let bytes = build_sample();
        let size = bytes.len() as u64;
        let info = GgufInfo::read_from(Cursor::new(bytes), size).unwrap();
        assert_eq!(info.expert_tensors().count(), 2);
        assert!(info.expert_bytes() > 0);
        assert!(info.expert_bytes() < info.file_size);
    }

    #[test]
    fn rejects_non_gguf_files() {
        let mut cur = Cursor::new(b"not a model at all".to_vec());
        let mut sink = Vec::new();
        cur.read_to_end(&mut sink).unwrap();
        let err = GgufInfo::read_from(Cursor::new(sink), 18).unwrap_err();
        assert!(err.to_string().contains("not a GGUF"));
    }

    #[test]
    fn detects_truncated_downloads() {
        let mut bytes = build_sample();
        // Keep the header, drop most of the tensor data.
        bytes.truncate(bytes.len() - 150_000);
        let size = bytes.len() as u64;
        let info = GgufInfo::read_from(Cursor::new(bytes), size).unwrap();
        assert!(!info.is_complete(), "truncated file must not look complete");
    }

    #[test]
    fn writes_a_readable_file() {
        let dir = std::env::temp_dir().join(format!("nexus-gguf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sample.gguf");
        let mut f = File::create(&path).unwrap();
        f.write_all(&build_sample()).unwrap();
        drop(f);
        let info = GgufInfo::read(&path).unwrap();
        assert_eq!(info.n_experts(), Some(64));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

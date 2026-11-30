// SPDX-License-Identifier: GPL-3.0-only
//! The model hub: finding GGUF models on Hugging Face, picking a quantization, and
//! judging whether it fits this computer's graphics memory before downloading it for
//! Zebra. Pure: the program fetches the pages and writes the file.
use crate::json::{self, Value};
use alloc::{format, string::String, vec::Vec};

pub const HF: &str = "https://huggingface.co";

/// A model repository in search results.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo { pub id: String, pub downloads: u64, pub likes: u64 }

/// One GGUF file in a repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File { pub path: String, pub size: u64, pub quant: String }

/// The search address: GGUF models matching `query`, most downloaded first.
pub fn search_url(query: &str) -> String {
    format!("{HF}/api/models?search={}&filter=gguf&sort=downloads&direction=-1&limit=30", crate::web::encode(query.trim()))
}

pub fn parse_search(body: &str) -> Result<Vec<Repo>, String> {
    let v = json::parse(body.trim()).map_err(|_| String::from("Hugging Face's answer isn't JSON."))?;
    let list = v.as_array().ok_or_else(|| String::from("Hugging Face sent no model list."))?;
    Ok(list.iter().filter_map(|m| {
        let id = m.get("id").or_else(|| m.get("modelId")).and_then(Value::as_str)?;
        Some(Repo { id: id.into(), downloads: m.get("downloads").and_then(Value::as_u64).unwrap_or(0), likes: m.get("likes").and_then(Value::as_u64).unwrap_or(0) })
    }).collect())
}

/// The address listing a repository's files (folders included, one level).
pub fn tree_url(repo: &str) -> String { format!("{HF}/api/models/{repo}/tree/main?recursive=true") }

/// The GGUF files in a tree listing, smallest first. Split files (`-00001-of-00003`)
/// are listed by their first part with the whole size.
pub fn parse_tree(body: &str) -> Result<Vec<File>, String> {
    let v = json::parse(body.trim()).map_err(|_| String::from("Hugging Face's file list isn't JSON."))?;
    let list = v.as_array().ok_or_else(|| String::from("Hugging Face sent no file list."))?;
    let mut out: Vec<File> = Vec::new();
    for f in list {
        if f.str_of("type") != "file" { continue; }
        let path = f.str_of("path");
        if !path.to_ascii_lowercase().ends_with(".gguf") || path.contains("mmproj") { continue; }
        let size = f.get("lfs").and_then(|l| l.get("size")).and_then(Value::as_u64).or_else(|| f.get("size").and_then(Value::as_u64)).unwrap_or(0);
        if let Some(i) = path.find("-of-") {
            // model-Q4_K_M-00002-of-00003.gguf: add to part 1.
            let first = format!("{}00001{}", &path[..path[..i].rfind('-').map_or(i, |d| d + 1)], &path[i..]);
            if let Some(o) = out.iter_mut().find(|o| o.path == first) { o.size += size; continue; }
            if !path[..i].ends_with("00001") {
                out.push(File { path: first, size, quant: quant_of(path) });
                continue;
            }
        }
        out.push(File { path: path.into(), size, quant: quant_of(path) });
    }
    out.sort_by_key(|f| f.size);
    Ok(out)
}

/// The quantization in a file name: Q4_K_M, IQ3_XS, Q8_0, F16, BF16 ...
pub fn quant_of(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_uppercase();
    let name = name.trim_end_matches(".GGUF");
    for part in name.split(['-', '.']).rev() {
        let p = part.trim();
        let q = p.starts_with('Q') && p.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
            || p.starts_with("IQ") && p.as_bytes().get(2).is_some_and(u8::is_ascii_digit)
            || matches!(p, "F16" | "BF16" | "F32" | "FP16");
        if q { return p.into(); }
    }
    String::from("?")
}

/// The download address of a file.
pub fn file_url(repo: &str, path: &str) -> String { format!("{HF}/{repo}/resolve/main/{path}") }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// All of it in graphics memory, with room for the context.
    Gpu,
    /// Some layers on the processor: works, slower.
    Partial,
    /// Bigger than graphics and main memory together.
    TooBig,
}

impl Fit {
    pub fn label(self) -> &'static str {
        match self { Fit::Gpu => "Fits on the GPU", Fit::Partial => "Partly on the GPU (slower)", Fit::TooBig => "Too big for this computer" }
    }
}

/// Memory a context of `ctx` tokens needs beside the weights, roughly: the KV cache
/// grows with the model, so it is taken as a share of the file (a 7B Q4 model at 8k
/// context needs about 1 GB), plus a fixed working area.
pub fn overhead(size: u64, ctx: u32) -> u64 {
    let kv = (size as u128 * u128::from(ctx) / (8192 * 4)) as u64;
    kv + 600 * 1024 * 1024
}

/// Whether a file of `size` bytes with a `ctx`-token context fits `vram` and `ram`.
pub fn fit(size: u64, ctx: u32, vram: u64, ram: u64) -> Fit {
    let need = size + overhead(size, ctx);
    if need <= vram { Fit::Gpu } else if need <= vram + ram.saturating_mul(3) / 4 { Fit::Partial } else { Fit::TooBig }
}

/// "4.37 GB".
pub fn size_text(bytes: u64) -> String {
    if bytes >= 1 << 30 { format!("{:.2} GB", bytes as f64 / (1u64 << 30) as f64) } else { format!("{} MB", bytes.div_ceil(1 << 20)) }
}

/// A file name for a download, safe for any folder: `owner--repo--file.gguf`.
pub fn local_name(repo: &str, path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    format!("{}--{file}", repo.replace('/', "--")).chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_hugging_face() {
        let s = parse_search(r#"[{"id":"bartowski/Qwen3-8B-GGUF","downloads":12000,"likes":40},{"modelId":"x/y"}]"#).unwrap();
        assert_eq!(s[0], Repo { id: "bartowski/Qwen3-8B-GGUF".into(), downloads: 12000, likes: 40 });
        assert_eq!(s[1].id, "x/y");
        let t = parse_tree(r#"[
            {"type":"file","path":"README.md","size":10},
            {"type":"file","path":"Qwen3-8B-Q8_0.gguf","size":200,"lfs":{"size":8700000000}},
            {"type":"file","path":"Qwen3-8B-Q4_K_M.gguf","size":200,"lfs":{"size":5030000000}},
            {"type":"file","path":"mmproj-f16.gguf","size":200,"lfs":{"size":800}},
            {"type":"file","path":"big/Qwen3-8B-BF16-00001-of-00002.gguf","lfs":{"size":9000000000}},
            {"type":"file","path":"big/Qwen3-8B-BF16-00002-of-00002.gguf","lfs":{"size":7000000000}},
            {"type":"directory","path":"big"}]"#).unwrap();
        assert_eq!(t.iter().map(|f| (f.quant.as_str(), f.size)).collect::<Vec<_>>(), alloc::vec![("Q4_K_M", 5_030_000_000), ("Q8_0", 8_700_000_000), ("BF16", 16_000_000_000)]);
        assert_eq!(quant_of("model.IQ3_XS.gguf"), "IQ3_XS");
        assert!(file_url("a/b", "c.gguf").ends_with("/a/b/resolve/main/c.gguf"));
        assert_eq!(local_name("a/b", "dir/c d.gguf"), "a--b--c_d.gguf");
    }

    #[test]
    fn judges_fit() {
        let gb = 1u64 << 30;
        assert_eq!(fit(4 * gb + gb / 2, 8192, 8 * gb, 32 * gb), Fit::Gpu);
        assert_eq!(fit(8 * gb, 8192, 8 * gb, 32 * gb), Fit::Partial);
        assert_eq!(fit(60 * gb, 8192, 8 * gb, 32 * gb), Fit::TooBig);
        assert_eq!(size_text(5_030_000_000), "4.68 GB");
    }
}

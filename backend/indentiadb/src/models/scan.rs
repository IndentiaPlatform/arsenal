//! Conservative data-only import. Never execute upstream model code or deserialize pickle.
use super::*;
use tokio::io::AsyncReadExt;
type Result<T> = std::result::Result<T, &'static str>;
const MAX_HEADER: u64 = 8 * 1024 * 1024;

pub(super) fn check_path(path: &str) -> Result<()> {
    if path.split('/').any(|p| p.eq_ignore_ascii_case(".git")) {
        return Err("Reserved Git path");
    }
    let name = path.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    if matches!(
        name.as_str(),
        ".gitattributes" | ".gitignore" | "license" | "notice" | "merges.txt"
    ) || matches!(
        name.rsplit_once('.').map(|x| x.1),
        Some(
            "safetensors"
                | "gguf"
                | "json"
                | "txt"
                | "md"
                | "model"
                | "tiktoken"
                | "jinja"
                | "yaml"
                | "yml"
                | "png"
                | "jpeg"
                | "jpg"
                | "webp"
        )
    ) {
        Ok(())
    } else {
        Err("Unsupported model file. Import a data-only snapshot without pickle or executable code")
    }
}
fn tensors(header: &[u8], length: u64) -> Result<u64> {
    let doc: Value = serde_json::from_slice(header).map_err(|_| "Invalid safetensors JSON")?;
    let mut spans = Vec::new();
    let mut params = 0u64;
    for (name, t) in doc.as_object().ok_or("Invalid safetensors object")? {
        if name == "__metadata__" {
            continue;
        }
        let width: u64 = match t["dtype"].as_str() {
            Some("I8" | "U8" | "BOOL" | "F8_E4M3" | "F8_E5M2" | "F8_E8M0") => 1,
            Some("I16" | "U16" | "F16" | "BF16") => 2,
            Some("I32" | "U32" | "F32") => 4,
            Some("I64" | "U64" | "F64") => 8,
            _ => return Err("Unsupported tensor dtype"),
        };
        let count = t["shape"]
            .as_array()
            .ok_or("Invalid tensor shape")?
            .iter()
            .try_fold(1u64, |acc, d| acc.checked_mul(d.as_u64()?))
            .ok_or("Invalid tensor size")?;
        let offsets = t["data_offsets"]
            .as_array()
            .filter(|v| v.len() == 2)
            .ok_or("Invalid tensor offsets")?;
        let from = offsets[0].as_u64().ok_or("Invalid tensor start")?;
        let to = offsets[1].as_u64().ok_or("Invalid tensor end")?;
        if count.checked_mul(width).and_then(|n| from.checked_add(n)) != Some(to) {
            return Err("Tensor byte count mismatch");
        }
        spans.push((from, to));
        params = params.checked_add(count).ok_or("Tensor count overflow")?;
    }
    spans.sort_unstable();
    let mut offset = 0;
    for (from, to) in spans {
        if from != offset {
            return Err("Tensor data overlap or gap");
        }
        offset = to;
    }
    if offset != length || params == 0 {
        return Err("Incomplete tensor data");
    }
    Ok(params)
}
pub(super) async fn inspect(db: &Db, entries: &[Entry]) -> Result<Value> {
    let mut meta = json!({"scan":"data-only-v1"});
    let mut params = 0u64;
    let mut weights = 0;
    for e in entries {
        let mut f = storage::checked(db, &e.sha256, e.size)
            .await
            .map_err(|_| "Missing or corrupt model blob")?;
        let name = e.path.to_ascii_lowercase();
        if name.ends_with(".safetensors") {
            let n = f
                .read_u64_le()
                .await
                .map_err(|_| "Missing safetensors header")?;
            if n > MAX_HEADER || n + 8 > e.size {
                return Err("Oversized safetensors header");
            }
            let mut buf = vec![0; n as usize];
            f.read_exact(&mut buf)
                .await
                .map_err(|_| "Short safetensors header")?;
            params = params
                .checked_add(tensors(&buf, e.size - n - 8)?)
                .ok_or("Tensor count overflow")?;
            weights += 1;
        } else if name.ends_with(".gguf") {
            let mut head = [0; 24];
            f.read_exact(&mut head)
                .await
                .map_err(|_| "Short GGUF header")?;
            if &head[..4] != b"GGUF" || !matches!(&head[4..8], [2 | 3, 0, 0, 0]) || e.size <= 24 {
                return Err("Invalid GGUF header");
            }
            weights += 1;
        } else if name == "config.json" || name.ends_with(".safetensors.index.json") {
            if e.size > MAX_HEADER {
                return Err("Oversized config or shard index");
            }
            let mut buf = Vec::new();
            f.take(MAX_HEADER)
                .read_to_end(&mut buf)
                .await
                .map_err(|_| "Cannot read metadata")?;
            let config: Value =
                serde_json::from_slice(&buf).map_err(|_| "Invalid model metadata")?;
            if name == "config.json" {
                for (field, val) in [
                    ("architecture", &config["model_type"]),
                    (
                        "dtype",
                        config.get("dtype").unwrap_or(&config["torch_dtype"]),
                    ),
                    (
                        "quantization",
                        &config["quantization_config"]["quant_method"],
                    ),
                ] {
                    if let Some(s) = val.as_str().filter(|s| s.len() <= 128) {
                        meta[field] = json!(s)
                    }
                }
            } else {
                let base = e
                    .path
                    .rsplit_once('/')
                    .map(|p| format!("{}/", p.0))
                    .unwrap_or_default();
                let shards = config["weight_map"]
                    .as_object()
                    .ok_or("Invalid shard map")?;
                if shards.is_empty() {
                    return Err("Empty shard map");
                }
                for shard in shards.values() {
                    let full = format!("{base}{}", shard.as_str().ok_or("Invalid shard")?);
                    if !full.ends_with(".safetensors")
                        || entries.binary_search_by(|e| e.path.cmp(&full)).is_err()
                    {
                        return Err("Missing model shard");
                    }
                }
            }
        }
    }
    meta["weights"] = json!(weights);
    meta["tensorElements"] = json!(params);
    Ok(meta)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_pickle_or_code() {
        for file in [
            "dir/MODEL.BIN",
            "train.pt",
            "foo.py",
            "evil.PKL",
            "evil.so",
            "dir/.Git/config.json",
        ] {
            assert!(check_path(file).is_err())
        }
    }
    #[test]
    fn valid_layout_and_truncation() {
        let header = br#"{"x":{"dtype":"BF16","data_offsets":[0,4],"shape":[2]}}"#;
        assert_eq!(tensors(header, 4), Ok(2));
        assert!(tensors(header, 3).is_err());
        assert!(tensors(
            br#"{"x":{"dtype":"F32","data_offsets":[0,4],"shape":[9223372036854775808]}}"#,
            4
        )
        .is_err());
    }
}

//! ML model files in generic repositories (plan task 8.2; REQ-XRAY-DATA-093,
//! REQ-XRAY-DATA-038).
//!
//! The native model scanner only looks at huggingface/mlmodel repositories,
//! so a model file stored in a generic repository is recognised here by its
//! extension: the list supportedTechnologies gives for the generic entry.
//! The file becomes the artifact's root component
//! `<format>:<file name>:<sha256>` (`pickle:model.pkl:<sha256>`) with the purl
//! `pkg:model/<format>/<file name>@<sha256>`. A model carries no CVEs and,
//! unless something says otherwise, the licence `no-license`.

use crate::compat::scan::findings::ComponentId;

/// The stored package type of a model component (shown as `Model`).
pub const PKG_TYPE: &str = "mlmodel";

/// The licence of a model nothing names one for.
pub const NO_LICENSE: &str = "no-license";

/// Extension (lower case, with its dot) → model format. Only `pickle` is
/// compatibility API; the other format names follow the frameworks.
const FORMATS: [(&str, &str); 22] = [
    (".pkl", "pickle"),
    (".dill", "dill"),
    (".joblib", "joblib"),
    (".pt", "pytorch"),
    (".pth", "pytorch"),
    (".ckpt", "pytorch"),
    (".onnx", "onnx"),
    (".keras", "keras"),
    (".h5", "h5"),
    (".hdf5", "h5"),
    (".safetensors", "safetensors"),
    (".gguf", "gguf"),
    (".ggml", "ggml"),
    (".tflite", "tflite"),
    (".pb", "tensorflow"),
    (".npy", "numpy"),
    (".npz", "numpy"),
    (".flax", "flax"),
    (".msgpack", "flax"),
    (".mpk", "msgpack"),
    (".nemo", "nemo"),
    (".pdparams", "paddle"),
];

/// Every format name a model component id may carry.
pub fn is_format(scheme: &str) -> bool {
    scheme == "model" || FORMATS.iter().any(|(_, f)| *f == scheme)
}

/// The model format of a file name, by its extension (case-insensitive).
pub fn format_of(file_name: &str) -> Option<&'static str> {
    let lower = file_name.to_ascii_lowercase();
    let dot = lower.rfind('.')?;
    if dot == 0 {
        return None;
    }
    let ext = &lower[dot..];
    FORMATS.iter().find(|(e, _)| *e == ext).map(|(_, f)| *f)
}

/// The component of a model file, or `None` for anything else (or without a
/// checksum to name it by).
pub fn identify(file_name: &str, sha256: &str) -> Option<ComponentId> {
    let sha = sha256.trim().to_ascii_lowercase();
    if sha.is_empty() || file_name.is_empty() {
        return None;
    }
    let format = format_of(file_name)?;
    let id = format!("{format}:{file_name}:{sha}");
    Some(ComponentId {
        scheme: id.clone(),
        short: id,
        purl: format!("pkg:model/{format}/{file_name}@{sha}"),
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests;

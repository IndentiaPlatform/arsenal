use super::*;

const SHA: &str = "4f6c0b3a2e1d9c8b7a6f5e4d3c2b1a0f9e8d7c6b5a4f3e2d1c0b9a8f7e6d5c4b";

#[test]
fn a_pickle_is_a_model() {
    let c = identify("model.pkl", SHA).unwrap();
    assert_eq!(c.scheme, format!("pickle:model.pkl:{SHA}"));
    assert_eq!(c.short, c.scheme);
    assert_eq!(c.purl, format!("pkg:model/pickle/model.pkl@{SHA}"));
}

#[test]
fn extensions_are_case_insensitive_and_the_name_is_kept() {
    let c = identify("Net.PTH", &SHA.to_ascii_uppercase()).unwrap();
    assert_eq!(c.scheme, format!("pytorch:Net.PTH:{SHA}"));
}

#[test]
fn every_listed_extension_has_a_format() {
    for ext in [
        ".ckpt",
        ".dill",
        ".flax",
        ".ggml",
        ".gguf",
        ".h5",
        ".hdf5",
        ".joblib",
        ".keras",
        ".mpk",
        ".msgpack",
        ".nemo",
        ".npy",
        ".npz",
        ".onnx",
        ".pb",
        ".pdparams",
        ".pkl",
        ".pt",
        ".pth",
        ".safetensors",
        ".tflite",
    ] {
        let f = format_of(&format!("m{ext}")).unwrap_or_else(|| panic!("{ext}"));
        assert!(is_format(f), "{ext} -> {f}");
    }
}

#[test]
fn other_files_are_not_models() {
    assert!(identify("bundle.zip", SHA).is_none());
    assert!(identify("pkl", SHA).is_none());
    assert!(identify(".pkl", SHA).is_none());
    assert!(identify("model.pkl.txt", SHA).is_none());
    assert!(identify("model.pkl", " ").is_none());
    assert!(!is_format("npm"));
    assert!(is_format("model"));
}

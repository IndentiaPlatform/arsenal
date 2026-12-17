use super::*;

const DB: &str = "C:Q1abc=\nP:busybox\nV:1.30.1-r5\nA:x86_64\nL:GPL-2.0-only\n\n\
P:musl\nV:1.1.22-r4\nL:MIT\n\nP:zlib\nV:1.2.11-r1\nL:Zlib AND MIT\n";

fn layer_tgz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    for (path, body) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(body.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, path, *body).unwrap();
    }
    let tar = b.into_inner().unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut gz, &tar).unwrap();
    gz.finish().unwrap()
}

#[test]
fn manifest_paths_map_both_ways() {
    assert_eq!(
        manifest_ref("v2/alpine/manifests/3.10"),
        Some(("alpine", "3.10"))
    );
    assert_eq!(
        manifest_ref("v2/a/b/manifests/sha256:ab"),
        Some(("a/b", "sha256:ab"))
    );
    assert_eq!(manifest_ref("alpine/3.10/manifest.json"), None);
    assert_eq!(
        stored_path("alpine/3.10/manifest.json").as_deref(),
        Some("v2/alpine/manifests/3.10")
    );
    assert_eq!(
        stored_path("/a/b/1/list.manifest.json").as_deref(),
        Some("v2/a/b/manifests/1")
    );
    assert_eq!(stored_path("manifest.json"), None);
    assert_eq!(stored_path("x/y.json"), None);
    assert_eq!(
        wire_path("v2/alpine/manifests/3.10", None),
        "alpine/3.10/manifest.json"
    );
    assert_eq!(
        wire_path(
            "v2/i/manifests/1",
            Some("application/vnd.oci.image.index.v1+json")
        ),
        "i/1/list.manifest.json"
    );
    assert_eq!(wire_path("lodash/-/l.tgz", None), "lodash/-/l.tgz");
    assert_eq!(
        candidates("i/1/manifest.json"),
        vec!["i/1/manifest.json".to_string(), "v2/i/manifests/1".into()]
    );
    assert_eq!(candidates("/a.tgz"), vec!["a.tgz".to_string()]);
}

#[test]
fn the_root_is_the_image_and_tag() {
    let r = root("alpine", "3.10");
    assert_eq!(r.scheme, "docker://alpine:3.10");
    assert_eq!(r.short, "alpine:3.10");
    assert_eq!(r.purl, "pkg:docker/alpine@3.10");
}

#[test]
fn layers_come_from_the_manifest() {
    let m = br#"{"config":{"digest":"sha256:c"},"layers":[{"digest":"sha256:a"},{"digest":"sha256:b"},{"digest":"md5:x"}]}"#;
    assert_eq!(layers(m), vec!["sha256:a", "sha256:b"]);
    assert!(layers(br#"{"manifests":[]}"#).is_empty());
    assert!(layers(b"nope").is_empty());
    assert_eq!(layer_file("sha256:ab"), "sha256__ab.tar.gz");
}

#[test]
fn the_apk_database_is_parsed() {
    let p = parse_apk_db(DB);
    assert_eq!(p.len(), 3);
    assert_eq!(p[0].name, "busybox");
    assert_eq!(p[0].version, "1.30.1-r5");
    assert!(!p[0].licenses.is_empty());
    assert_eq!(p[1].licenses, vec!["MIT"]);
    assert_eq!(p[2].licenses.len(), 2);
    assert!(parse_apk_db("P:only-name\n").is_empty());
}

#[test]
fn releases_keep_major_and_minor() {
    assert_eq!(alpine_release("3.10.9\n").as_deref(), Some("3.10"));
    assert_eq!(alpine_release("edge").as_deref(), Some("edge"));
    assert_eq!(alpine_release(""), None);
}

#[test]
fn components_have_alpine_and_model_ids() {
    let c = apk_component("3.10", "busybox", "1.30.1-r5");
    assert_eq!(c.scheme, "alpine://3.10:busybox:1.30.1-r5");
    assert_eq!(c.short, "3.10:busybox:1.30.1-r5");
    assert_eq!(c.purl, "pkg:alpine/alpine/busybox@1.30.1-r5");
    let m = model_component("model.pkl", "ab").unwrap();
    assert_eq!(m.scheme, "model://pickle:model.pkl:ab");
    assert_eq!(m.short, "pickle:model.pkl:ab");
    assert!(model_component("a.txt", "ab").is_none());
}

#[test]
fn physical_paths_name_the_layer() {
    assert_eq!(
        physical_path("alpine", "sha256__ab.tar.gz/3.10:busybox:1").as_deref(),
        Some("sha256__ab.tar.gz/lib/apk/db/installed")
    );
    assert_eq!(
        physical_path("mlmodel", "sha256__ab.tar.gz/opt/model.pkl").as_deref(),
        Some("sha256__ab.tar.gz/opt/model.pkl")
    );
    assert_eq!(physical_path("npm", "inner.zip/lodash.tgz"), None);
    assert_eq!(physical_path("npm", "lodash.tgz"), None);
}

#[test]
fn layers_are_read_and_turned_into_components() {
    let base = layer_tgz(&[
        ("etc/alpine-release", b"3.10.9\n"),
        ("lib/apk/db/installed", DB.as_bytes()),
        ("bin/busybox", b"elf"),
    ]);
    let top = layer_tgz(&[("opt/model.pkl", b"\x80\x04pickle")]);
    let l0 = read_layer(&base);
    assert_eq!(l0.release.as_deref(), Some("3.10"));
    assert!(l0.apk_db.is_some());
    let l1 = read_layer(&top);
    assert_eq!(l1.models.len(), 1);
    assert_eq!(l1.models[0].0, "opt/model.pkl");
    let sha = l1.models[0].1.clone();
    let comps = components(&[("sha256:aa".into(), l0), ("sha256:bb".into(), l1)]);
    assert_eq!(comps.len(), 4);
    assert_eq!(comps[0].path, "sha256__aa.tar.gz/3.10:busybox:1.30.1-r5");
    assert_eq!(comps[0].pkg_type, ALPINE);
    let m = &comps[3];
    assert_eq!(m.pkg_type, model::PKG_TYPE);
    assert_eq!(m.path, "sha256__bb.tar.gz/opt/model.pkl");
    assert_eq!(m.id.short, format!("pickle:model.pkl:{sha}"));
    assert_eq!(m.licenses, vec!["no-license"]);
}

#[test]
fn a_package_sits_in_the_first_layer_listing_it() {
    let db2 = format!("{DB}\nP:curl\nV:7.66.0-r0\nL:MIT\n");
    let comps = components(&[
        (
            "sha256:aa".into(),
            LayerContent {
                apk_db: Some(DB.into()),
                release: Some("3.10".into()),
                models: vec![],
            },
        ),
        (
            "sha256:bb".into(),
            LayerContent {
                apk_db: Some(db2),
                release: None,
                models: vec![],
            },
        ),
    ]);
    assert_eq!(comps.len(), 4);
    assert!(comps[0].path.starts_with("sha256__aa.tar.gz/"));
    assert_eq!(comps[3].path, "sha256__bb.tar.gz/3.10:curl:7.66.0-r0");
}

#[test]
fn unreadable_layers_hold_nothing() {
    assert_eq!(read_layer(b"\x1f\x8bgarbage"), LayerContent::default());
    assert_eq!(read_layer(b""), LayerContent::default());
    assert!(components(&[]).is_empty());
}

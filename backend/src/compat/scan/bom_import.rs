//! CycloneDX documents as graph-scan trees (plan task 5.6; REQ-XRAY-DATA-102).
//!
//! `jf sbom-enrich` posts the user's CycloneDX JSON (`scan/import`) or XML
//! (`scan/import_xml`). Both parse into one [`Bom`]: the components that carry
//! a package URL, the `dependencies` edges and the metadata root. [`tree`]
//! turns it into the `{component_id, nodes}` shape of `POST scan/graph`, so
//! the import runs the same graph-scan job ([`crate::compat::scan::graph`]).
//! Phase 8.4 (SBOM files in generic repositories) reuses the parsers.

use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

use crate::compat::scan::findings::component_from_purl;

/// At most this many tree nodes are produced (shared sub-trees repeat).
const MAX_NODES: usize = 20_000;
/// The tree is not built deeper than this.
const MAX_DEPTH: usize = 32;

/// One component of an SBOM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BomComponent {
    /// `bom-ref`, if any.
    pub bom_ref: Option<String>,
    /// The package URL; components without one are not kept.
    pub purl: String,
}

/// What a CycloneDX document names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bom {
    /// `metadata.component`, if it has a purl or a bom-ref.
    pub root: Option<BomComponent>,
    pub components: Vec<BomComponent>,
    /// `ref` → `dependsOn`, in document order.
    pub dependencies: Vec<(String, Vec<String>)>,
    /// `<name>:<version>` of the described root (`epapp:1.0`), if named.
    pub label: Option<String>,
}

/// `<name>:<version>` (or just the name) of a root; `None` without a name.
fn label_of(name: Option<&str>, version: Option<&str>) -> Option<String> {
    let name = name.map(str::trim).filter(|n| !n.is_empty())?;
    Some(match version.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => format!("{name}:{v}"),
        None => name.to_string(),
    })
}

impl BomComponent {
    fn key(&self) -> String {
        self.bom_ref.clone().unwrap_or_else(|| self.purl.clone())
    }
}

/// A CycloneDX JSON document; `None` unless it is an object with
/// `bomFormat: CycloneDX` or a `components` list.
pub fn parse_json(body: &[u8]) -> Option<Bom> {
    let doc: Value = serde_json::from_slice(body).ok()?;
    let obj = doc.as_object()?;
    let is_cdx = obj.get("bomFormat").and_then(Value::as_str) == Some("CycloneDX")
        || obj.get("components").is_some_and(Value::is_array);
    if !is_cdx {
        return None;
    }
    let mut bom = Bom {
        root: doc.pointer("/metadata/component").and_then(json_component),
        label: label_of(
            doc.pointer("/metadata/component/name")
                .and_then(Value::as_str),
            doc.pointer("/metadata/component/version")
                .and_then(Value::as_str),
        ),
        ..Bom::default()
    };
    collect_json(doc.get("components"), &mut bom.components, 0);
    for d in doc
        .get("dependencies")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(r) = d.get("ref").and_then(Value::as_str) else {
            continue;
        };
        let on = d
            .get("dependsOn")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        bom.dependencies.push((r.to_string(), on));
    }
    Some(bom)
}

fn json_component(c: &Value) -> Option<BomComponent> {
    let bom_ref = c.get("bom-ref").and_then(Value::as_str).map(str::to_string);
    let purl = c
        .get("purl")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    (!purl.is_empty() || bom_ref.is_some()).then_some(BomComponent { bom_ref, purl })
}

fn collect_json(list: Option<&Value>, out: &mut Vec<BomComponent>, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    for c in list.and_then(Value::as_array).into_iter().flatten() {
        if let Some(bc) = json_component(c).filter(|b| !b.purl.is_empty()) {
            out.push(bc);
        }
        collect_json(c.get("components"), out, depth + 1);
    }
}

fn attr(e: &quick_xml::events::BytesStart<'_>, name: &str) -> Option<String> {
    e.attributes().flatten().find_map(|a| {
        (a.key.local_name().as_ref() == name)
            .then(|| {
                a.normalized_value(quick_xml::XmlVersion::Explicit1_0)
                    .ok()
                    .map(|v| v.into_owned())
            })
            .flatten()
    })
}

fn local(e: &quick_xml::events::BytesStart<'_>) -> String {
    e.local_name().as_ref().to_string()
}

/// A CycloneDX XML document; `None` unless it parses and its root element is
/// `bom`.
pub fn parse_xml(body: &[u8]) -> Option<Bom> {
    use quick_xml::events::Event;
    let text_body = std::str::from_utf8(body).ok()?;
    let mut reader = quick_xml::Reader::from_str(text_body);
    let mut bom = Bom::default();
    let mut stack: Vec<String> = Vec::new();
    // Open `<component>` elements: (bom-ref, purl, under metadata).
    let mut open: Vec<(Option<String>, String, bool)> = Vec::new();
    let mut text = String::new();
    let mut seen_root = false;
    let mut dep: Option<(String, Vec<String>)> = None;
    let (mut root_name, mut root_version) = (None::<String>, None::<String>);
    loop {
        let event = reader.read_event().ok()?;
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Eof => break,
            Event::Start(e) | Event::Empty(e)
                if matches!(local(&e).as_str(), "dependency" | "component") =>
            {
                let name = local(&e);
                let parent = stack.last().map(String::as_str);
                if name == "component" {
                    let meta = parent == Some("metadata");
                    if !empty {
                        open.push((attr(&e, "bom-ref"), String::new(), meta));
                        stack.push(name);
                    }
                } else {
                    let r = attr(&e, "ref").unwrap_or_default();
                    match parent {
                        Some("dependencies") => {
                            if let Some(d) = dep.take() {
                                bom.dependencies.push(d);
                            }
                            if empty {
                                bom.dependencies.push((r, Vec::new()));
                            } else {
                                dep = Some((r, Vec::new()));
                            }
                        }
                        Some("dependency") => {
                            if let Some(d) = dep.as_mut() {
                                d.1.push(r);
                            }
                        }
                        _ => {}
                    }
                    if !empty {
                        stack.push(name);
                    }
                }
                text.clear();
            }
            Event::Start(e) => {
                stack.push(local(&e));
                text.clear();
            }
            Event::Text(t) => text.push_str(&t),
            Event::CData(c) => text.push_str(&c),
            Event::GeneralRef(e) => {
                if let Ok(Some(c)) = e.resolve_char_ref() {
                    text.push(c);
                } else {
                    let name: &str = &e;
                    text.push_str(match name {
                        "amp" => "&",
                        "lt" => "<",
                        "gt" => ">",
                        "quot" => "\"",
                        "apos" => "'",
                        _ => "",
                    });
                }
            }
            Event::End(_) => {
                let name = stack.pop().unwrap_or_default();
                match name.as_str() {
                    "purl" if stack.last().map(String::as_str) == Some("component") => {
                        if let Some(c) = open.last_mut() {
                            c.1 = text.trim().to_string();
                        }
                    }
                    "name" | "version"
                        if stack.last().map(String::as_str) == Some("component")
                            && open.len() == 1
                            && open[0].2
                            && !seen_root =>
                    {
                        let v = Some(text.trim().to_string());
                        if name == "name" {
                            root_name = v;
                        } else {
                            root_version = v;
                        }
                    }
                    "component" => {
                        if let Some((bom_ref, purl, meta)) = open.pop() {
                            let c = BomComponent { bom_ref, purl };
                            if meta && !seen_root {
                                seen_root = true;
                                if !c.purl.is_empty() || c.bom_ref.is_some() {
                                    bom.root = Some(c);
                                }
                            } else if !meta && !c.purl.is_empty() {
                                bom.components.push(c);
                            }
                        }
                    }
                    "dependency" if stack.last().map(String::as_str) == Some("dependencies") => {
                        if let Some(d) = dep.take() {
                            bom.dependencies.push(d);
                        }
                    }
                    _ => {}
                }
                text.clear();
            }
            _ => {}
        }
    }
    bom.label = label_of(root_name.as_deref(), root_version.as_deref());
    (stack.is_empty()
        && (!bom.components.is_empty() || bom.root.is_some() || text_body.contains("<bom")))
    .then_some(bom)
}

/// An SPDX 2.x JSON document; `None` unless `spdxVersion` names SPDX 2.
/// The described package is the root, the other packages with a purl are
/// the components, and `DEPENDS_ON` (`DEPENDENCY_OF` reversed) the edges.
pub fn parse_spdx(body: &[u8]) -> Option<Bom> {
    let doc: Value = serde_json::from_slice(body).ok()?;
    if !doc
        .get("spdxVersion")
        .and_then(Value::as_str)
        .is_some_and(|v| v.starts_with("SPDX-2"))
    {
        return None;
    }
    let packages: Vec<&Value> = doc
        .get("packages")
        .and_then(Value::as_array)
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    let relationships: Vec<(&str, &str, &str)> = doc
        .get("relationships")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some((
                r.get("spdxElementId")?.as_str()?,
                r.get("relationshipType")?.as_str()?,
                r.get("relatedSpdxElement")?.as_str()?,
            ))
        })
        .collect();
    let doc_id = doc
        .get("SPDXID")
        .and_then(Value::as_str)
        .unwrap_or("SPDXRef-DOCUMENT");
    let root_id: Option<String> = relationships
        .iter()
        .find(|(a, t, _)| *a == doc_id && *t == "DESCRIBES")
        .map(|(_, _, b)| b.to_string())
        .or_else(|| {
            doc.get("documentDescribes")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(Value::as_str)
                .map(str::to_string)
        });
    let purl_of = |p: &Value| -> String {
        p.get("externalRefs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|r| r.get("referenceType").and_then(Value::as_str) == Some("purl"))
            .and_then(|r| r.get("referenceLocator"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let mut bom = Bom::default();
    for p in packages {
        let Some(id) = p.get("SPDXID").and_then(Value::as_str) else {
            continue;
        };
        let c = BomComponent {
            bom_ref: Some(id.to_string()),
            purl: purl_of(p),
        };
        if root_id.as_deref() == Some(id) {
            bom.label = label_of(
                p.get("name").and_then(Value::as_str),
                p.get("versionInfo").and_then(Value::as_str),
            );
            bom.root = Some(c);
        } else if !c.purl.is_empty() {
            bom.components.push(c);
        }
    }
    let mut edges: Vec<(String, Vec<String>)> = Vec::new();
    for (a, t, b) in relationships {
        let (from, to) = match t {
            "DEPENDS_ON" => (a, b),
            "DEPENDENCY_OF" => (b, a),
            _ => continue,
        };
        match edges.iter_mut().find(|(r, _)| r == from) {
            Some((_, on)) => on.push(to.to_string()),
            None => edges.push((from.to_string(), vec![to.to_string()])),
        }
    }
    bom.dependencies = edges;
    Some(bom)
}

/// The Xray component id of a purl (`pkg:npm/lodash@4.17.15` →
/// `npm://lodash:4.17.15`).
pub fn component_id(purl: &str) -> Option<String> {
    component_from_purl(purl).map(|c| c.scheme)
}

/// The graph-scan request of `bom`: its root (the metadata component's id,
/// else `sbom://<file_name>`) with the components nested along
/// `dependencies`. Components no edge reaches hang off the root, so every
/// component with a usable purl is scanned.
pub fn tree(bom: &Bom, file_name: &str) -> Value {
    let ids: HashMap<String, String> = bom
        .components
        .iter()
        .filter_map(|c| component_id(&c.purl).map(|id| (c.key(), id)))
        .collect();
    let edges: HashMap<&str, &[String]> = bom
        .dependencies
        .iter()
        .map(|(r, on)| (r.as_str(), on.as_slice()))
        .collect();
    let root_key = bom.root.as_ref().map(BomComponent::key);
    let root_id = bom
        .root
        .as_ref()
        .and_then(|r| component_id(&r.purl))
        .unwrap_or_else(|| format!("sbom://{}", file_name.trim()));

    // Top level: the root's direct dependencies, then everything no
    // component depends on, then anything still unreached.
    let children: HashSet<&str> = bom
        .dependencies
        .iter()
        .filter(|(r, _)| Some(r) != root_key.as_ref())
        .flat_map(|(_, on)| on.iter().map(String::as_str))
        .collect();
    let mut top: Vec<String> = root_key
        .as_deref()
        .and_then(|k| edges.get(k))
        .map(|on| on.to_vec())
        .unwrap_or_default();
    for c in &bom.components {
        let k = c.key();
        if !children.contains(k.as_str()) && !top.contains(&k) {
            top.push(k);
        }
    }
    let mut budget = MAX_NODES;
    let mut reached: HashSet<String> = HashSet::new();
    let mut stack: Vec<String> = Vec::new();
    let mut nodes = build(&top, &ids, &edges, &mut stack, &mut reached, &mut budget);
    for c in &bom.components {
        let k = c.key();
        if !reached.contains(&k) {
            nodes.extend(build(
                std::slice::from_ref(&k),
                &ids,
                &edges,
                &mut stack,
                &mut reached,
                &mut budget,
            ));
        }
    }
    json!({ "component_id": root_id, "nodes": nodes })
}

fn build(
    refs: &[String],
    ids: &HashMap<String, String>,
    edges: &HashMap<&str, &[String]>,
    stack: &mut Vec<String>,
    reached: &mut HashSet<String>,
    budget: &mut usize,
) -> Vec<Value> {
    let mut out = Vec::new();
    if stack.len() >= MAX_DEPTH {
        return out;
    }
    for r in refs {
        if *budget == 0 || stack.contains(r) {
            continue;
        }
        let Some(id) = ids.get(r) else { continue };
        *budget -= 1;
        reached.insert(r.clone());
        stack.push(r.clone());
        let kids = edges.get(r.as_str()).copied().unwrap_or_default();
        let nodes = build(kids, ids, edges, stack, reached, budget);
        stack.pop();
        out.push(if nodes.is_empty() {
            json!({ "component_id": id })
        } else {
            json!({ "component_id": id, "nodes": nodes })
        });
    }
    out
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &Value) -> Vec<String> {
        let mut out = Vec::new();
        fn go(v: &Value, out: &mut Vec<String>) {
            for n in v
                .get("nodes")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                out.push(n["component_id"].as_str().unwrap().to_string());
                go(n, out);
            }
        }
        go(v, &mut out);
        out
    }

    #[test]
    fn the_test_document_becomes_one_npm_node() {
        let body = br#"{"bomFormat":"CycloneDX","specVersion":"1.5","version":1,
            "metadata":{"component":{"type":"application","name":"epapp","version":"1.0"}},
            "components":[{"type":"library","name":"lodash","version":"4.17.15",
            "purl":"pkg:npm/lodash@4.17.15"}]}"#;
        let bom = parse_json(body).unwrap();
        assert_eq!(bom.root, None);
        let t = tree(&bom, "in.cdx.json");
        assert_eq!(t["component_id"], "sbom://in.cdx.json");
        assert_eq!(ids(&t), ["npm://lodash:4.17.15"]);
    }

    #[test]
    fn dependencies_nest_and_cycles_stop() {
        let body = br#"{"bomFormat":"CycloneDX",
            "metadata":{"component":{"bom-ref":"app","purl":"pkg:npm/app@1.0.0"}},
            "components":[
              {"bom-ref":"a","purl":"pkg:npm/express@4.0.0"},
              {"bom-ref":"b","purl":"pkg:maven/org.x/y@2"},
              {"bom-ref":"c","purl":"pkg:pypi/urllib3@1.24.1",
               "components":[{"bom-ref":"d","purl":"pkg:npm/%40s/x@3"}]},
              {"bom-ref":"n","name":"no purl"}],
            "dependencies":[{"ref":"app","dependsOn":["a"]},
              {"ref":"a","dependsOn":["b"]},{"ref":"b","dependsOn":["a"]}]}"#;
        let bom = parse_json(body).unwrap();
        assert_eq!(bom.components.len(), 4);
        let t = tree(&bom, "f");
        assert_eq!(t["component_id"], "npm://app:1.0.0");
        assert_eq!(t["nodes"][0]["component_id"], "npm://express:4.0.0");
        assert_eq!(t["nodes"][0]["nodes"][0]["component_id"], "gav://org.x:y:2");
        assert!(t["nodes"][0]["nodes"][0].get("nodes").is_none());
        assert_eq!(
            ids(&t),
            [
                "npm://express:4.0.0",
                "gav://org.x:y:2",
                "pypi://urllib3:1.24.1",
                "npm://@s/x:3"
            ]
        );
    }

    #[test]
    fn non_cyclonedx_json_is_refused() {
        assert!(parse_json(b"{}").is_none());
        assert!(parse_json(b"[]").is_none());
        assert!(parse_json(b"nope").is_none());
    }

    #[test]
    fn xml_documents_parse_like_json() {
        let body = br#"<?xml version="1.0"?>
<bom xmlns="http://cyclonedx.org/schema/bom/1.5" version="1">
  <metadata><component type="application" bom-ref="app"><name>epapp</name>
    <purl>pkg:npm/app@1.0.0</purl></component></metadata>
  <components>
    <component type="library" bom-ref="l"><name>lodash</name><version>4.17.15</version>
      <purl>pkg:npm/lodash@4.17.15?a=1&amp;b=2</purl></component>
    <component type="library" bom-ref="m"><purl>pkg:maven/g/a@1</purl></component>
    <component type="library"><name>bare</name></component>
  </components>
  <dependencies>
    <dependency ref="app"><dependency ref="m"/></dependency>
    <dependency ref="m"><dependency ref="l"/></dependency>
    <dependency ref="l"/>
  </dependencies>
</bom>"#;
        let bom = parse_xml(body).unwrap();
        assert_eq!(
            bom.root,
            Some(BomComponent {
                bom_ref: Some("app".into()),
                purl: "pkg:npm/app@1.0.0".into()
            })
        );
        assert_eq!(bom.components.len(), 2);
        assert_eq!(bom.components[0].purl, "pkg:npm/lodash@4.17.15?a=1&b=2");
        assert_eq!(
            bom.dependencies,
            vec![
                ("app".to_string(), vec!["m".to_string()]),
                ("m".to_string(), vec!["l".to_string()]),
                ("l".to_string(), vec![]),
            ]
        );
        let t = tree(&bom, "x.xml");
        assert_eq!(t["nodes"][0]["component_id"], "gav://g:a:1");
        assert_eq!(
            t["nodes"][0]["nodes"][0]["component_id"],
            "npm://lodash:4.17.15"
        );
        assert_eq!(t["nodes"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn broken_xml_is_refused() {
        assert!(parse_xml(b"<bom><components>").is_none());
        assert!(parse_xml(b"not xml").is_none());
        assert!(parse_xml(&[0xff, 0xfe]).is_none());
    }
}

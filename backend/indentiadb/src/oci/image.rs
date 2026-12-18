use super::*;
use tokio::io::AsyncReadExt;
pub(super) const MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
pub(super) const INDEX: &str = "application/vnd.oci.image.index.v1+json";
const CONFIG: &str = "application/vnd.oci.image.config.v1+json";
pub(super) fn hash(d: &str) -> Result<&str> {
    d.strip_prefix("sha256:")
        .filter(|h| crate::db::digest(h))
        .ok_or(BAD)
}
pub(super) async fn bytes(db: &Db, d: &str, size: u64) -> Result<Vec<u8>> {
    require(size <= 4 * 1024 * 1024, LIMIT)?;
    let mut file = files::checked_file(db, hash(d)?, size).await?;
    let mut data = Vec::new();
    file.read_to_end(&mut data).await.map_err(unavailable)?;
    Ok(data)
}
pub(super) async fn store(db: &Db, buf: &[u8]) -> Result<String> {
    use tokio::{fs, io::AsyncWriteExt};
    let h = sha(buf);
    let path = files::blob(db, &h)?;
    fs::create_dir_all(path.parent().ok_or(BAD)?)
        .await
        .map_err(unavailable)?;
    let temp = tempfile::NamedTempFile::new_in(&db.root).map_err(unavailable)?;
    let mut out = fs::File::from_std(temp.reopen().map_err(unavailable)?);
    out.write_all(buf).await.map_err(unavailable)?;
    out.flush().await.map_err(unavailable)?;
    out.sync_all().await.map_err(unavailable)?;
    if let Err(e) = temp.persist_noclobber(path) {
        require(
            e.error.kind() == std::io::ErrorKind::AlreadyExists,
            Code::SERVICE_UNAVAILABLE,
        )?;
        files::checked_file(db, &h, buf.len() as u64).await?;
    }
    Ok(format!("sha256:{h}"))
}
fn descriptor(v: &Value) -> Result<(&str, u64)> {
    let d = v["digest"].as_str().ok_or(BAD)?;
    hash(d)?;
    Ok((d, v["size"].as_u64().ok_or(BAD)?))
}
pub(super) async fn publish(
    db: &Db,
    r: &mut Repo,
    u: &Identity,
    reference: &str,
    buf: &[u8],
    kind: &str,
) -> Result<String> {
    let d = format!("sha256:{}", sha(buf));
    let tagged = reference != d;
    require(!tagged || valid_tag(reference), BAD)?;
    let doc: Value = serde_json::from_slice(buf).map_err(|_| BAD)?;
    require(doc["schemaVersion"] == 2, BAD)?;
    let media = doc["mediaType"].as_str().unwrap_or(kind);
    let mut img = Image {
        size: buf.len() as u64,
        created: now(),
        media_type: media.into(),
        bytes: 0,
        platform: String::new(),
        labels: Map::new(),
        children: vec![],
        layers: vec![],
        subject: None,
        artifact_type: doc["artifactType"].as_str().map(String::from),
    };
    match media {
        INDEX | "application/vnd.docker.distribution.manifest.list.v2+json" => {
            let mut platforms = Set::new();
            for entry in doc["manifests"].as_array().ok_or(BAD)? {
                let (child, size) = descriptor(entry)?;
                let item = r.images.get(child).ok_or(MISSING)?;
                require(size == item.size, BAD)?;
                img.bytes = img.bytes.checked_add(item.bytes).ok_or(LIMIT)?;
                platforms.insert(item.platform.as_str());
                img.children.push(child.into());
            }
            img.platform = platforms.into_iter().collect::<Vec<_>>().join(", ");
        }
        MANIFEST | "application/vnd.docker.distribution.manifest.v2+json" => {
            for entry in std::iter::once(&doc["config"]).chain(doc["layers"].as_array().ok_or(BAD)?)
            {
                let (key, size) = descriptor(entry)?;
                require(r.blobs.get(key) == Some(&size), MISSING)?;
                img.layers.push(key.into());
                img.bytes += size;
            }
            if matches!(
                doc["config"]["mediaType"].as_str(),
                Some(CONFIG | "application/vnd.docker.container.image.v1+json")
            ) {
                let (key, size) = descriptor(&doc["config"])?;
                let data = bytes(db, key, size).await?;
                let cfg: Value = serde_json::from_slice(&data).map_err(|_| BAD)?;
                img.platform = format!(
                    "{}/{}",
                    cfg["os"].as_str().unwrap_or("?"),
                    cfg["architecture"].as_str().unwrap_or("?")
                );
                if let Some(labels) = cfg["config"]["Labels"].as_object() {
                    for (k, v) in labels {
                        if let Some(value) = v.as_str() {
                            img.labels.insert(k.clone(), value.to_owned());
                        }
                    }
                }
            }
        }
        _ => return Err(Code::UNSUPPORTED_MEDIA_TYPE),
    }
    if !doc["subject"].is_null() {
        let (subject, size) = descriptor(&doc["subject"])?;
        require(
            r.images.get(subject).is_some_and(|i| i.size == size),
            MISSING,
        )?;
        img.subject = Some(subject.into());
    }
    require(
        img.platform.len() <= 1024 && json!(img.labels).to_string().len() <= 65536,
        LIMIT,
    )?;
    store(db, buf).await?;
    r.images.entry(d.clone()).or_insert(img);
    if tagged {
        r.change(u, reference, Some(&d), "push")?;
        r.prune(u)?;
    }
    Ok(d)
}

type Bundle = (Map<String, Image>, Map<String, u64>);
pub(super) fn closure(r: &Repo, digest: &str) -> Result<Bundle> {
    let mut images = Map::new();
    let mut blobs = Map::new();
    let mut todo = vec![digest];
    while let Some(d) = todo.pop() {
        if images.contains_key(d) {
            continue;
        }
        let image = r.images.get(d).ok_or(MISSING)?;
        for key in &image.layers {
            blobs.insert(key.clone(), *r.blobs.get(key).ok_or(MISSING)?);
        }
        todo.extend(image.children.iter().map(String::as_str));
        if let Some(subject) = image.subject.as_deref() {
            todo.push(subject)
        }
        images.insert(d.to_owned(), image.clone());
    }
    Ok((images, blobs))
}

// A scratch build turns a reviewed file into a deterministic OCI layer.
// No commands from a user, an image or an uploaded Dockerfile execute here.
pub(super) async fn build(db: &Db, r: &mut Repo, u: &Identity, c: &Command) -> Result<Value> {
    require(
        files::valid_repo(&c.source)
            && files::valid_path(&c.path)
            && matches!(c.arch.as_str(), "arm64" | "amd64"),
        BAD,
    )?;
    let start = now();
    let mut log = vec![format!("Source {}/{}", c.source, c.path)];
    let result=async {
        let (_,row)=files::resolve(db,&c.source,&c.path).await?;
        require(files::visible(&row),DENY)?;
        let size=row["size"].as_u64().ok_or(MISSING)?;
        require(size<=32*1024*1024,LIMIT)?;
        let h=row["sha256"].as_str().ok_or(MISSING)?;
        let input=files::checked_file(db,h,size).await?.into_std().await;
        log.push(format!("Verified sha256:{h}"));
        let target=format!("app/{}",c.path.rsplit('/').next().ok_or(BAD)?);
        let mode=if c.executable {0o755}else{0o644};
        let name=target.clone();
        let layer=tokio::task::spawn_blocking(move||{
            let mut header=tar::Header::new_gnu();
            header.set_size(size);header.set_mode(mode);header.set_mtime(0);header.set_cksum();
            let mut archive=tar::Builder::new(Vec::new());
            archive.append_data(&mut header,name,input)?;
            archive.into_inner()
        }).await.map_err(unavailable)?.map_err(unavailable)?;
        let blob=store(db,&layer).await?;
        let mut cfg=json!({"Labels":{"org.opencontainers.image.title":target,"io.arsenal.source.sha256":h}});
        if c.executable{cfg["Entrypoint"]=json!([format!("/{target}")])}
        let config=json!({"architecture":c.arch,"os":"linux","config":cfg,"rootfs":{"type":"layers","diff_ids":[blob]},"history":[{"created_by":"Arsenal COPY"}]}).to_string();
        let key=store(db,config.as_bytes()).await?;
        let manifest=json!({"schemaVersion":2,"mediaType":MANIFEST,"config":{"mediaType":CONFIG,"digest":key,"size":config.len()},"layers":[{"mediaType":"application/vnd.oci.image.layer.v1.tar","digest":blob,"size":layer.len()}]}).to_string();
        log.push(format!("COPY /{target} · {} bytes",layer.len()));
        r.blobs.insert(key,config.len() as u64);r.blobs.insert(blob,layer.len() as u64);
        publish(db,r,u,&c.tag,manifest.as_bytes(),MANIFEST).await
    }.await;
    let (status, digest) = match result {
        Ok(d) => {
            log.push(format!("Published {} · {d}", c.tag));
            ("completed", Some(d))
        }
        Err(DENY | MISSING) => {
            log.push("Only released or clean source files can be packaged.".into());
            ("failed", None)
        }
        Err(LIMIT) => {
            log.push("Source exceeds the 32 MiB build limit.".into());
            ("failed", None)
        }
        Err(e) => return Err(e),
    };
    Ok(
        json!({"id":Uuid::new_v4(),"source":c.source,"path":c.path,"tag":c.tag,"arch":c.arch,"executable":c.executable,"actor":u.name,"started":start,"finished":now(),"status":status,"digest":digest,"log":log}),
    )
}

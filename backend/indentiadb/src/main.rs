use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("serve") => {
            arsenal_indentiadb::serve(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await
        }
        Some("help") | Some("--help") | Some("-h") => {
            print_help();
            Ok(())
        }
        Some("import") => cmd_import(&args[1..]).await,
        Some(other) => {
            eprintln!("Unknown command: {other}\n");
            print_help();
            std::process::exit(2);
        }
    }
}

fn print_help() {
    eprintln!(
        r#"arsenal-indentiadb - standalone Arsenal Hub server and import CLI

USAGE:
    arsenal-indentiadb [serve]
    arsenal-indentiadb import s3 [OPTIONS]
    arsenal-indentiadb import hf [OPTIONS]

The import commands talk to a running arsenal-indentiadb server over HTTP.
Set ARSENAL_URL (default http://127.0.0.1:8080) and ARSENAL_TOKEN (login:key).

IMPORT S3 (Ceph RGW / S3-compatible):
    arsenal-indentiadb import s3 \
      --s3-url s3://deepseek-v41-flash-uncensored-archives/OpenUncensored/DeepSeek-V4.1-Flash-1214-Uncensored/fd9ada7b1790658c30f1b930e5bcff3ca2d0a409/ \
      --endpoint http://10.10.0.7:7480 \
      --region us-east-1 \
      --repo acme/deepseek-v4.1-flash-1214 \
      --access-key "$AWS_ACCESS_KEY_ID" --secret-key "$AWS_SECRET_ACCESS_KEY"

    Options:
      --s3-url URL            s3://bucket/prefix (bucket/prefix can also be given separately)
      --endpoint URL          S3 endpoint (or env S3_ENDPOINT / AWS_ENDPOINT_URL)
      --bucket NAME           Bucket name (alternative to --s3-url)
      --prefix PREFIX         Object prefix inside the bucket
      --region REGION         Signing region (default us-east-1 / AWS_REGION)
      --access-key ID         Access key id (default env AWS_ACCESS_KEY_ID)
      --secret-key SECRET     Secret access key (default env AWS_SECRET_ACCESS_KEY)
      --repo NS/NAME          Destination repository (default: derived from prefix)
      --namespace NS          Destination namespace (alternative to --repo)
      --name NAME             Destination repository name (alternative to --repo)
      --type model|dataset    Repository type (default model)
      --visibility public|internal|private
      --description TEXT --license SPDX --task TAG --library NAME
      --tags a,b,c            Comma-separated tags

IMPORT HUGGING FACE (Hugging Face Viewer / direct download):
    arsenal-indentiadb import hf \
      --url https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1214 \
      --repo acme/deepseek-v4.1-flash-1214

    Options:
      --url URL               Hugging Face model/dataset URL or bare ns/name
      --revision REV          Revision (default from URL or main)
      --hf-token TOKEN        Token for private/gated repos (default env HF_TOKEN)
      --repo NS/NAME          Destination repository (default: upstream ns/name)
      --namespace NS --name NAME
      --type model|dataset    Override repository type (auto-detected from URL)
      --visibility public|internal|private
      --description TEXT --license SPDX --task TAG --library NAME
      --tags a,b,c

GLOBAL OPTIONS:
      --api-url URL           Server URL (default env ARSENAL_URL or http://127.0.0.1:8080)
      --token LOGIN:KEY       API token (default env ARSENAL_TOKEN)
      --no-wait               Start the job and exit without waiting
      --json                  Print the final job as JSON (progress goes to stderr)
"#
    );
}

struct Flags {
    values: BTreeMap<String, String>,
    switches: BTreeMap<String, bool>,
    positionals: Vec<String>,
}

impl Flags {
    fn parse(args: &[String]) -> Result<Self> {
        let mut values = BTreeMap::new();
        let mut switches = BTreeMap::new();
        let mut positionals = Vec::new();
        let mut i = 0usize;
        while i < args.len() {
            let arg = &args[i];
            if let Some(rest) = arg.strip_prefix("--") {
                let (key, inline) = match rest.split_once('=') {
                    Some((k, v)) => (k.to_string(), Some(v.to_string())),
                    None => (rest.to_string(), None),
                };
                if matches!(key.as_str(), "json" | "no-wait" | "help") {
                    switches.insert(key, true);
                    i += 1;
                    continue;
                }
                let value = match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        args.get(i)
                            .cloned()
                            .with_context(|| format!("Missing value for --{key}"))?
                    }
                };
                values.insert(key, value);
                i += 1;
            } else {
                positionals.push(arg.clone());
                i += 1;
            }
        }
        Ok(Self {
            values,
            switches,
            positionals,
        })
    }
    fn has(&self, k: &str) -> bool {
        self.switches.get(k).copied().unwrap_or(false)
    }
    fn get(&self, k: &str) -> Option<&str> {
        self.values.get(k).map(String::as_str)
    }
    fn or_env(&self, k: &str, env: &str) -> Option<String> {
        self.get(k)
            .map(String::from)
            .or_else(|| std::env::var(env).ok().filter(|v| !v.is_empty()))
    }
}

async fn cmd_import(args: &[String]) -> Result<()> {
    let Some(kind) = args.first() else {
        print_help();
        bail!("import needs a source: s3 or hf");
    };
    let kind = kind.as_str();
    if !matches!(kind, "s3" | "hf" | "huggingface" | "hugging-face") {
        bail!("Unknown import source '{kind}' (expected s3 or hf)");
    }
    let flags = Flags::parse(&args[1..])?;
    if flags.has("help") {
        print_help();
        return Ok(());
    }
    let api_url = flags
        .or_env("api-url", "ARSENAL_URL")
        .unwrap_or_else(|| "http://127.0.0.1:8080".into())
        .trim_end_matches('/')
        .to_string();
    let token = flags
        .or_env("token", "ARSENAL_TOKEN")
        .context("Set ARSENAL_TOKEN or pass --token LOGIN:KEY")?;
    let json_output = flags.has("json");
    let wait = !flags.has("no-wait");

    let tags: Option<Vec<String>> = flags.get("tags").map(|s| {
        s.split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect()
    });
    let mut common = serde_json::Map::new();
    if let Some(repo) = flags.get("repo") {
        let (ns, name) = repo
            .split_once('/')
            .with_context(|| format!("--repo must be ns/name, got '{repo}'"))?;
        common.insert("namespace".into(), json!(ns));
        common.insert("name".into(), json!(name));
    }
    if let Some(ns) = flags.get("namespace") {
        common.insert("namespace".into(), json!(ns));
    }
    if let Some(name) = flags.get("name") {
        common.insert("name".into(), json!(name));
    }
    for (flag, field) in [
        ("type", "repo_type"),
        ("visibility", "visibility"),
        ("description", "description"),
        ("license", "license"),
        ("task", "task"),
        ("library", "library"),
    ] {
        if let Some(v) = flags.get(flag) {
            common.insert(field.into(), json!(v));
        }
    }
    if let Some(t) = tags {
        common.insert("tags".into(), json!(t));
    }

    let (path, mut payload) = if kind == "s3" {
        let mut body = common;
        if let Some(v) = flags.get("s3-url") {
            body.insert("s3_url".into(), json!(v));
        }
        if let Some(v) = flags.get("bucket") {
            body.insert("bucket".into(), json!(v));
            if let Some(p) = flags.get("prefix") {
                body.insert("prefix".into(), json!(p));
            }
        } else if let Some(p) = flags.get("prefix") {
            body.insert("prefix".into(), json!(p));
        }
        let endpoint = flags
            .or_env("endpoint", "S3_ENDPOINT")
            .or_else(|| {
                std::env::var("AWS_ENDPOINT_URL")
                    .ok()
                    .filter(|v| !v.is_empty())
            })
            .context("Specify --endpoint (for example http://10.10.0.7:7480) or set S3_ENDPOINT")?;
        body.insert("endpoint".into(), json!(endpoint));
        if let Some(v) = flags.get("region") {
            body.insert("region".into(), json!(v));
        }
        if let Some(v) = flags.or_env("access-key", "AWS_ACCESS_KEY_ID") {
            body.insert("access_key_id".into(), json!(v));
        }
        if let Some(v) = flags.or_env("secret-key", "AWS_SECRET_ACCESS_KEY") {
            body.insert("secret_access_key".into(), json!(v));
        }
        (format!("{api_url}/api/hub/imports/s3"), Value::Object(body))
    } else {
        let mut body = common;
        let url = flags
            .get("url")
            .map(String::from)
            .or_else(|| flags.positionals.first().cloned())
            .context("Specify --url https://huggingface.co/org/model or a repository id")?;
        body.insert("url".into(), json!(url));
        if let Some(v) = flags.get("revision") {
            body.insert("revision".into(), json!(v));
        }
        if let Some(v) = flags.or_env("hf-token", "HF_TOKEN") {
            body.insert("hf_token".into(), json!(v));
        }
        (format!("{api_url}/api/hub/imports/hf"), Value::Object(body))
    };
    if let Value::Object(map) = &mut payload {
        // `repo_type` is optional; drop empty strings.
        map.retain(|_, v| !v.as_str().is_some_and(|s| s.is_empty()));
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .context("HTTP client")?;
    let resp = client
        .post(&path)
        .bearer_auth(&token)
        .json(&payload)
        .send()
        .await
        .with_context(|| format!("POST {path} failed (is arsenal-indentiadb running?)"))?;
    let status = resp.status();
    let body_text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!(
            "Import request failed (HTTP {}): {}",
            status.as_u16(),
            error_message(&body_text)
        );
    }
    let job: Value = serde_json::from_str(&body_text).context("Invalid job response")?;
    let id = job["id"].as_str().unwrap_or_default().to_string();
    if !wait {
        if json_output {
            println!("{}", serde_json::to_string_pretty(&job)?);
        } else {
            println!("Import started: {id}");
        }
        return Ok(());
    }
    let mut last_line = String::new();
    loop {
        let resp = client
            .get(format!("{api_url}/api/hub/imports/{id}"))
            .bearer_auth(&token)
            .send()
            .await
            .context("poll import job")?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!(
                "Could not read import job (HTTP {}): {}",
                status.as_u16(),
                error_message(&text)
            );
        }
        let job: Value = serde_json::from_str(&text).context("Invalid job response")?;
        let state = job["state"].as_str().unwrap_or("unknown");
        if !json_output {
            let line = format_progress(&job);
            if line != last_line {
                eprintln!("{line}");
                last_line = line;
            }
        }
        match state {
            "completed" => {
                if json_output {
                    println!("{}", serde_json::to_string_pretty(&job)?);
                } else {
                    let result = &job["result"];
                    println!(
                        "Import completed: {}/{} ({}) commit {}",
                        job["namespace"].as_str().unwrap_or(""),
                        job["name"].as_str().unwrap_or(""),
                        job["repo_type"].as_str().unwrap_or(""),
                        result["commit"].as_str().unwrap_or("")
                    );
                    if let Some(url) = result["repo_url"].as_str() {
                        println!("Repository: {url}");
                    }
                }
                return Ok(());
            }
            "failed" => {
                bail!(
                    "Import {id} failed: {}",
                    job["error"].as_str().unwrap_or("unknown error")
                );
            }
            "cancelled" => {
                bail!("Import {id} was cancelled");
            }
            _ => {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
}

fn error_message(body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        if let Some(e) = v["error"].as_str() {
            return e.to_string();
        }
        if let Some(e) = v["errors"][0]["message"].as_str() {
            return e.to_string();
        }
    }
    if body.trim().is_empty() {
        "no response body".into()
    } else {
        body.chars().take(300).collect()
    }
}

fn fmt_bytes(n: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let mut v = n as f64 / 1024.0;
    let mut i = 0usize;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1} {}", UNITS[i])
}

fn format_progress(job: &Value) -> String {
    let id = job["id"].as_str().unwrap_or("");
    let state = job["state"].as_str().unwrap_or("?");
    let phase = job["phase"].as_str().unwrap_or("");
    let done = job["completed_files"].as_u64().unwrap_or(0);
    let total = job["total_files"].as_u64().unwrap_or(0);
    let bytes_done = job["bytes_done"].as_u64().unwrap_or(0);
    let bytes_total = job["bytes_total"].as_u64().unwrap_or(0);
    let current = job["current_path"].as_str().unwrap_or("");
    if total > 0 {
        let pct = if bytes_total > 0 {
            (bytes_done as f64 / bytes_total as f64 * 100.0).min(100.0)
        } else {
            (done as f64 / total as f64 * 100.0).min(100.0)
        };
        format!(
            "[{id}] {state}/{phase} {pct:.1}% · {done}/{total} files · {}/{} {}",
            fmt_bytes(bytes_done),
            fmt_bytes(bytes_total),
            current
        )
    } else {
        format!("[{id}] {state}/{phase}")
    }
}

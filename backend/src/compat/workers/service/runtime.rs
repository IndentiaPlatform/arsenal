//! The out-of-process Deno runner (PLAN-rest 5.1, maintainer decision
//! 2026-12-07).
//!
//! Every execution spawns one `deno run` of the embedded [`RUNNER`] script
//! with a locked-down permission set: network only towards the platform and
//! the hosts in `workers.allowed_hosts`, no read/write/run/env/ffi, no remote
//! or npm imports. The job travels as one JSON document on stdin; the result
//! is one marked JSON line on stdout. The limits of REQ-WORKERS-044:
//! - memory: `--max-old-space-size` (V8 aborts with "out of memory");
//! - CPU: `RLIMIT_CPU` on the child (`SIGXCPU`), seconds-granular so the
//!   limit is rounded up and gets the runtime's own start-up on top;
//! - wall clock: the child is killed after `maxExecutionDurationMillis`.
//!
//! At most [`max_concurrent`] Deno processes run at once (all triggers:
//! content hooks, `execute`, test-runs, schedules). A run that finds no slot
//! within [`SLOT_WAIT`] fails with [`RUNTIME_BUSY`] instead of forking.
//! `RLIMIT_AS` is not set: V8 reserves several GiB of virtual address space
//! up front (pointer-compression cage, code range), so an address-space cap
//! low enough to matter stops Deno from starting at all.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The runner script (TypeScript, run by Deno).
pub const RUNNER: &str = include_str!("../runner/runner.ts");

/// Marker in front of the runner's result line.
const RESULT_MARK: &str = "\u{0}ARSENAL-WORKER-RESULT\u{0}";

/// Default limits (REQ-WORKERS-044; DEEP-INV-ANS2-PLATFORM-010).
pub const MAX_CPU_MILLIS: u64 = 1000;
pub const MAX_MEMORY_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_DURATION_MILLIS: u64 = 5000;

/// Error codes of a run stopped by a limit.
pub const CPU_LIMIT: &str = "CPU_LIMIT";
pub const MEMORY_LIMIT: &str = "MEMORY_LIMIT";
pub const TIME_LIMIT: &str = "EXECUTION_TIME_LIMIT";
/// Error code of a run refused because every runtime slot is taken.
pub const RUNTIME_BUSY: &str = "RUNTIME_BUSY";

/// Default number of Deno processes that may run at once.
pub const DEFAULT_MAX_CONCURRENT: usize = 8;
/// How long a run waits for a free slot before it fails with [`RUNTIME_BUSY`].
pub const SLOT_WAIT: Duration = Duration::from_secs(2);

/// The concurrency cap: `WORKERS_MAX_CONCURRENT` (at least 1), else
/// [`DEFAULT_MAX_CONCURRENT`].
pub fn max_concurrent(env: Option<&str>) -> usize {
    env.and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(DEFAULT_MAX_CONCURRENT)
}

fn slots() -> &'static tokio::sync::Semaphore {
    static SLOTS: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
    SLOTS.get_or_init(|| {
        tokio::sync::Semaphore::new(max_concurrent(
            std::env::var("WORKERS_MAX_CONCURRENT").ok().as_deref(),
        ))
    })
}

/// The `executionLimits` object of a test-run answer.
pub fn execution_limits() -> Value {
    json!({
        "maxCpuTimeMillis": MAX_CPU_MILLIS,
        "maxMemoryUsageBytes": MAX_MEMORY_BYTES,
        "maxExecutionDurationMillis": MAX_DURATION_MILLIS,
    })
}

/// One execution request.
#[derive(Debug, Clone, Default)]
pub struct Job {
    pub code: String,
    pub data: Value,
    pub secrets: serde_json::Map<String, Value>,
    pub properties: serde_json::Map<String, Value>,
    pub state: Value,
    pub platform_url: String,
    pub platform_token: Option<String>,
    /// `host[:port]` entries the worker may reach besides the platform.
    pub allowed_hosts: Vec<String>,
}

/// Outcome of one execution.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub success: bool,
    /// The worker's return value on success, `{"message": ...}` on failure.
    pub data: Value,
    /// `context.state` after a successful run (unchanged on failure).
    pub state: Option<Value>,
    pub logs: Vec<String>,
    /// Limit error code when a limit stopped the run.
    pub error_code: Option<&'static str>,
    pub duration_ms: u64,
}

impl Outcome {
    fn failed(message: String, logs: Vec<String>, code: Option<&'static str>) -> Self {
        Self {
            success: false,
            data: json!({ "message": message }),
            state: None,
            logs,
            error_code: code,
            duration_ms: 0,
        }
    }

    /// `STATUS_SUCCESS` / `STATUS_FAIL`.
    pub fn status(&self) -> &'static str {
        if self.success {
            "STATUS_SUCCESS"
        } else {
            "STATUS_FAIL"
        }
    }
}

/// `sourceCode` as stored (`base64:<b64>` or plain) to plain code.
pub fn decode_source(code: &str) -> String {
    use base64::Engine as _;
    code.strip_prefix("base64:")
        .and_then(|b| {
            base64::engine::general_purpose::STANDARD
                .decode(b.trim())
                .ok()
        })
        .and_then(|b| String::from_utf8(b).ok())
        .unwrap_or_else(|| code.to_string())
}

/// The `deno` binary: `ARSENAL_DENO_BIN`, else `deno` on the PATH.
pub fn deno_bin() -> String {
    std::env::var("ARSENAL_DENO_BIN")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "deno".to_string())
}

fn work_dir() -> PathBuf {
    std::env::temp_dir().join("arsenal-workers")
}

/// Write the runner script once per process; its path.
fn runner_path() -> std::io::Result<PathBuf> {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    if let Some(p) = PATH.get() {
        return Ok(p.clone());
    }
    let dir = work_dir();
    std::fs::create_dir_all(&dir)?;
    let digest = {
        use sha2::Digest as _;
        hex::encode(&sha2::Sha256::digest(RUNNER.as_bytes())[..8])
    };
    let path = dir.join(format!("runner-{digest}.ts"));
    if !path.exists() {
        let tmp = dir.join(format!("runner-{digest}.{}.tmp", std::process::id()));
        std::fs::write(&tmp, RUNNER)?;
        std::fs::rename(&tmp, &path)?;
    }
    Ok(PATH.get_or_init(|| path).clone())
}

/// `host[:port]` of an absolute URL.
pub fn authority(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    Some(match parsed.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_string(),
    })
}

/// Whether an `allowed_hosts` entry names an address no worker may reach
/// whatever the operator wrote: link-local (cloud metadata at
/// 169.254.169.254, `fe80::/10`), unspecified, broadcast or multicast IP
/// literals, and the well-known metadata host names. Loopback and private
/// ranges stay allowed: the operator lists them on purpose (a webhook
/// receiver on the same host).
pub fn forbidden_host(entry: &str) -> bool {
    let host = match entry.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or(rest),
        None if entry.matches(':').count() > 1 => entry,
        None => entry.split(':').next().unwrap_or(entry),
    };
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if matches!(host.as_str(), "metadata.google.internal" | "metadata") {
        return true;
    }
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => {
            ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast()
        }
        Ok(std::net::IpAddr::V6(ip)) => {
            let mapped = ip.to_ipv4_mapped();
            (ip.segments()[0] & 0xffc0) == 0xfe80
                || ip.is_unspecified()
                || ip.is_multicast()
                || mapped.is_some_and(|v4| v4.is_link_local() || v4.is_unspecified())
        }
        Err(_) => false,
    }
}

/// The `--allow-net` list: the platform plus the allowed hosts, deduplicated,
/// without the [`forbidden_host`] entries.
pub fn allow_net(platform_url: &str, allowed: &[String]) -> Vec<String> {
    let mut hosts: Vec<String> = authority(platform_url).into_iter().collect();
    for h in allowed {
        let h = h.trim();
        if forbidden_host(h) {
            tracing::warn!(host = %h, "workers.allowed_hosts entry ignored: link-local or metadata address");
            continue;
        }
        if !h.is_empty() && !h.contains([',', ' ']) && !hosts.iter().any(|x| x == h) {
            hosts.push(h.to_string());
        }
    }
    hosts
}

/// The `deno run` arguments (without the binary).
pub fn deno_args(runner: &str, net: &[String]) -> Vec<String> {
    let mut args = vec![
        "run".to_string(),
        "--quiet".to_string(),
        "--no-prompt".to_string(),
        "--no-config".to_string(),
        "--no-lock".to_string(),
        "--no-remote".to_string(),
        "--no-npm".to_string(),
        format!(
            "--v8-flags=--max-old-space-size={}",
            MAX_MEMORY_BYTES / (1024 * 1024)
        ),
    ];
    if !net.is_empty() {
        args.push(format!("--allow-net={}", net.join(",")));
    }
    args.push(runner.to_string());
    args
}

/// Classify a run that produced no result line.
pub fn classify_crash(
    signal: Option<i32>,
    stderr: &str,
    timed_out: bool,
) -> (String, &'static str) {
    if timed_out {
        return (
            format!(
                "{TIME_LIMIT}: the worker exceeded the execution duration limit of {MAX_DURATION_MILLIS} ms"
            ),
            TIME_LIMIT,
        );
    }
    #[cfg(unix)]
    if signal == Some(libc::SIGXCPU) {
        return (
            format!("{CPU_LIMIT}: the worker exceeded the CPU time limit of {MAX_CPU_MILLIS} ms"),
            CPU_LIMIT,
        );
    }
    let _ = signal;
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("out of memory") || lower.contains("heap limit") {
        return (
            format!(
                "{MEMORY_LIMIT}: the worker exceeded the memory limit of {MAX_MEMORY_BYTES} bytes"
            ),
            MEMORY_LIMIT,
        );
    }
    if lower.contains("promise resolution is still pending") {
        return (
            "The worker returned a promise that never settles: every promise must be awaited"
                .to_string(),
            "EXECUTION_ERROR",
        );
    }
    let first = stderr
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("the worker runtime stopped without a result");
    (first.chars().take(500).collect(), "EXECUTION_ERROR")
}

/// Parse the runner's stdout into an outcome.
pub fn parse_result(stdout: &str) -> Option<Outcome> {
    let line = stdout
        .rsplit(RESULT_MARK)
        .next()
        .filter(|_| stdout.contains(RESULT_MARK))?;
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let logs = v["logs"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|l| l.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    Some(if v["ok"].as_bool() == Some(true) {
        Outcome {
            success: true,
            data: v["data"].clone(),
            state: Some(v["state"].clone()),
            logs,
            error_code: None,
            duration_ms: 0,
        }
    } else {
        Outcome::failed(
            v["error"].as_str().unwrap_or("worker failed").to_string(),
            logs,
            None,
        )
    })
}

/// Run `job` in a fresh Deno process, once a runtime slot is free.
pub async fn run(job: &Job) -> Outcome {
    let started = std::time::Instant::now();
    let Ok(Ok(_slot)) = tokio::time::timeout(SLOT_WAIT, slots().acquire()).await else {
        let mut out = Outcome::failed(
            "worker runtime busy: too many workers running".into(),
            vec![],
            Some(RUNTIME_BUSY),
        );
        out.duration_ms = started.elapsed().as_millis() as u64;
        return out;
    };
    let mut out = run_inner(job).await;
    out.duration_ms = started.elapsed().as_millis() as u64;
    out
}

async fn run_inner(job: &Job) -> Outcome {
    let runner = match runner_path() {
        Ok(p) => p,
        Err(e) => return Outcome::failed(format!("worker runtime unavailable: {e}"), vec![], None),
    };
    let net = allow_net(&job.platform_url, &job.allowed_hosts);
    let dir = work_dir();
    let mut cmd = tokio::process::Command::new(deno_bin());
    cmd.args(deno_args(&runner.to_string_lossy(), &net))
        .env_clear()
        .env("DENO_DIR", dir.join("deno-cache"))
        .env("HOME", &dir)
        .env("DENO_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        // The platform may sit behind a TLS proxy whose CA only the OS
        // trust store knows.
        .env("DENO_TLS_CA_STORE", "system,mozilla")
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Ok(path) = std::env::var("PATH") {
        cmd.env("PATH", path);
    }
    #[cfg(unix)]
    {
        // Runtime start-up plus the worker's own budget, rounded up to the
        // whole seconds RLIMIT_CPU counts in.
        let cpu_secs: libc::rlim_t = (MAX_CPU_MILLIS.div_ceil(1000) + 1) as libc::rlim_t;
        // SAFETY: the closure runs in the forked child before exec and only
        // calls setrlimit(2), which is async-signal-safe; it allocates
        // nothing and touches no lock.
        unsafe {
            cmd.pre_exec(move || {
                let limit = libc::rlimit {
                    rlim_cur: cpu_secs,
                    rlim_max: cpu_secs + 1,
                };
                if libc::setrlimit(libc::RLIMIT_CPU, &limit) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Outcome::failed(
                format!("worker runtime unavailable ({}): {e}", deno_bin()),
                vec![],
                None,
            )
        }
    };
    let code_b64 = {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(decode_source(&job.code))
    };
    let payload = json!({
        "codeBase64": code_b64,
        "data": job.data,
        "secrets": job.secrets,
        "properties": job.properties,
        "state": job.state,
        "platformUrl": job.platform_url,
        "platformToken": job.platform_token,
        "limits": execution_limits(),
    });
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(payload.to_string().as_bytes()).await;
        drop(stdin);
    }
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let read_out = async {
        let mut buf = Vec::new();
        if let Some(s) = stdout.as_mut() {
            let _ = s.take(8 * 1024 * 1024).read_to_end(&mut buf).await;
        }
        buf
    };
    let read_err = async {
        let mut buf = Vec::new();
        if let Some(s) = stderr.as_mut() {
            let _ = s.take(256 * 1024).read_to_end(&mut buf).await;
        }
        buf
    };
    let budget = Duration::from_millis(MAX_DURATION_MILLIS);
    let waited = tokio::time::timeout(budget, async {
        let (o, e) = tokio::join!(read_out, read_err);
        let status = child.wait().await;
        (o, e, status)
    })
    .await;
    let (o, e, status, timed_out) = match waited {
        Ok((o, e, s)) => (o, e, s.ok(), false),
        Err(_) => {
            let _ = child.kill().await;
            (Vec::new(), Vec::new(), None, true)
        }
    };
    let stdout = String::from_utf8_lossy(&o);
    if let Some(outcome) = parse_result(&stdout) {
        return outcome;
    }
    #[cfg(unix)]
    let signal = {
        use std::os::unix::process::ExitStatusExt as _;
        status.and_then(|s| s.signal())
    };
    #[cfg(not(unix))]
    let signal = {
        let _ = status;
        None
    };
    let (message, code) = classify_crash(signal, &String::from_utf8_lossy(&e), timed_out);
    Outcome::failed(message, vec![], Some(code))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_code_base64_prefix_is_decoded() {
        assert_eq!(decode_source("base64:YWJj"), "abc");
        assert_eq!(decode_source("plain"), "plain");
        assert_eq!(decode_source("base64:%%%"), "base64:%%%");
    }

    #[test]
    fn allow_net_names_the_platform_and_allowed_hosts_once() {
        let net = allow_net(
            "http://127.0.0.1:8880",
            &[
                "localhost:8443".into(),
                "127.0.0.1:8880".into(),
                "a,b".into(),
            ],
        );
        assert_eq!(net, vec!["127.0.0.1:8880", "localhost:8443"]);
        assert_eq!(
            authority("https://example.com/x"),
            Some("example.com".into())
        );
    }

    #[test]
    fn metadata_and_link_local_hosts_are_never_allowed() {
        for bad in [
            "169.254.169.254",
            "169.254.169.254:80",
            "[fe80::1]:80",
            "fe80::1",
            "0.0.0.0:80",
            "224.0.0.1",
            "metadata.google.internal",
            "Metadata.Google.Internal.",
            "[::ffff:169.254.169.254]:80",
        ] {
            assert!(forbidden_host(bad), "{bad}");
        }
        for ok in [
            "127.0.0.1:8880",
            "localhost:8443",
            "10.0.0.5",
            "example.com",
            "[::1]:80",
        ] {
            assert!(!forbidden_host(ok), "{ok}");
        }
        let net = allow_net(
            "http://127.0.0.1:8880",
            &["169.254.169.254".into(), "h:1".into()],
        );
        assert_eq!(net, vec!["127.0.0.1:8880", "h:1"]);
    }

    #[test]
    fn concurrency_cap_comes_from_the_environment() {
        assert_eq!(max_concurrent(None), DEFAULT_MAX_CONCURRENT);
        assert_eq!(max_concurrent(Some("3")), 3);
        assert_eq!(max_concurrent(Some("0")), DEFAULT_MAX_CONCURRENT);
        assert_eq!(max_concurrent(Some("x")), DEFAULT_MAX_CONCURRENT);
    }

    #[test]
    fn deno_args_lock_the_sandbox_down() {
        let args = deno_args("/r.ts", &["127.0.0.1:1".into()]);
        for f in [
            "--no-prompt",
            "--no-remote",
            "--no-npm",
            "--allow-net=127.0.0.1:1",
        ] {
            assert!(args.iter().any(|a| a == f), "{f}");
        }
        assert!(args
            .iter()
            .any(|a| a == "--v8-flags=--max-old-space-size=64"));
        assert!(!args.iter().any(|a| a.starts_with("--allow-read")
            || a.starts_with("--allow-env")
            || a.starts_with("--allow-run")
            || a == "-A"));
        assert_eq!(args.last().unwrap(), "/r.ts");
        assert!(!deno_args("/r.ts", &[])
            .iter()
            .any(|a| a.starts_with("--allow-net")));
    }

    #[test]
    fn crashes_are_classified_by_limit() {
        assert_eq!(classify_crash(None, "", true).1, TIME_LIMIT);
        #[cfg(unix)]
        assert_eq!(classify_crash(Some(libc::SIGXCPU), "", false).1, CPU_LIMIT);
        let (m, c) = classify_crash(
            Some(5),
            "# Fatal JavaScript out of memory: Ineffective mark-compacts near heap limit",
            false,
        );
        assert_eq!(c, MEMORY_LIMIT);
        assert!(m.starts_with("MEMORY_LIMIT"));
        assert_eq!(classify_crash(None, "\nboom\n", false).0, "boom");
    }

    #[test]
    fn the_result_line_is_parsed() {
        let ok = format!("noise{RESULT_MARK}{{\"ok\":true,\"data\":{{\"a\":1}},\"state\":{{\"k\":\"v\"}},\"logs\":[\"[log] x\"]}}\n");
        let o = parse_result(&ok).unwrap();
        assert!(o.success);
        assert_eq!(o.data, json!({"a":1}));
        assert_eq!(o.state, Some(json!({"k":"v"})));
        assert_eq!(o.logs, vec!["[log] x"]);
        assert_eq!(o.status(), "STATUS_SUCCESS");
        let bad = format!("{RESULT_MARK}{{\"ok\":false,\"error\":\"boom\",\"logs\":[]}}");
        let o = parse_result(&bad).unwrap();
        assert_eq!(o.data, json!({"message":"boom"}));
        assert_eq!(o.status(), "STATUS_FAIL");
        assert!(o.state.is_none());
        assert!(parse_result("no marker").is_none());
    }

    #[test]
    fn limits_are_the_documented_defaults() {
        let l = execution_limits();
        assert_eq!(l["maxCpuTimeMillis"], 1000);
        assert_eq!(l["maxMemoryUsageBytes"], 67108864);
        assert_eq!(l["maxExecutionDurationMillis"], 5000);
    }

    /// End-to-end through a real `deno` when one is installed. Without one
    /// the test skips, unless `AK_TESTS_REQUIRE_DENO=1` asks for proof that
    /// it ran (as `AK_TESTS_REQUIRE_DB` does for the database).
    #[tokio::test]
    async fn runs_typescript_in_the_sandbox_when_deno_is_installed() {
        if std::process::Command::new(deno_bin())
            .arg("--version")
            .output()
            .is_err()
        {
            assert!(
                std::env::var("AK_TESTS_REQUIRE_DENO").as_deref() != Ok("1"),
                "AK_TESTS_REQUIRE_DENO=1 but no `{}` binary",
                deno_bin()
            );
            return;
        }
        let job = Job {
            code: "export default async (c: any, d: any) => { console.log('hi', d.m); \
                   c.state.set('n', '1'); return { t: typeof setTimeout, m: d.m, s: c.secrets.get('k') }; };"
                .into(),
            data: json!({"m": "x"}),
            secrets: serde_json::from_value(json!({"k": "S"})).unwrap(),
            state: json!({}),
            ..Job::default()
        };
        let o = run(&job).await;
        assert!(o.success, "{o:?}");
        assert_eq!(o.data, json!({"t": "undefined", "m": "x", "s": "S"}));
        assert_eq!(o.state, Some(json!({"n": "1"})));
        assert_eq!(o.logs, vec!["[log] hi x"]);
    }
}

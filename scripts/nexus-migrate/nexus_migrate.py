#!/usr/bin/env python3
"""Migrate a Sonatype Nexus Repository 3 instance into Arsenal through Arsenal's Nexus API.

Arsenal serves the Nexus REST API (/service/rest) and content paths (/repository), so the
migration is the Nexus API talking to itself: read every setting from the source, write it
to the target, copy the hosted content, then replay real client paths against both.

Subcommands (run in this order; each is idempotent and safe to re-run):

  config   realms, anonymous access, SSRF protection, trust store, cleanup policies,
           custom roles, the admin password, the anonymous user's roles, routing rules,
           then every repository (non-groups first, groups after their members).
  content  the hosted repositories' content: raw/maven2 by path, npm/pypi/nuget via the
           components upload, docker/oci with skopeo (every tag), npm dist-tags after.
  verify   replay GET paths (one per line, e.g. extracted from the source's access log)
           anonymously against source and target and compare status and body.

Environment (never pass secrets as arguments):
  NX_URL, NX_USER, NX_PASS       source Nexus (an admin)
  AR_URL, AR_USER, AR_PASS       target Arsenal (an admin)
  NX_ADMIN_PASSWORD              optional: becomes the target admin's password, so clients
                                 that authenticate as `admin` keep working after cut-over
  UPSTREAM_AUTH_<REPO>           optional per proxy repository: the upstream secret
                                 (password for `username` auth, token for `bearerToken`);
                                 <REPO> upper-cased, non-alphanumerics as `_`
                                 (e.g. UPSTREAM_AUTH_DOCKER_HUB_PROXY)
  DOCKER_PORT_MAP                optional "5000:15000,8082:18082": connector ports to remap
  NX_INSECURE=1                  do not verify the source's TLS certificate
  DOCKER_SRC_TLS_VERIFY=false    skopeo: do not verify the source connector's TLS (default true)
  DOCKER_DST_TLS_VERIFY=false    skopeo: do not verify the target connector's TLS (default true)

Python 3.9+, standard library only; `content` needs skopeo for docker repositories.
"""
import argparse
import base64
import concurrent.futures as cf
import hashlib
import json
import os
import re
import ssl
import subprocess
import sys
import tempfile
import urllib.error
import urllib.parse
import urllib.request
import uuid

# --------------------------------------------------------------------------- http


class Endpoint:
    def __init__(self, url, user, password, insecure=False):
        self.url = url.rstrip("/")
        self.user, self.password = user, password
        self.auth = "Basic " + base64.b64encode(f"{user}:{password}".encode()).decode() if user else None
        self.ctx = None
        if insecure:
            self.ctx = ssl.create_default_context()
            self.ctx.check_hostname = False
            self.ctx.verify_mode = ssl.CERT_NONE

    def call(self, method, path, body=None, content_type="application/json", auth=True, raw=False, headers=None):
        if body is not None and not isinstance(body, (bytes, bytearray)):
            body = json.dumps(body).encode()
        h = {"Accept": "application/json", "User-Agent": "arsenal-nexus-migrate/1"}
        if body is not None:
            h["Content-Type"] = content_type
        if auth and self.auth:
            h["Authorization"] = self.auth
        h.update(headers or {})
        req = urllib.request.Request(self.url + path, data=body, method=method, headers=h)
        for attempt in _attempts():
            try:
                with urllib.request.urlopen(req, timeout=600, context=self.ctx) as r:
                    data = r.read()
                    return r.status, data if raw else _json(data)
            except urllib.error.HTTPError as e:
                data = e.read()
                return e.code, data if raw else _json(data)
            except (urllib.error.URLError, ConnectionError, TimeoutError) as e:
                attempt(e, f"{method} {self.url}{path}")

    def get(self, path, **kw):
        return self.call("GET", path, **kw)

    def download(self, url, dest):
        h = {"User-Agent": "arsenal-nexus-migrate/1"}
        if self.auth:
            h["Authorization"] = self.auth
        req = urllib.request.Request(url, headers=h)
        for attempt in _attempts():
            try:
                with urllib.request.urlopen(req, timeout=3600, context=self.ctx) as r, open(dest, "wb") as f:
                    while True:
                        chunk = r.read(1 << 20)
                        if not chunk:
                            break
                        f.write(chunk)
                return
            except urllib.error.HTTPError:
                raise
            except (urllib.error.URLError, ConnectionError, TimeoutError) as e:
                attempt(e, f"GET {url}")


def _attempts(tries=6):
    """Retry transient network failures (no route, reset, timeout) with backoff;
    an HTTP status is an answer and is never retried. Yields a callback that
    sleeps before the next try and re-raises after the last one."""
    import time
    for n in range(tries):
        def again(err, what, n=n):
            if n == tries - 1:
                raise err
            wait = min(60, 2 ** n)
            print(f"RETRY {what}: {err} (attempt {n + 1}/{tries}, next in {wait}s)", file=sys.stderr, flush=True)
            time.sleep(wait)
        yield again


def _json(data):
    try:
        return json.loads(data) if data else None
    except ValueError:
        return data.decode("utf-8", "replace")


def endpoints():
    try:
        nx = Endpoint(os.environ["NX_URL"], os.environ["NX_USER"], os.environ["NX_PASS"], os.environ.get("NX_INSECURE") == "1")
        ar = Endpoint(os.environ["AR_URL"], os.environ["AR_USER"], os.environ["AR_PASS"])
    except KeyError as e:
        sys.exit(f"missing environment variable {e}")
    return nx, ar


FAILURES = []


def report(what, code, body=None, ok=(200, 201, 204)):
    good = code in ok
    print(f"{'ok ' if good else 'ERR'} {code} {what}" + ("" if good else f" :: {str(body)[:300]}"), flush=True)
    if not good:
        FAILURES.append(what)
    return good


def paged(ep, path):
    """Every item of a Nexus paged list (`items` + `continuationToken`)."""
    token = None
    while True:
        sep = "&" if "?" in path else "?"
        code, page = ep.get(path + (f"{sep}continuationToken={urllib.parse.quote(token)}" if token else ""))
        if code != 200:
            raise RuntimeError(f"GET {path}: {code} {str(page)[:200]}")
        yield from page.get("items", [])
        token = page.get("continuationToken")
        if not token:
            return


# ------------------------------------------------------------------------- config

BUILTIN_ROLES = {"nx-admin", "nx-anonymous"}
# Read-only or derived fields of GET /v1/repositorySettings that the create API does not take.
DROP_FIELDS = ("url", "format", "type")


def upstream_secret(name):
    return os.environ.get("UPSTREAM_AUTH_" + re.sub(r"[^A-Za-z0-9]", "_", name).upper())


def port_map():
    out = {}
    for pair in filter(None, os.environ.get("DOCKER_PORT_MAP", "").split(",")):
        a, b = pair.split(":")
        out[int(a)] = int(b)
    return out


def migrate_config(nx, ar, args):
    # realms (the DockerToken realm decides docker's Bearer challenge and anonymous tokens)
    code, realms = nx.get("/service/rest/v1/security/realms/active")
    if code == 200:
        report("realms " + ",".join(realms), *ar.call("PUT", "/service/rest/v1/security/realms/active", realms)[:1], ok=(204, 200))
    for path in ("/service/rest/v1/security/ssrf-protection",):
        code, body = nx.get(path)
        if code == 200:
            c, b = ar.call("PUT", path, body)
            report(f"PUT {path}", c, b)
    # trust store (the internal CA a proxy of an internal host needs)
    code, have = ar.get("/service/rest/v1/security/ssl/truststore")
    have_ids = {c.get("id") for c in have} if code == 200 and isinstance(have, list) else set()
    code, certs = nx.get("/service/rest/v1/security/ssl/truststore")
    for cert in certs if code == 200 else []:
        if cert.get("id") in have_ids:
            print(f"ok  --- truststore {cert.get('subjectCommonName')} (present)")
            continue
        c, b = ar.call("POST", "/service/rest/v1/security/ssl/truststore", cert["pem"].encode())
        report(f"truststore {cert.get('subjectCommonName')}", c, b)
    # cleanup policies (internal API; referenced by repositories)
    code, policies = nx.get("/service/rest/internal/cleanup-policies")
    code_ar, existing = ar.get("/service/rest/internal/cleanup-policies")
    existing_names = {p["name"] for p in existing} if code_ar == 200 else set()
    for p in policies if code == 200 else []:
        body = {k: v for k, v in p.items() if k not in ("inUseCount", "repositories")}
        if p["name"] in existing_names:
            c, b = ar.call("PUT", f"/service/rest/internal/cleanup-policies/{urllib.parse.quote(p['name'])}", body)
        else:
            c, b = ar.call("POST", "/service/rest/internal/cleanup-policies", body)
        report(f"cleanup policy {p['name']}", c, b)
    # custom roles (built-ins exist already)
    code, roles = nx.get("/service/rest/v1/security/roles?source=default")
    for role in roles if code == 200 else []:
        if role["id"] in BUILTIN_ROLES:
            continue
        body = {k: role.get(k) for k in ("id", "name", "description", "privileges", "roles")}
        c, b = ar.call("POST", "/service/rest/v1/security/roles", body)
        if c == 400 and "already" in str(b).lower():
            c, b = ar.call("PUT", f"/service/rest/v1/security/roles/{urllib.parse.quote(role['id'])}", body)
        report(f"role {role['id']}", c, b)
    # local users: only report; Nexus does not export password hashes
    code, users = nx.get("/service/rest/v1/security/users?source=default")
    for u in users if code == 200 else []:
        if u["userId"] == "anonymous":
            if sorted(u.get("roles", [])) != ["nx-anonymous"]:
                c, b = ar.call("PUT", "/service/rest/v1/security/users/anonymous", u)
                report("anonymous user roles " + ",".join(u.get("roles", [])), c, b)
        elif u["userId"] != "admin":
            print(f"NOTE user {u['userId']} ({','.join(u.get('roles', []))}) exists on the source: "
                  "create it on Arsenal with a new password (Nexus does not export passwords)")
    if os.environ.get("NX_ADMIN_PASSWORD"):
        c, b = ar.call("PUT", "/service/rest/v1/security/users/admin/change-password",
                       os.environ["NX_ADMIN_PASSWORD"].encode(), content_type="text/plain")
        report("admin password = source admin password", c, b)
        if c == 204:
            ar.password = os.environ["NX_ADMIN_PASSWORD"]
            ar.auth = "Basic " + base64.b64encode(f"{ar.user}:{ar.password}".encode()).decode()
    # anonymous access last among the security settings: it names a user that now exists
    code, anon = nx.get("/service/rest/v1/security/anonymous")
    if code == 200:
        report(f"anonymous enabled={anon.get('enabled')} user={anon.get('userId')}",
               *ar.call("PUT", "/service/rest/v1/security/anonymous", anon))
    # routing rules
    code, rules = nx.get("/service/rest/v1/routing-rules")
    for rule in rules if code == 200 else []:
        report(f"routing rule {rule['name']}", *ar.call("POST", "/service/rest/v1/routing-rules", rule), ok=(200, 201, 204, 400))
    # repositories
    code, repos = nx.get("/service/rest/v1/repositorySettings")
    if code != 200:
        sys.exit(f"cannot read source repositories: {code}")
    code, present = ar.get("/service/rest/v1/repositories")
    present_names = {r["name"] for r in present} if code == 200 else set()
    ports = port_map()
    for r in sorted(repos, key=lambda r: (r["type"] == "group", r["name"])):
        if args.only and r["name"] not in args.only:
            continue
        body = {k: v for k, v in r.items() if k not in DROP_FIELDS}
        docker = body.get("docker") or {}
        for key in ("httpPort", "httpsPort"):
            if docker.get(key) in ports:
                docker[key] = ports[docker[key]]
        auth = (body.get("httpClient") or {}).get("authentication")
        if auth:
            secret = upstream_secret(r["name"])
            if not secret:
                print(f"WARN {r['name']}: upstream {auth.get('type')} auth, but UPSTREAM_AUTH_"
                      f"{re.sub(r'[^A-Za-z0-9]', '_', r['name']).upper()} is not set; created without its secret")
            elif auth.get("type") == "bearerToken":
                auth["bearerToken"] = secret
            else:
                auth["password"] = secret
        fmt = "maven" if r["format"] == "maven2" else r["format"]
        if r["name"] in present_names:
            c, b = ar.call("PUT", f"/service/rest/v1/repositories/{fmt}/{r['type']}/{urllib.parse.quote(r['name'])}", body)
            report(f"update {r['format']}/{r['type']} {r['name']}", c, b)
        else:
            c, b = ar.call("POST", f"/service/rest/v1/repositories/{fmt}/{r['type']}", body)
            report(f"create {r['format']}/{r['type']} {r['name']}", c, b)


# ------------------------------------------------------------------------ content

UPLOAD_FIELD = {"npm": "npm.asset", "pypi": "pypi.asset", "nuget": "nuget.asset"}


def multipart(field, filename, data):
    boundary = uuid.uuid4().hex
    head = (f"--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{filename}\"\r\n"
            "Content-Type: application/octet-stream\r\n\r\n").encode()
    return head + data + f"\r\n--{boundary}--\r\n".encode(), f"multipart/form-data; boundary={boundary}"


def ar_has(ar, repo, path):
    code, _ = ar.call("HEAD", f"/repository/{repo}/{urllib.parse.quote(path.lstrip('/'))}", raw=True)
    return code == 200


def copy_asset(nx, ar, repo, fmt, asset, tmp):
    try:
        return _copy_asset(nx, ar, repo, fmt, asset, tmp)
    except urllib.error.HTTPError as e:
        # The source cannot serve it (a lost blob answers 500 on Nexus too).
        return f"ERR source {e.code} on {asset['path']}"
    except OSError as e:
        return f"ERR {e}"


def _copy_asset(nx, ar, repo, fmt, asset, tmp):
    path = asset["path"].lstrip("/")
    if fmt in ("raw", "maven2"):
        if ar_has(ar, repo, path):
            return "skip"
        dest = os.path.join(tmp, hashlib.sha1(path.encode()).hexdigest())
        nx.download(asset["downloadUrl"], dest)
        try:
            with open(dest, "rb") as f:
                c, b = ar.call("PUT", f"/repository/{repo}/{urllib.parse.quote(path)}", f.read(),
                               content_type="application/octet-stream", raw=True)
        finally:
            os.unlink(dest)
        return "ok" if c in (200, 201, 204) else f"ERR {c} {b[:200]!r}"
    if fmt in UPLOAD_FIELD:
        if fmt == "npm" and not path.endswith(".tgz"):
            return "skip"  # the packument is generated from the tarballs
        if fmt == "pypi" and not re.search(r"\.(whl|tar\.gz|zip|tar\.bz2|egg)$", path):
            return "skip"
        if fmt == "nuget" and not path.endswith(".nupkg"):
            return "skip"
        dest = os.path.join(tmp, hashlib.sha1(path.encode()).hexdigest())
        nx.download(asset["downloadUrl"], dest)
        try:
            with open(dest, "rb") as f:
                body, ctype = multipart(UPLOAD_FIELD[fmt], os.path.basename(path), f.read())
        finally:
            os.unlink(dest)
        c, b = ar.call("POST", f"/service/rest/v1/components?repository={urllib.parse.quote(repo)}", body,
                       content_type=ctype, raw=True)
        if c in (200, 201, 204):
            return "ok"
        if c == 400 and re.search(rb"already|exists|redeploy", b or b"", re.I):
            return "skip"
        return f"ERR {c} {b[:200]!r}"
    return f"unsupported format {fmt}"


def copy_docker(nx, ar, repo, args):
    """skopeo copy of every tag, between the repositories' docker connectors.

    Nexus serves a docker repository's content only on its connector port, so the
    registries are named per repository: DOCKER_SRC_<REPO> and DOCKER_DST_<REPO>
    ("host:port"; an ssh tunnel to a connector the source does not publish works).
    Without them the repository is reported and skipped.
    """
    key = re.sub(r"[^A-Za-z0-9]", "_", repo).upper()
    src_reg, dst_reg = os.environ.get("DOCKER_SRC_" + key), os.environ.get("DOCKER_DST_" + key)
    images = {}
    for comp in paged(nx, f"/service/rest/v1/components?repository={urllib.parse.quote(repo)}"):
        images.setdefault(comp["name"], set()).add(comp["version"])
    total = sum(len(t) for t in images.values())
    if not (src_reg and dst_reg):
        print(f"NOTE {repo}: {total} image tags not copied; set DOCKER_SRC_{key} and DOCKER_DST_{key} "
              "to the source and target connector (host:port)")
        return
    # Credentials travel in a 0600 auth file, never on the command line (where
    # `ps` and process accounting would show them).
    fd, authfile = tempfile.mkstemp(prefix="nexus-migrate-auth-", suffix=".json")
    try:
        with os.fdopen(fd, "w") as f:
            json.dump(skopeo_auths(src_reg, nx.user, nx.password, dst_reg, ar.user, ar.password), f)
        for name, tags in sorted(images.items()):
            for tag in sorted(tags):
                cmd = skopeo_copy_cmd(authfile, src_reg, dst_reg, name, tag)
                if args.dry_run:
                    print(f"DRY {repo} {name}:{tag}")
                    continue
                p = subprocess.run(cmd, capture_output=True, text=True)
                report(f"docker {repo} {name}:{tag}", 200 if p.returncode == 0 else 500, p.stderr.strip()[-300:])
    finally:
        os.unlink(authfile)


def skopeo_auths(src_reg, src_user, src_pass, dst_reg, dst_user, dst_pass):
    """containers-auth.json content for the source and target registries."""
    def entry(user, password):
        return {"auth": base64.b64encode(f"{user}:{password}".encode()).decode()}
    return {"auths": {src_reg: entry(src_user, src_pass), dst_reg: entry(dst_user, dst_pass)}}


def skopeo_copy_cmd(authfile, src_reg, dst_reg, name, tag):
    """The skopeo copy of one tag: credentials from `authfile`, TLS verified unless
    DOCKER_SRC_TLS_VERIFY / DOCKER_DST_TLS_VERIFY say false."""
    return ["skopeo", "copy", "--all", "--preserve-digests", "-q",
            "--src-authfile", authfile, "--dest-authfile", authfile,
            "--src-tls-verify=" + os.environ.get("DOCKER_SRC_TLS_VERIFY", "true"),
            "--dest-tls-verify=" + os.environ.get("DOCKER_DST_TLS_VERIFY", "true"),
            f"docker://{src_reg}/{name}:{tag}", f"docker://{dst_reg}/{name}:{tag}"]


def copy_npm_dist_tags(nx, ar, repo):
    names = {c["name"] if not c.get("group") else f"@{c['group']}/{c['name']}"
             for c in paged(nx, f"/service/rest/v1/components?repository={urllib.parse.quote(repo)}")}
    for name in sorted(names):
        enc = name.replace("/", "%2f")
        c, doc = nx.get(f"/repository/{repo}/{enc}")
        if c != 200 or not isinstance(doc, dict):
            continue
        tags = doc.get("dist-tags") or {}
        c2, mine = ar.get(f"/repository/{repo}/{enc}")
        mine_tags = (mine.get("dist-tags") or {}) if c2 == 200 and isinstance(mine, dict) else {}
        for tag, version in tags.items():
            if mine_tags.get(tag) == version:
                continue
            if tag == "latest":
                # Nexus derives latest from uploads and refuses moving it via the API.
                report(f"npm dist-tag {name} latest: source {version}, target {mine_tags.get('latest')}", 409, "")
                continue
            c, b = ar.call("PUT", f"/repository/{repo}/-/package/{enc}/dist-tags/{urllib.parse.quote(tag)}",
                           json.dumps(version).encode())
            report(f"npm dist-tag {name} {tag}={version}", c, b, ok=(200, 201, 204))


def migrate_content(nx, ar, args):
    code, repos = nx.get("/service/rest/v1/repositories")
    hosted = [r for r in repos if r["type"] == "hosted" and (not args.only or r["name"] in args.only)]
    for r in hosted:
        name, fmt = r["name"], r["format"]
        print(f"== {fmt}/hosted {name}", flush=True)
        if fmt in ("docker", "oci"):
            copy_docker(nx, ar, name, args)
            continue
        # In the source's upload order, so "latest"-style metadata the target derives from
        # the newest upload (npm's dist-tags.latest) ends where the source has it.
        assets = sorted(paged(nx, f"/service/rest/v1/assets?repository={urllib.parse.quote(name)}"),
                        key=lambda a: (a.get("blobCreated") or "", a["path"]))
        print(f"   {len(assets)} assets, {sum(a.get('fileSize') or 0 for a in assets) / 1e9:.2f} GB", flush=True)
        if args.dry_run:
            continue
        with tempfile.TemporaryDirectory(prefix="nxmig-") as tmp:
            # npm uploads in order (one at a time): each moves "latest".
            jobs = 1 if fmt == "npm" else args.jobs
            with cf.ThreadPoolExecutor(jobs) as ex:
                results = list(ex.map(lambda a: (a["path"], copy_asset(nx, ar, name, fmt, a, tmp)), assets))
        for path, res in results:
            if res.startswith("ERR") or res.startswith("unsupported"):
                report(f"{name} {path}", 500, res)
        counts = {}
        for _, res in results:
            counts[res.split(" ")[0]] = counts.get(res.split(" ")[0], 0) + 1
        print(f"   {counts}", flush=True)
        if fmt == "npm":
            copy_npm_dist_tags(nx, ar, name)


# ------------------------------------------------------------------------- verify


def migrate_verify(nx, ar, args):
    paths = [l.split("\t")[0].strip() for l in open(args.paths) if l.strip()]
    anon_nx = Endpoint(nx.url, None, None, os.environ.get("NX_INSECURE") == "1")
    anon_ar = Endpoint(ar.url, None, None)
    base = re.compile(rb"https?://(" + re.escape(urllib.parse.urlparse(nx.url).netloc.encode()) + rb"|"
                      + re.escape(urllib.parse.urlparse(ar.url).netloc.encode()) + rb")")

    def fetch(ep, path):
        try:
            return ep.get(path, raw=True)
        except Exception as e:  # a reset or truncated body counts as status 0
            return 0, repr(e).encode()

    def one(path):
        a = fetch(anon_nx, path)
        b = fetch(anon_ar, path)
        if a[0] != b[0]:
            return path, "status", a[0], b[0]
        if a[1] == b[1]:
            return path, "identical", a[0], b[0]
        if base.sub(b"BASE", a[1] or b"") == base.sub(b"BASE", b[1] or b""):
            return path, "equal-after-base-url", a[0], b[0]
        return path, "body", a[0], b[0]

    with cf.ThreadPoolExecutor(args.jobs) as ex:
        results = list(ex.map(one, paths))
    by_repo = {}
    for path, verdict, s1, s2 in results:
        repo = path.split("/")[2] if path.startswith("/repository/") else path.split("?")[0]
        by_repo.setdefault(repo, {}).setdefault(verdict, 0)
        by_repo[repo][verdict] += 1
        if verdict == "status":
            print(f"STATUS {s1} -> {s2} {path}")
    for repo, c in sorted(by_repo.items()):
        print(f"{repo:36} {c}")
    if args.out:
        json.dump([dict(zip(("path", "verdict", "source", "target"), r)) for r in results], open(args.out, "w"), indent=1)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("config", "content", "verify"):
        p = sub.add_parser(name)
        p.add_argument("--only", nargs="*", help="repository names to limit to")
        p.add_argument("--jobs", type=int, default=4)
        p.add_argument("--dry-run", action="store_true")
        if name == "verify":
            p.add_argument("paths", help="file with one GET path per line (/repository/... or /service/rest/...)")
            p.add_argument("--out", help="write per-path results as JSON")
    args = ap.parse_args()
    nx, ar = endpoints()
    {"config": migrate_config, "content": migrate_content, "verify": migrate_verify}[args.cmd](nx, ar, args)
    if FAILURES:
        print(f"\n{len(FAILURES)} step(s) failed", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()

//! The HTML browse pages (N3.9): `GET /service/rest/repository/browse/<r>/<dir>/`
//! (REQ-NEXUS-CONTENT-095, the browse column of REQ-NEXUS-SECURITY-023).
//!
//! Nexus renders these from its browse-node table. The fork has none, so the
//! page is built from the native artifact paths on every request (folders
//! are the path prefixes): it is never stale, which satisfies "updated
//! asynchronously" at once.
//!
//! Rules:
//! - no trailing slash → `303` to the same URL with it;
//! - an unknown repository, a caller without the repository-view `browse`
//!   privilege (anonymous included: the page answers without a challenge) or
//!   a directory with no content below it → Siesta `404`;
//! - otherwise `200 text/html;charset=utf-8` with the direct children of the
//!   directory: sub-directories link relatively (`<name>/`), files link the
//!   absolute content URL and show their last-modified date and size.

use arsenal_store::StorePool;
use axum::{
    extract::{Request, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::api::handlers::escape_like_literal;
use crate::api::SharedState;
use crate::compat::nexus::auth::NexusPrincipal;
use crate::compat::nexus::authz::Authz;
use crate::compat::nexus::base_url::NexusBaseUrl;
use crate::compat::nexus::error::{NexusError, HTML_CONTENT_TYPE};
use crate::compat::nexus::repos::handlers;
use crate::compat::nexus::REST_PREFIX;

/// The browse pages' prefix below the REST prefix.
pub const BROWSE_PATH: &str = "/repository/browse";

/// The full prefix, `/service/rest/repository/browse`.
pub fn prefix() -> String {
    format!("{REST_PREFIX}{BROWSE_PATH}")
}

/// Whether `path` is a browse page (which answers a caller without
/// credentials with `404`, never a challenge).
pub fn is_browse_page(path: &str) -> bool {
    path.strip_prefix(REST_PREFIX)
        .and_then(|rest| rest.strip_prefix(BROWSE_PATH))
        .is_some_and(|rest| rest.starts_with('/') && rest.len() > 1)
}

pub fn routes() -> Router<SharedState> {
    Router::new().route(&format!("{}/{{*rest}}", prefix()), get(page))
}

/// One direct child of a directory.
#[derive(Debug, Clone, PartialEq, arsenal_store::FromRow)]
pub struct Entry {
    pub segment: String,
    pub folder: bool,
    /// Size and date of the file of that name, if there is one.
    pub size: Option<i64>,
    pub modified: Option<DateTime<Utc>>,
}

/// `<repo>/<dir...>` as sent → `(repo, dir without slashes, trailing slash)`.
pub fn parse(rest: &str) -> (String, String, bool) {
    let decoded = urlencoding::decode(rest)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| rest.to_string());
    let slash = decoded.ends_with('/');
    let trimmed = decoded.trim_matches('/');
    let (repo, dir) = trimmed.split_once('/').unwrap_or((trimmed, ""));
    (repo.to_string(), dir.trim_matches('/').to_string(), slash)
}

fn not_found() -> Response {
    NexusError::siesta(StatusCode::NOT_FOUND).into_response()
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Java's `Date.toString()` form in UTC, as the Nexus page shows dates.
pub fn java_date(at: &DateTime<Utc>) -> String {
    at.format("%a %b %d %H:%M:%S UTC %Y").to_string()
}

/// The page for `dir` (`""` is the root) of `repo` with `entries`; files
/// link below `repo_url` (`<base>/repository/<r>`).
pub fn render(repo_url: &str, dir: &str, entries: &[Entry]) -> String {
    let title = escape(&format!("/{dir}"));
    let mut rows = String::new();
    if !dir.is_empty() {
        rows.push_str("    <tr>\n      <td><a href=\"../\">Parent Directory</a></td>\n    </tr>\n");
    }
    let below = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    for e in entries {
        let name = escape(&e.segment);
        if e.folder {
            let href = escape(&format!("{}/", urlencoding::encode(&e.segment)));
            rows.push_str(&format!(
                "    <tr>\n      <td><a href=\"{href}\">{name}</a></td>\n      <td>\n        &nbsp;\n      </td>\n      <td align=\"right\">\n        &nbsp;\n      </td>\n      <td></td>\n    </tr>\n"
            ));
        }
        if let (Some(size), Some(at)) = (e.size, e.modified) {
            let path: Vec<String> = format!("{below}{}", e.segment)
                .split('/')
                .map(|s| urlencoding::encode(s).into_owned())
                .collect();
            let href = escape(&format!("{repo_url}/{}", path.join("/")));
            let date = java_date(&at);
            rows.push_str(&format!(
                "    <tr>\n      <td><a href=\"{href}\">{name}</a></td>\n      <td>\n        {date}\n      </td>\n      <td align=\"right\">\n        {size}\n      </td>\n      <td></td>\n    </tr>\n"
            ));
        }
    }
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n  <title>Index of {title}</title>\n  <meta http-equiv=\"Content-Type\" content=\"text/html; charset=UTF-8\"/>\n</head>\n<body class=\"htmlIndex\">\n<h1>Index of {title}</h1>\n\n<table cellspacing=\"10\">\n    <tr>\n        <th align=\"left\">Name</th>\n        <th>Last Modified</th>\n        <th>Size</th>\n        <th>Description</th>\n    </tr>\n{rows}</table>\n</body>\n</html>\n"
    )
}

/// The direct children of `dir` in `repository_id`, by name.
async fn entries(
    db: &StorePool,
    repository_id: Uuid,
    dir: &str,
) -> arsenal_store::Result<Vec<Entry>> {
    let base = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    arsenal_store::query_as::<_, Entry>(
        r#"
        WITH t AS (
            SELECT substr(ltrim(path, '/'), $2) AS rest, size_bytes, updated_at
            FROM artifacts
            WHERE repository_id = $1
              AND is_deleted = false
              AND ltrim(path, '/') LIKE $3 ESCAPE '\'
        )
        SELECT split_part(rest, '/', 1) AS segment,
               bool_or(strpos(rest, '/') > 0) AS folder,
               max(size_bytes) FILTER (WHERE strpos(rest, '/') = 0) AS size,
               max(updated_at) FILTER (WHERE strpos(rest, '/') = 0) AS modified
        FROM t
        WHERE split_part(rest, '/', 1) <> ''
        GROUP BY 1
        ORDER BY 1
        "#,
    )
    .bind(repository_id)
    .bind(base.chars().count() as i32 + 1)
    .bind(format!("{}%", escape_like_literal(&base)))
    .fetch_all(db)
    .await
}

/// The `303` to the slash form of the page.
fn redirect(base: &NexusBaseUrl, repo: &str, dir: &str) -> Response {
    let mut url = format!("{}{}/{}", base.as_str(), prefix(), repo);
    if !dir.is_empty() {
        url.push('/');
        url.push_str(dir);
    }
    url.push('/');
    let mut resp = StatusCode::SEE_OTHER.into_response();
    if let Ok(v) = HeaderValue::from_str(&url) {
        resp.headers_mut().insert(header::LOCATION, v);
    }
    resp
}

async fn page(State(state): State<SharedState>, base: NexusBaseUrl, request: Request) -> Response {
    let Some(rest) = request.uri().path().strip_prefix(&format!("{}/", prefix())) else {
        return not_found();
    };
    let (name, dir, slash) = parse(rest);
    let principal = request
        .extensions()
        .get::<NexusPrincipal>()
        .cloned()
        .unwrap_or(NexusPrincipal::Unauthenticated);
    let authz = request
        .extensions()
        .get::<Authz>()
        .cloned()
        .unwrap_or_else(|| Authz::native(state.db.clone()));
    let r = match handlers::find(&state, &name).await {
        Ok(Some(r)) => r,
        Ok(None) => return not_found(),
        Err(e) => return e.into_response(),
    };
    let permission = format!("nexus:repository-view:{}:{}:browse", r.format, r.repo.key);
    if !authz
        .permissions_of(&principal)
        .await
        .permits_str(&permission)
    {
        return not_found();
    }
    if !slash {
        return redirect(&base, &r.repo.key, &dir);
    }
    let found = match entries(&state.db, r.repo.id, &dir).await {
        Ok(e) => e,
        Err(e) => return super::assets::db_err(e),
    };
    if !dir.is_empty() && found.is_empty() {
        return not_found();
    }
    let mut resp = render(&base.repository(&r.repo.key), &dir, &found).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(HTML_CONTENT_TYPE),
    );
    resp
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn file(name: &str, size: i64) -> Entry {
        Entry {
            segment: name.into(),
            folder: false,
            size: Some(size),
            modified: Some(Utc.with_ymd_and_hms(2026, 11, 24, 10, 5, 7).unwrap()),
        }
    }

    fn dir(name: &str) -> Entry {
        Entry {
            segment: name.into(),
            folder: true,
            size: None,
            modified: None,
        }
    }

    #[test]
    fn parse_splits_repo_dir_and_slash() {
        assert_eq!(parse("r"), ("r".into(), "".into(), false));
        assert_eq!(parse("r/"), ("r".into(), "".into(), true));
        assert_eq!(parse("r/a/b"), ("r".into(), "a/b".into(), false));
        assert_eq!(parse("r/a/b/"), ("r".into(), "a/b".into(), true));
        assert_eq!(parse("r/a%20b/"), ("r".into(), "a b".into(), true));
    }

    #[test]
    fn browse_page_paths() {
        assert!(is_browse_page("/service/rest/repository/browse/r/"));
        assert!(is_browse_page("/service/rest/repository/browse/r"));
        assert!(!is_browse_page("/service/rest/repository/browse/"));
        assert!(!is_browse_page("/service/rest/repository/browsex/r/"));
        assert!(!is_browse_page("/service/rest/v1/repositories/r/browse"));
    }

    #[test]
    fn root_page_has_no_parent_and_relative_dir_links() {
        let html = render("http://h/repository/r", "", &[dir("dir"), dir("other")]);
        assert!(html.contains("<title>Index of /</title>"));
        assert!(html.contains("<h1>Index of /</h1>"));
        assert!(html.contains("<td><a href=\"dir/\">dir</a></td>"));
        assert!(html.contains("<td><a href=\"other/\">other</a></td>"));
        assert!(!html.contains("Parent Directory"));
    }

    #[test]
    fn dir_page_has_parent_header_and_absolute_file_rows() {
        let html = render("http://h/repository/r", "dir", &[file("one.txt", 42)]);
        assert!(html.contains("<title>Index of /dir</title>"));
        assert!(html.contains("<td><a href=\"../\">Parent Directory</a></td>"));
        let flat: String = html.split('\n').collect();
        assert!(flat.contains(
            "<tr>        <th align=\"left\">Name</th>        <th>Last Modified</th>        <th>Size</th>        <th>Description</th>    </tr>"
        ));
        assert!(html.contains("<td><a href=\"http://h/repository/r/dir/one.txt\">one.txt</a></td>"));
        assert!(flat.contains(
            "one.txt</a></td>      <td>        Tue Nov 24 10:05:07 UTC 2026      </td>      <td align=\"right\">        42      </td>"
        ));
    }

    #[test]
    fn names_are_escaped_and_encoded() {
        let html = render("http://h/repository/r", "", &[file("a b<c>.txt", 1)]);
        assert!(
            html.contains("href=\"http://h/repository/r/a%20b%3Cc%3E.txt\">a b&lt;c&gt;.txt</a>")
        );
    }

    #[test]
    fn a_name_both_file_and_folder_gets_two_rows() {
        let mut both = file("x", 3);
        both.folder = true;
        let html = render("http://h/repository/r", "", &[both]);
        assert!(html.contains("<a href=\"x/\">x</a>"));
        assert!(html.contains("<a href=\"http://h/repository/r/x\">x</a>"));
    }
}

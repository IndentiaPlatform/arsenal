//! Puts what a peer sends to this instance on the transfer board.
//!
//! The marker and the description come from the client and grant nothing. A
//! transfer is only listed once a handler reads its body, which every write
//! route does after it has authorised the caller.

use crate::api::handlers::is_replication_request;
use crate::services::transfer_board::TRANSFER_HEADER;
use crate::services::transfer_board::{board, subject_of, Board, Direction, Subject, Watch};
use axum::body::{Body, HttpBody};
use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;
use bytes::Bytes;
use http::header::{CONTENT_LENGTH, CONTENT_RANGE};
use http::{HeaderMap, Method};
use http_body::{Frame, SizeHint};
use std::pin::Pin;
use std::task::{Context, Poll};

/// Router-wide middleware: follow the body of every upload by a peer.
pub async fn watch_peer_uploads(req: Request, next: Next) -> Response {
    let upload = matches!(*req.method(), Method::PUT | Method::PATCH);
    if !upload || !is_replication_request(req.headers()) || req.body().is_end_stream() {
        return next.run(req).await;
    }
    let (parts, body) = req.into_parts();
    let describes = parts
        .headers
        .get(TRANSFER_HEADER)
        .and_then(|value| value.to_str().ok());
    let watched = WatchedBody {
        inner: body,
        upload: Upload {
            board: board(),
            subject: subject_of(parts.uri.path(), describes),
            span: Span::of(&parts.headers),
            // The chunks of a file are one transfer. Only a layer that starts
            // halfway goes on after an interruption.
            resumes: parts.method == Method::PUT,
        },
        watch: None,
    };
    next.run(Request::from_parts(parts, Body::new(watched)))
        .await
}

/// Which bytes of how many a request carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    from: u64,
    size: Option<u64>,
}

impl Span {
    fn of(headers: &HeaderMap) -> Self {
        let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
        text(CONTENT_RANGE)
            .and_then(|range| {
                let (range, size) = range.strip_prefix("bytes ")?.split_once('/')?;
                Some(Self {
                    from: range.split_once('-')?.0.parse().ok()?,
                    size: size.parse().ok(),
                })
            })
            .unwrap_or_else(|| Self {
                from: 0,
                size: text(CONTENT_LENGTH).and_then(|v| v.parse().ok()),
            })
    }
}

struct Upload {
    board: &'static Board,
    subject: Subject,
    span: Span,
    resumes: bool,
}

impl Upload {
    fn begin(&self) -> Watch {
        let Span { from, size } = self.span;
        let watch = self
            .board
            .begin(Direction::Receiving, self.subject.clone(), size, from);
        if self.resumes && from > 0 {
            watch.resumed_at(from);
        }
        watch
    }
}

/// A request body that reports each piece as it is read.
struct WatchedBody {
    inner: Body,
    upload: Upload,
    watch: Option<Watch>,
}

impl HttpBody for WatchedBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let this = self.get_mut();
        let polled = Pin::new(&mut this.inner).poll_frame(cx);
        if let Poll::Ready(Some(Ok(frame))) = &polled {
            if let Some(data) = frame.data_ref() {
                let upload = &this.upload;
                this.watch
                    .get_or_insert_with(|| upload.begin())
                    .moved(data.len() as u64);
            }
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

#[cfg(ak_test_shard = "handlers-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::put;
    use axum::Router;
    use http::{Request as HttpRequest, StatusCode};
    use tower::ServiceExt;
    use uuid::Uuid;

    /// What the board lists under `name` while a handler that read the body
    /// still runs.
    async fn seen_during(
        req: impl FnOnce(&str) -> HttpRequest<Body>,
        reads: bool,
    ) -> Vec<crate::services::transfer_board::LiveTransfer> {
        let name = format!("app:{}", Uuid::new_v4());
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let wanted = name.clone();
        let handler = move |body: Body| async move {
            // Read one piece and look, before the body is dropped.
            let mut body = body;
            if reads {
                let _ = std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await;
            }
            let mut listed = board().live(Direction::Receiving);
            listed.retain(|t| t.name == wanted);
            tx.send(listed).await.unwrap();
            StatusCode::CREATED
        };
        let app = Router::new()
            .route("/x", put(handler.clone()).patch(handler))
            .layer(axum::middleware::from_fn(watch_peer_uploads));
        let status = app.oneshot(req(&name)).await.unwrap().status();
        assert_eq!(status, StatusCode::CREATED);
        rx.recv().await.unwrap()
    }

    fn upload(method: &str, name: &str) -> http::request::Builder {
        HttpRequest::builder()
            .method(method)
            .uri("/x")
            .header("x-artifact-keeper-replication", "true")
            .header(
                TRANSFER_HEADER,
                format!("from=HTZ&repository=r&name={name}"),
            )
    }

    #[tokio::test]
    async fn a_peer_upload_is_listed_once_its_body_is_read() {
        let part = |name: &str| {
            upload("PUT", name)
                .header(CONTENT_RANGE, "bytes 6-9/10")
                .body(Body::from("6789"))
                .unwrap()
        };
        let seen = seen_during(part, true).await;
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].peer_name.as_deref(), Some("HTZ"));
        assert_eq!((seen[0].done_bytes, seen[0].size_bytes), (10, Some(10)));
        assert_eq!(seen[0].resumed_from_bytes, Some(6));
        assert!(
            seen_during(part, false).await.is_empty(),
            "a refused upload is never listed"
        );
    }

    #[tokio::test]
    async fn a_chunk_does_not_count_as_resumed() {
        let chunk = |name: &str| {
            upload("PATCH", name)
                .header(CONTENT_RANGE, "bytes 4-7/10")
                .body(Body::from("4567"))
                .unwrap()
        };
        let seen = seen_during(chunk, true).await;
        assert_eq!((seen[0].done_bytes, seen[0].resumed_from_bytes), (8, None));
    }

    #[tokio::test]
    async fn an_ordinary_upload_is_not_listed() {
        let plain = |name: &str| {
            HttpRequest::builder()
                .method("PUT")
                .uri("/x")
                .header(TRANSFER_HEADER, format!("name={name}"))
                .body(Body::from("abc"))
                .unwrap()
        };
        assert!(seen_during(plain, true).await.is_empty());
    }

    #[test]
    fn the_span_comes_from_the_range_or_the_length() {
        let headers = |pairs: &[(http::HeaderName, &str)]| {
            pairs
                .iter()
                .map(|(n, v)| (n.clone(), v.parse().unwrap()))
                .collect::<HeaderMap>()
        };
        let span = |from, size| Span { from, size };
        assert_eq!(Span::of(&headers(&[])), span(0, None));
        assert_eq!(
            Span::of(&headers(&[(CONTENT_LENGTH, "7")])),
            span(0, Some(7))
        );
        let ranged = [(CONTENT_LENGTH, "4"), (CONTENT_RANGE, "bytes 6-9/10")];
        assert_eq!(Span::of(&headers(&ranged)), span(6, Some(10)));
        let broken = [(CONTENT_LENGTH, "4"), (CONTENT_RANGE, "bytes x")];
        assert_eq!(Span::of(&headers(&broken)), span(0, Some(4)));
    }
}

//! `server.compressChatLists`: the lists of chats, gzipped for a client that accepts it. Off by default.
//!
//! A list repeats the same agents, states and dates in every row, so gzip takes most of it away. The answers of the
//! other procedures are small or hold free text, and a stream is never compressed. Only the procedures of [`LISTS`]
//! are: their rows are chats the caller may read, and hold no credential. Only the caller's own signed call gets one, so
//! nobody else can make the server compress words of theirs beside the caller's.

use std::io::Write as _;

use axum::Router;
use axum::body::{Body, HttpBody as _, to_bytes};
use axum::extract::Request;
use axum::http::header::{
    ACCEPT_ENCODING, ACCEPT_RANGES, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, VARY,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{Next, from_fn};
use axum::response::{IntoResponse, Response};
use flate2::Compression;
use flate2::write::GzEncoder;

/// The procedures whose answers are compressed.
pub const LISTS: [&str; 4] = [
    "listThreads",
    "listThreadChanges",
    "listProjectThreads",
    "searchThreads",
];

/// The smallest answer that is compressed: below this the saving does not pay for the header.
const MIN_BYTES: usize = 512;
/// The largest answer that is compressed, so that one call holds a worker for a few milliseconds at most; a larger one
/// passes as it is.
const MAX_BYTES: u64 = 512 * 1024;

fn is_list(path: &str) -> bool {
    path.rsplit_once("/procedure.")
        .is_some_and(|(_, name)| LISTS.contains(&name))
}

/// Whether `Accept-Encoding` takes gzip by name, with a `q` that is not 0.
fn takes_gzip(headers: &HeaderMap) -> bool {
    headers
        .get_all(ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|coding| {
            let mut parts = coding.split(';').map(str::trim);
            parts
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case("gzip"))
                && !parts.any(|part| {
                    part.to_ascii_lowercase()
                        .strip_prefix("q=")
                        .is_some_and(|q| q.parse::<f32>().is_ok_and(|q| q <= 0.0))
                })
        })
}

fn gzip(plain: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::with_capacity(plain.len() / 3), Compression::default());
    encoder.write_all(plain)?;
    encoder.finish()
}

/// `router` (of `/rpc/...`) with its lists of chats compressed: what `server.compressChatLists` turns on.
pub fn compress_chat_lists(router: Router) -> Router {
    router.layer(from_fn(compress))
}

/// Compresses the answer of a list. Any other answer, and one of great length, passes as it came. A list in compact keys
/// states no length, so it is read first: a page of rows, which the handler held whole already.
async fn compress(request: Request, next: Next) -> Response {
    let list = is_list(request.uri().path());
    let wanted = list && takes_gzip(request.headers());
    let mut response = next.run(request).await;
    if !list {
        return response;
    }
    response
        .headers_mut()
        .append(VARY, HeaderValue::from_static("accept-encoding"));
    let least = response.body().size_hint().lower();
    if !wanted
        || response.status() != StatusCode::OK
        || !response.headers().contains_key(CONTENT_TYPE)
        || response.headers().contains_key(CONTENT_ENCODING)
        || least > MAX_BYTES
    {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let Ok(plain) = to_bytes(body, usize::MAX).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if plain.len() < MIN_BYTES || plain.len() as u64 > MAX_BYTES {
        return Response::from_parts(parts, Body::from(plain));
    }
    match gzip(&plain) {
        Ok(small) if small.len() < plain.len() => {
            parts
                .headers
                .insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
            parts.headers.remove(CONTENT_LENGTH);
            parts.headers.remove(ACCEPT_RANGES);
            Response::from_parts(parts, Body::from(small))
        }
        _ => Response::from_parts(parts, Body::from(plain)),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn gzip_is_taken_only_by_name_and_not_at_q_0() {
        let takes = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(ACCEPT_ENCODING, HeaderValue::from_str(value).unwrap());
            takes_gzip(&headers)
        };
        for yes in ["gzip", "br, gzip", "GZIP;q=0.5", "gzip, deflate, br, zstd"] {
            assert!(takes(yes), "{yes}");
        }
        for no in [
            "br",
            "identity",
            "gzip;q=0",
            "gzip; q=0.0",
            "x-gzip-not",
            "*",
        ] {
            assert!(!takes(no), "{no}");
        }
        assert!(!takes_gzip(&HeaderMap::new()));
    }

    #[test]
    fn only_the_lists_of_chats_are_compressed_and_each_is_a_procedure() {
        assert!(is_list("/rpc/procedure.listThreads"));
        assert!(is_list("/chat/rpc/procedure.searchThreads"));
        for no in [
            "/rpc/batch",
            "/rpc/procedure.runAgent",
            "/rpc/procedure.createApiKey",
        ] {
            assert!(!is_list(no), "{no}");
        }
        for name in LISTS {
            assert!(crate::registry::Module::of_op(&format!("procedure.{name}")).is_some());
        }
    }
}

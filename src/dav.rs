use crate::{
    cloud::{CHUNK, Cloud},
    index::*,
};
use axum::{
    body::Body,
    extract::{Request, State},
    http::{HeaderMap, StatusCode as S, Uri},
    response::{IntoResponse, Response},
};
use http_body_util::BodyExt;
use std::{sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
use tokio::sync::{Mutex, RwLock, Semaphore};

pub struct Drive {
    pub cloud: Arc<Cloud>,
    pub host: String,
    pub auth: String,
    pub version: RwLock<(Index, i32)>,
    pub readonly: bool,
    pub writer: Mutex<()>,
    pub readers: Arc<Semaphore>,
}
fn span(s: &str, n: u64) -> Option<(u64, u64)> {
    let (a, b) = s.strip_prefix("bytes=")?.split_once('-')?;
    let (start, end) = if a.is_empty() {
        (n.saturating_sub(b.parse().ok()?), n)
    } else {
        (
            a.parse().ok()?,
            if b.is_empty() {
                n
            } else {
                n.min(b.parse::<u64>().ok()?.saturating_add(1))
            },
        )
    };
    (start < end).then_some((start, end))
}
fn header<'a>(h: &'a HeaderMap, k: &str) -> Option<&'a str> {
    h.get(k)?.to_str().ok()
}
fn allowed(h: &HeaderMap, host: &str, auth: &str) -> bool {
    header(h, "host") == Some(host)
        && !h.contains_key("origin")
        && header(h, "authorization")
            .is_some_and(|s| bool::from(s.as_bytes().ct_eq(auth.as_bytes())))
}
fn destination(h: &HeaderMap, host: &str) -> Option<String> {
    let u = header(h, "destination")?.parse::<Uri>().ok()?;
    if u.authority().is_some()
        && (u.scheme_str() != Some("http") || u.authority()?.as_str() != host)
    {
        return None;
    }
    path(u.path())
}
async fn upload(cloud: &Cloud, mut body: Body) -> Result<Entry, S> {
    let mut buf = Vec::new();
    let mut size = 0;
    let mut parts = vec![];
    while let Some(frame) = tokio::time::timeout(Duration::from_secs(120), body.frame())
        .await
        .map_err(|_| S::REQUEST_TIMEOUT)?
    {
        let Ok(data) = frame.map_err(|_| S::BAD_REQUEST)?.into_data() else {
            continue;
        };
        size += data.len() as u64;
        let mut rest = &data[..];
        while !rest.is_empty() {
            let (head, tail) = rest.split_at(rest.len().min(CHUNK - buf.len()));
            rest = tail;
            buf.extend_from_slice(head);
            if buf.len() == CHUNK {
                parts.push(cloud.put(&buf).await.map_err(|_| S::BAD_GATEWAY)?);
                buf.clear()
            }
        }
    }
    if !buf.is_empty() {
        parts.push(cloud.put(&buf).await.map_err(|_| S::BAD_GATEWAY)?)
    }
    Ok(Entry::new(Some(parts), size))
}
async fn read(d: Arc<Drive>, entry: Entry, head: bool, range: Option<&str>) -> Result<Response, S> {
    let n = entry.size;
    let parts = entry.parts.ok_or(S::METHOD_NOT_ALLOWED)?;
    let mut builder = Response::builder()
        .header("accept-ranges", "bytes")
        .header("content-type", "application/octet-stream");
    let (start, end) = if let Some(r) = range {
        let Some((a, b)) = span(r, n) else {
            return Ok((
                S::RANGE_NOT_SATISFIABLE,
                [("content-range", format!("bytes */{n}"))],
            )
                .into_response());
        };
        builder = builder
            .status(206)
            .header("content-range", format!("bytes {a}-{}/{n}", b - 1));
        (a, b)
    } else {
        (0, n)
    };
    let body = if head || n == 0 {
        Body::empty()
    } else {
        let permit = d
            .readers
            .clone()
            .try_acquire_owned()
            .map_err(|_| S::SERVICE_UNAVAILABLE)?;
        let stream = async_stream::stream! {
        let _permit=permit;
        for i in start/CHUNK as u64..=(end-1)/CHUNK as u64{
        let offset=i*CHUNK as u64;
        let lo=start.saturating_sub(offset) as usize;let hi=(end-offset).min(CHUNK as u64) as usize;
        if let Some(part)=parts.get(i as usize) && let Ok(data)=d.cloud.get(part).await && data.len()==(n-offset).min(CHUNK as u64) as usize{
        yield Ok(data[lo..hi].to_vec());
        }else{yield Err(std::io::Error::other("Unreadable block"));break}
        }
        };
        Body::from_stream(stream)
    };
    builder
        .header("content-length", end - start)
        .body(body)
        .map_err(|_| S::INTERNAL_SERVER_ERROR)
}
pub async fn handle(State(d): State<Arc<Drive>>, req: Request) -> Result<Response, S> {
    let (r, body) = req.into_parts();
    let h = &r.headers;
    if !allowed(h, &d.host, &d.auth) {
        return Ok((
            S::UNAUTHORIZED,
            [("www-authenticate", "Bearer realm=\"Tele2Rusted\"")],
        )
            .into_response());
    }
    let key = path(r.uri.path()).ok_or(S::BAD_REQUEST)?;
    let method = r.method.as_str();
    match method {
        "OPTIONS" => {
            return Ok((
                [
                    ("dav", "1"),
                    (
                        "allow",
                        "OPTIONS,PROPFIND,GET,HEAD,PUT,MKCOL,DELETE,MOVE,COPY",
                    ),
                ],
                "",
            )
                .into_response());
        }
        "PROPFIND" => {
            let guard = d.version.read().await;
            if !key.is_empty() && !guard.0.contains_key(&key) {
                return Err(S::NOT_FOUND);
            }
            let depth = match header(h, "depth") {
                Some("0") => false,
                None | Some("1") => true,
                _ => return Err(S::FORBIDDEN),
            };
            return Ok((
                S::MULTI_STATUS,
                [("content-type", "application/xml; charset=utf-8")],
                xml(&guard.0, &key, depth),
            )
                .into_response());
        }
        "GET" | "HEAD" => {
            let item = d
                .version
                .read()
                .await
                .0
                .get(&key)
                .cloned()
                .ok_or(S::NOT_FOUND)?;
            return read(d, item, method == "HEAD", header(h, "range")).await;
        }
        _ => {}
    }
    if key.is_empty() {
        return Err(S::FORBIDDEN);
    }
    if d.readonly {
        return Err(S::FORBIDDEN);
    }
    let _lock = d.writer.lock().await;
    let (mut idx, id) = d.version.read().await.clone();
    let exists = idx.contains_key(&key);
    if h.contains_key("if-match")
        || h.contains_key("if")
        || h.contains_key("if-unmodified-since")
        || (h.contains_key("if-none-match") && exists)
    {
        return Err(S::PRECONDITION_FAILED);
    }
    let mut status = if exists { S::NO_CONTENT } else { S::CREATED };
    match method {
        "PUT" | "MKCOL" => {
            if !can_create(&idx, &key)
                || idx.get(&key).is_some_and(Entry::dir)
                || (method == "MKCOL" && exists)
            {
                return Err(S::CONFLICT);
            }
            if h.contains_key("content-range") {
                return Err(S::BAD_REQUEST);
            }
            let e = if method == "PUT" {
                upload(&d.cloud, body).await?
            } else {
                Entry::new(None, 0)
            };
            idx.insert(key, e);
        }
        "DELETE" => {
            if !exists {
                return Err(S::NOT_FOUND);
            }
            idx.retain(|k, _| !inside(k, &key))
        }
        "MOVE" | "COPY" => {
            if !exists {
                return Err(S::NOT_FOUND);
            }
            let dst = destination(h, &d.host).ok_or(S::BAD_REQUEST)?;
            status = if idx.contains_key(&dst) {
                S::NO_CONTENT
            } else {
                S::CREATED
            };
            if !relocate(
                &mut idx,
                &key,
                &dst,
                method == "COPY",
                header(h, "overwrite").unwrap_or("T") == "T",
            ) {
                return Err(S::PRECONDITION_FAILED);
            }
        }
        _ => return Err(S::METHOD_NOT_ALLOWED),
    }
    let next = d
        .cloud
        .commit(&idx, Some(id))
        .await
        .map_err(|_| S::BAD_GATEWAY)?;
    *d.version.write().await = (idx, next);
    Ok(status.into_response())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges() {
        assert_eq!(span("bytes=2-5", 5), Some((2, 5)));
        assert_eq!(span("bytes=-2", 9), Some((7, 9)));
        assert_eq!(span("bytes=6-", 9), Some((6, 9)));
        for r in ["bytes=9-", "bytes=5-3", "bytes=-0", "bytes=1-2,3-4"] {
            assert_eq!(span(r, 9), None)
        }
    }
    #[test]
    fn credentials() {
        let mut h = HeaderMap::new();
        h.insert("host", "127.0.0.1:5".parse().unwrap());
        assert!(!allowed(&h, "127.0.0.1:5", "token"));
        h.insert("authorization", "token".parse().unwrap());
        assert!(allowed(&h, "127.0.0.1:5", "token"));
        assert!(!allowed(&h, "localhost", "token"));
        h.insert("origin", "null".parse().unwrap());
        assert!(!allowed(&h, "127.0.0.1:5", "token"));
        h.insert("destination", "http://example.org/a".parse().unwrap());
        assert!(destination(&h, "127.0.0.1:5").is_none());
    }
}

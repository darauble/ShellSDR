//! The little HTTP/1.1 the status page needs (spec 49.3): one GET request
//! per connection, at most [`MAX_REQUEST`] bytes of head, the answer with
//! its length and `Connection: close`.

use std::io::{self, Read, Write};

/// The largest request head accepted (spec 49.9).
pub const MAX_REQUEST: usize = 8 * 1024;

/// A request: its method, path and query, and the token it carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    /// Without the query, percent-decoded.
    pub path: String,
    pub query: Vec<(String, String)>,
    /// `Authorization: Bearer <token>`.
    pub bearer: Option<String>,
}

impl Request {
    /// A query parameter.
    pub fn param(&self, key: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// The token: the header's, else `?token=`.
    pub fn token(&self) -> Option<&str> {
        self.bearer.as_deref().or_else(|| self.param("token"))
    }
}

/// Why a request was not read.
#[derive(Debug, PartialEq, Eq)]
pub enum Bad {
    /// Larger than [`MAX_REQUEST`].
    TooLarge,
    /// Not HTTP as expected.
    Malformed,
    /// The connection closed or timed out before a whole head came.
    Closed,
}

/// Read a request head (the body, if any, is ignored: only GET is served).
pub fn read_request(r: &mut impl Read) -> Result<Request, Bad> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let end = loop {
        if let Some(i) = find(&buf, b"\r\n\r\n") {
            break i;
        }
        if buf.len() >= MAX_REQUEST {
            return Err(Bad::TooLarge);
        }
        let n = match r.read(&mut chunk) {
            Ok(0) | Err(_) => return Err(Bad::Closed),
            Ok(n) => n,
        };
        buf.extend_from_slice(&chunk[..n]);
    };
    if end > MAX_REQUEST {
        return Err(Bad::TooLarge);
    }
    let head = std::str::from_utf8(&buf[..end]).map_err(|_| Bad::Malformed)?;
    let mut lines = head.split("\r\n");
    let first = lines.next().ok_or(Bad::Malformed)?;
    let mut parts = first.split(' ');
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(Bad::Malformed);
    };
    if parts.next().is_some() || !version.starts_with("HTTP/1.") || !target.starts_with('/') {
        return Err(Bad::Malformed);
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut bearer = None;
    for l in lines {
        let Some((name, value)) = l.split_once(':') else {
            return Err(Bad::Malformed);
        };
        if name.trim().eq_ignore_ascii_case("authorization") {
            let v = value.trim();
            if let Some(t) = v
                .strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
            {
                bearer = Some(t.trim().to_string());
            }
        }
    }
    Ok(Request {
        method: method.to_string(),
        path: decode(path),
        query: query
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|p| {
                let (k, v) = p.split_once('=').unwrap_or((p, ""));
                (decode(k), decode(v))
            })
            .collect(),
        bearer,
    })
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Percent-decoding (`+` is a space in a query).
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(v) => {
                        out.push(v);
                        i += 3;
                        continue;
                    }
                    None => out.push(b'%'),
                }
            }
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// An answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    /// Cache it (the page's fixed files) or never (the data).
    pub cache: bool,
}

impl Response {
    pub fn new(status: u16, content_type: &'static str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            content_type,
            body: body.into(),
            cache: false,
        }
    }

    pub fn json(body: impl Into<Vec<u8>>) -> Self {
        Self::new(200, "application/json", body)
    }

    pub fn text(status: u16, body: &str) -> Self {
        Self::new(
            status,
            "text/plain; charset=utf-8",
            body.as_bytes().to_vec(),
        )
    }

    fn reason(&self) -> &'static str {
        match self.status {
            200 => "OK",
            400 => "Bad Request",
            401 => "Unauthorized",
            404 => "Not Found",
            405 => "Method Not Allowed",
            413 => "Content Too Large",
            503 => "Service Unavailable",
            _ => "Error",
        }
    }

    /// Write it (a HEAD request gets the head only).
    pub fn write(&self, w: &mut impl Write, head_only: bool) -> io::Result<()> {
        let cache = if self.cache {
            "private, max-age=300"
        } else {
            "no-store"
        };
        let head = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: {cache}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
            self.status,
            self.reason(),
            self.content_type,
            self.body.len()
        );
        w.write_all(head.as_bytes())?;
        if !head_only {
            w.write_all(&self.body)?;
        }
        w.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(s: &str) -> Result<Request, Bad> {
        read_request(&mut s.as_bytes())
    }

    #[test]
    fn a_request_gives_its_path_query_and_token() {
        let r = read(
            "GET /api/events?since=12&token=a%20b HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer k3y\r\n\r\n",
        )
        .unwrap();
        assert_eq!(r.method, "GET");
        assert_eq!(r.path, "/api/events");
        assert_eq!(r.param("since"), Some("12"));
        assert_eq!(r.param("token"), Some("a b"));
        assert_eq!(r.token(), Some("k3y"), "the header wins");
        let r = read("GET /x?token=t HTTP/1.0\r\n\r\n").unwrap();
        assert_eq!(r.token(), Some("t"));
    }

    #[test]
    fn broken_and_oversized_requests_are_refused() {
        assert_eq!(read("GET /\r\n\r\n"), Err(Bad::Malformed));
        assert_eq!(read("GET x HTTP/1.1\r\n\r\n"), Err(Bad::Malformed));
        assert_eq!(read("GET / SPDY/3\r\n\r\n"), Err(Bad::Malformed));
        assert_eq!(
            read("GET / HTTP/1.1\r\nno colon\r\n\r\n"),
            Err(Bad::Malformed)
        );
        assert_eq!(read("GET / HTTP/1.1\r\n"), Err(Bad::Closed));
        let big = format!("GET / HTTP/1.1\r\nX: {}\r\n\r\n", "a".repeat(MAX_REQUEST));
        assert_eq!(read(&big), Err(Bad::TooLarge));
        assert_eq!(decode("%zz%4"), "%zz%4", "bad escapes stay");
        assert_eq!(decode("%C5%A1"), "š");
    }

    #[test]
    fn a_response_has_its_length_and_closes() {
        let mut out = Vec::new();
        Response::json("{}").write(&mut out, false).unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(s.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(s.contains("Content-Length: 2\r\n"));
        assert!(s.contains("Cache-Control: no-store"));
        assert!(s.ends_with("\r\n\r\n{}"));
        let mut out = Vec::new();
        Response::json("{}").write(&mut out, true).unwrap();
        assert!(String::from_utf8(out).unwrap().ends_with("\r\n\r\n"));
    }
}

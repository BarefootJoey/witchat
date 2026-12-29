//! Exact limits of the HTTPS GET: the response cap, header size, chunk
//! lengths, closes without close_notify, and the proxy and timeout errors.

use super::*;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::ReadBuf;
use tokio::net::TcpListener;

/// Serves `data` in reads of at most 8 KiB, then ends with `end` (or a
/// clean close); keeps what the client wrote.
struct Scripted {
    data: Vec<u8>,
    at: usize,
    end: Option<io::ErrorKind>,
    written: Vec<u8>,
}

impl Scripted {
    fn new(data: impl Into<Vec<u8>>, end: Option<io::ErrorKind>) -> Self {
        Self { data: data.into(), at: 0, end, written: Vec::new() }
    }
}

impl AsyncRead for Scripted {
    fn poll_read(mut self: Pin<&mut Self>, _: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let left = &self.data[self.at..];
        if left.is_empty() {
            return Poll::Ready(self.end.map_or(Ok(()), |kind| Err(io::Error::from(kind))));
        }
        let n = left.len().min(buf.remaining()).min(8192);
        buf.put_slice(&left[..n]);
        self.at += n;
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Scripted {
    fn poll_write(mut self: Pin<&mut Self>, _: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        self.written.extend_from_slice(data);
        Poll::Ready(Ok(data.len()))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

const OK_HELLO: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";

/// `OK_HELLO` followed by junk past the declared length, `total` bytes in all.
fn padded(total: usize) -> Vec<u8> {
    let mut raw = OK_HELLO.to_vec();
    raw.resize(total, b'x');
    raw
}

#[tokio::test]
async fn the_request_names_the_host_and_asks_for_plain_text() {
    let mut stream = Scripted::new(OK_HELLO, None);
    assert_eq!(exchange(&mut stream, "dir.example", "/list.csv", 100).await.unwrap(), b"hello");
    let request = String::from_utf8(stream.written).unwrap();
    assert!(request.starts_with("GET /list.csv HTTP/1.1\r\nHost: dir.example\r\n"), "{request}");
    assert!(request.contains("Accept-Encoding: identity\r\n") && request.ends_with("Connection: close\r\n\r\n"));
}

#[tokio::test]
async fn a_response_may_fill_the_cap_but_not_pass_it() {
    let max_body = 100;
    let cap = HEADER_LIMIT + max_body + 64 * 1024;
    let mut full = Scripted::new(padded(cap), None);
    assert_eq!(exchange(&mut full, "h", "/", max_body).await.unwrap(), b"hello");
    let mut over = Scripted::new(padded(cap + 1), None);
    let err = exchange(&mut over, "h", "/", max_body).await.unwrap_err();
    assert!(err.contains("response larger than 100 bytes"), "{err}");
}

#[tokio::test]
async fn a_close_without_close_notify_ends_a_response_that_has_started() {
    let mut cut = Scripted::new(OK_HELLO, Some(io::ErrorKind::UnexpectedEof));
    assert_eq!(exchange(&mut cut, "h", "/", 100).await.unwrap(), b"hello");
    let mut silent = Scripted::new(Vec::new(), Some(io::ErrorKind::UnexpectedEof));
    assert!(exchange(&mut silent, "h", "/", 100).await.is_err(), "nothing came back");
    let mut reset = Scripted::new(OK_HELLO, Some(io::ErrorKind::ConnectionReset));
    assert!(exchange(&mut reset, "h", "/", 100).await.is_err(), "other errors fail even after data");
}

#[test]
fn the_header_may_be_exactly_the_limit() {
    let header = |len: usize| {
        let mut head = b"HTTP/1.1 200 OK\r\nX-Pad: ".to_vec();
        head.resize(len, b'p');
        head.extend_from_slice(b"\r\n\r\nok");
        head
    };
    assert_eq!(parse_response(&header(HEADER_LIMIT), 10).unwrap(), b"ok");
    assert_eq!(parse_response(&header(2_000), 10).unwrap(), b"ok");
    assert_eq!(parse_response(&header(HEADER_LIMIT + 1), 10).unwrap_err(), "HTTP header too large");
    assert_eq!(HEADER_LIMIT, 16_384);
}

#[test]
fn only_the_named_headers_change_how_the_body_is_read() {
    let plain = b"HTTP/1.1 200 OK\r\nServer: x\r\nVia: chunked-proxy\r\nContent-Length: 5\r\n\r\nhello";
    assert_eq!(parse_response(plain, 100).unwrap(), b"hello");
    let identity = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: identity\r\nContent-Encoding: identity\r\n\r\nhello";
    assert_eq!(parse_response(identity, 100).unwrap(), b"hello");
}

#[test]
fn a_body_may_be_exactly_the_limit() {
    assert_eq!(parse_response(OK_HELLO, 5).unwrap(), b"hello");
    assert!(parse_response(OK_HELLO, 4).is_err());
}

#[test]
fn chunk_lengths_are_exact() {
    let chunked = |body: &str| format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{body}");
    let parse = |body: &str| parse_response(chunked(body).as_bytes(), 100);
    assert_eq!(parse("8\r\n12345678\r\n0\r\n\r\n").unwrap(), b"12345678");
    assert_eq!(parse("3\r\nhel").unwrap_err(), "chunk cut short");
    assert_eq!(parse("3\r\nhel\r").unwrap_err(), "chunk cut short");
    assert_eq!(parse("3\r\nhel\r\n").unwrap_err(), "chunk size line missing", "a whole chunk, then nothing");
}

/// A local "proxy" that takes connections and says nothing: dropped at
/// once, or held open.
async fn mute_proxy(hold: bool) -> Transport {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            if hold {
                held.push(socket);
            }
        }
    });
    Transport::Tor(addr)
}

#[tokio::test]
async fn a_proxy_that_hangs_up_fails_the_request() {
    let err = get("dir.example", "/", mute_proxy(false).await, 100, Duration::from_secs(5)).await.unwrap_err();
    assert!(err.starts_with("dir.example via tor:"), "{err}");
}

#[tokio::test]
async fn a_proxy_that_never_answers_times_out() {
    let err = get("dir.example", "/", mute_proxy(true).await, 100, Duration::from_millis(200)).await.unwrap_err();
    assert_eq!(err, "dir.example: timed out after 0s");
}

//! Loopback HTTP tests for blocking `ureq` file transfers: disk paths, reader streams, albums,
//! MIME headers, and bounded streaming downloads with temp-file cleanup.

use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Cursor, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use relega_telegram_ureq::client::{
    Album, InputFile,
    download::{DownloadError, DownloadOptions},
    requests::{SendMediaGroup, SendPhoto},
};
use relega_telegram_ureq::{Telegram, UreqTransport};
use serde_json::{Value, from_slice};

const TOKEN: &str = "123:sync_secret";
const LIMIT: Duration = Duration::from_secs(5);
const SENT: &str =
    r#"{"ok":true,"result":{"message_id":41,"date":123,"chat":{"id":7,"type":"private"}}}"#;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!(
            "relega-telegram-ureq-files-{label}-{}-{id}",
            process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn accept(listener: &TcpListener) -> TcpStream {
    let start = Instant::now();
    loop {
        match listener.accept() {
            Ok((socket, _)) => {
                socket.set_nonblocking(false).expect("blocking");
                socket.set_read_timeout(Some(LIMIT)).expect("read timeout");
                socket
                    .set_write_timeout(Some(LIMIT))
                    .expect("write timeout");
                return socket;
            }
            Err(err) if err.kind() == ErrorKind::WouldBlock => {
                assert!(
                    start.elapsed() < LIMIT,
                    "timed out waiting for ureq request"
                );
                thread::park_timeout(Duration::from_millis(1));
            }
            Err(err) => panic!("accept failed: {err}"),
        }
    }
}

fn read_http(listener: &TcpListener) -> (TcpStream, String, String, Option<String>, Vec<u8>) {
    let socket = accept(listener);
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    reader.read_line(&mut line).expect("request line");
    let mut parts = line.trim_end().split(' ');
    let method = parts.next().expect("method").to_owned();
    let path = parts.next().expect("path").to_owned();
    let mut length = None;
    let mut chunked = false;
    let mut content_type = None;
    loop {
        line.clear();
        reader.read_line(&mut line).expect("header");
        if line == "\r\n" {
            break;
        }
        let (k, v) = line.split_once(':').expect("header");
        if k.eq_ignore_ascii_case("content-length") {
            length = Some(v.trim().parse::<usize>().expect("len"));
        } else if k.eq_ignore_ascii_case("transfer-encoding")
            && v.to_ascii_lowercase().contains("chunked")
        {
            chunked = true;
        } else if k.eq_ignore_ascii_case("content-type") {
            content_type = Some(v.trim().to_owned());
        }
    }
    let body = if let Some(len) = length {
        let mut buf = vec![0_u8; len];
        reader.read_exact(&mut buf).expect("body");
        buf
    } else if chunked {
        let mut buf = Vec::new();
        loop {
            line.clear();
            reader.read_line(&mut line).expect("chunk size");
            let size = usize::from_str_radix(line.trim(), 16).expect("hex");
            if size == 0 {
                line.clear();
                reader.read_line(&mut line).expect("trailer");
                break;
            }
            let start = buf.len();
            buf.resize(start + size, 0);
            reader.read_exact(&mut buf[start..]).expect("chunk data");
            let mut crlf = [0_u8; 2];
            reader.read_exact(&mut crlf).expect("crlf");
        }
        buf
    } else {
        Vec::new()
    };
    (reader.into_inner(), method, path, content_type, body)
}

fn client_for(listener: &TcpListener) -> Telegram {
    let addr = listener.local_addr().expect("addr");
    let transport = UreqTransport::builder(TOKEN)
        .base_url(format!("http://{addr}/prefix"))
        .timeout(LIMIT)
        .build()
        .expect("transport");
    Telegram::new(transport)
}

#[test]
fn uploads_disk_path_reader_stream_and_album_synchronously() {
    let dir = TempDir::new("sync-up");
    let disk_path = dir.path().join("photo.jpg");
    let disk_bytes = [0_u8, 255, 13, 10, 99];
    fs::write(&disk_path, disk_bytes).expect("write photo");

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.set_nonblocking(true).expect("nonblocking");
    let api = client_for(&listener);

    let album = Album::new()
        .photo(InputFile::path(&disk_path).mime_type("image/jpeg"))
        .photo(InputFile::reader("pipe.png", Cursor::new(vec![11, 22, 33])).mime_type("image/png"))
        .build()
        .expect("album");

    let (result, raw_body, ct) = thread::scope(|scope| {
        let server = scope.spawn(|| {
            let (mut sock, method, path, ct, body) = read_http(&listener);
            assert_eq!(method, "POST");
            assert_eq!(path, format!("/prefix/bot{TOKEN}/sendMediaGroup"));
            let ok_body = r#"{"ok":true,"result":[]}"#;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ok_body}",
                ok_body.len()
            );
            sock.write_all(reply.as_bytes()).expect("reply");
            (body, ct.expect("ct"))
        });
        let res = api.execute_sync(SendMediaGroup::new(7, album).message_thread_id(5));
        let (body, ct) = server.join().expect("server");
        (res, body, ct)
    });
    assert!(result.expect("sync album").is_empty());
    assert!(ct.starts_with("multipart/form-data; boundary="));
    assert!(raw_body.windows(disk_bytes.len()).any(|w| w == disk_bytes));
    assert!(raw_body.windows(3).any(|w| w == [11, 22, 33]));
    assert!(
        raw_body
            .windows("image/jpeg".len())
            .any(|w| w.eq_ignore_ascii_case(b"image/jpeg"))
    );

    // Direct SendPhoto with reader.
    let res = thread::scope(|scope| {
        let server = scope.spawn(|| {
            let (mut sock, _, _, _, body) = read_http(&listener);
            assert!(body.windows(4).any(|w| w == [9, 8, 7, 6]));
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{SENT}",
                SENT.len()
            );
            sock.write_all(reply.as_bytes()).expect("reply");
        });
        let out = api.execute_sync(SendPhoto::new(
            7,
            InputFile::reader("r.jpg", Cursor::new(vec![9, 8, 7, 6])),
        ));
        server.join().expect("server");
        out
    });
    assert_eq!(res.expect("photo").message_id, 41);
}

#[test]
fn sync_downloads_cover_bytes_file_bounded_reader_cleanup_and_redaction() {
    let dir = TempDir::new("sync-dl");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.set_nonblocking(true).expect("nonblocking");
    let api = client_for(&listener);

    // 1. getFile -> download_to_file_sync.
    let dest = dir.path().join("saved.bin");
    let payload = vec![0x42_u8; 40_000];
    let written = thread::scope(|scope| {
        let payload_ref = &payload;
        let listener_ref = &listener;
        let server = scope.spawn(move || {
            let (mut s1, m1, p1, _, b1) = read_http(listener_ref);
            assert_eq!(m1, "POST");
            assert_eq!(p1, format!("/prefix/bot{TOKEN}/getFile"));
            assert_eq!(from_slice::<Value>(&b1).expect("json")["file_id"], "file-9");
            let meta = r#"{"ok":true,"result":{"file_id":"file-9","file_unique_id":"u9","file_path":"docs/saved.bin"}}"#;
            let r1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{meta}",
                meta.len()
            );
            s1.write_all(r1.as_bytes()).expect("meta");

            let (mut s2, m2, p2, _, _) = read_http(listener_ref);
            assert_eq!(m2, "GET");
            assert_eq!(p2, format!("/prefix/file/bot{TOKEN}/docs/saved.bin"));
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload_ref.len()
            );
            s2.write_all(hdr.as_bytes()).expect("hdr");
            s2.write_all(payload_ref).expect("body");
        });
        let res =
            api.download_to_file_sync("file-9", &dest, DownloadOptions::new().chunk_size(4096));
        server.join().expect("server");
        res
    });
    assert_eq!(written.expect("written"), payload.len() as u64);
    assert_eq!(fs::read(&dest).expect("disk"), payload);

    // 2. Bounded sync reader enforces chunk_size and max_bytes.
    let peak = thread::scope(|scope| {
        let server = scope.spawn(|| {
            let (mut s, _, _, _, _) = read_http(&listener);
            let body = vec![0x77_u8; 32 * 1024];
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            s.write_all(hdr.as_bytes()).expect("hdr");
            s.write_all(&body).expect("body");
        });
        let mut reader = api
            .download_path_reader_sync("docs/chunked.bin", DownloadOptions::new().chunk_size(2048))
            .expect("reader");
        let mut max_chunk = 0_usize;
        let mut total = 0_usize;
        while let Some(chunk) = reader.next_chunk().expect("chunk") {
            max_chunk = max_chunk.max(chunk.len());
            total += chunk.len();
        }
        server.join().expect("server");
        (total, max_chunk)
    });
    assert_eq!(peak.0, 32 * 1024);
    assert!(peak.1 <= 2048);

    // 3. Mid-stream error cleans up temp file and hides token.
    let broken_dir = TempDir::new("sync-broken");
    let broken_dest = broken_dir.path().join("cut.bin");
    let err = thread::scope(|scope| {
        let server = scope.spawn(|| {
            let (mut s1, _, _, _, _) = read_http(&listener);
            let meta = r#"{"ok":true,"result":{"file_id":"f-cut","file_unique_id":"uc","file_path":"docs/cut.bin"}}"#;
            let r1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{meta}",
                meta.len()
            );
            s1.write_all(r1.as_bytes()).expect("meta");

            let (mut s2, _, _, _, _) = read_http(&listener);
            s2.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\nConnection: close\r\n\r\nshort",
            )
            .expect("partial");
        });
        let res = api.download_to_file_sync("f-cut", &broken_dest, DownloadOptions::default());
        server.join().expect("server");
        res
    })
    .expect_err("mid-stream error");
    assert!(matches!(err, DownloadError::Stream { .. }));
    let diag = format!("{err} {err:?}");
    assert!(!diag.contains(TOKEN) && !diag.contains("prefix"));
    assert!(!broken_dest.exists());
    assert!(
        fs::read_dir(broken_dir.path())
            .expect("dir")
            .next()
            .is_none(),
        "temp file must be deleted"
    );
}

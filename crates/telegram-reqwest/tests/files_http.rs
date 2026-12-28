//! Loopback HTTP tests for async `reqwest` file transfers: disk paths, streams, albums,
//! nested covers/thumbnails/stickers, cancellation closing sources, and bounded streaming downloads.

use std::env;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process;
use std::str;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use relega_telegram_client::download::{DownloadError, DownloadOptions};
use relega_telegram_client::model::{InputMediaPhoto, InputMediaVideo, InputSticker};
use relega_telegram_client::requests::{CreateNewStickerSet, SendMediaGroup, SendPhoto, SendVideo};
use relega_telegram_client::{
    Album, ByteStream, Client, ClientError, Execute, InputFile, Request, StreamError,
};
use relega_telegram_reqwest::ReqwestTransport;
use serde_json::{Value, from_slice, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::yield_now;
use tokio::time::timeout;

const TOKEN: &str = "123:test_secret";
const LIMIT: Duration = Duration::from_secs(10);
const SENT: &str =
    r#"{"ok":true,"result":{"message_id":41,"date":123,"chat":{"id":7,"type":"private"}}}"#;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!(
            "relega-telegram-reqwest-files-{label}-{}-{id}",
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

async fn server() -> (TcpListener, Client<ReqwestTransport>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("addr");
    let transport = ReqwestTransport::builder(TOKEN)
        .base_url(format!("http://{address}/prefix"))
        .build()
        .expect("transport");
    (listener, Client::new(transport))
}

struct HttpRequest {
    method: String,
    path: String,
    content_type: Option<String>,
    body: Vec<u8>,
}

struct MultipartPart<'a> {
    headers: &'a str,
    body: &'a [u8],
}

impl HttpRequest {
    fn parse_multipart(&self) -> Vec<MultipartPart<'_>> {
        let ct = self.content_type.as_deref().expect("content-type");
        let boundary = ct
            .strip_prefix("multipart/form-data; boundary=")
            .expect("multipart boundary");
        let delimiter = format!("--{boundary}").into_bytes();
        let mut parts = Vec::new();
        let mut pos = 0;
        while let Some(rel) = find_bytes(&self.body[pos..], &delimiter) {
            pos += rel + delimiter.len();
            if self.body[pos..].starts_with(b"--") {
                break;
            }
            if self.body[pos..].starts_with(b"\r\n") {
                pos += 2;
            }
            let next = find_bytes(&self.body[pos..], &delimiter).expect("closing boundary");
            let segment = &self.body[pos..pos + next];
            let segment = segment.strip_suffix(b"\r\n").unwrap_or(segment);
            let split = find_bytes(segment, b"\r\n\r\n").expect("header split");
            let headers = str::from_utf8(&segment[..split]).expect("utf8 part headers");
            let body = &segment[split + 4..];
            parts.push(MultipartPart { headers, body });
            pos += next;
        }
        parts
    }

    fn part(&self, field: &str) -> MultipartPart<'_> {
        let needle = format!("name=\"{field}\"");
        let mut matches = self
            .parse_multipart()
            .into_iter()
            .filter(|p| p.headers.contains(&needle));
        let found = matches
            .next()
            .unwrap_or_else(|| panic!("missing part {field}"));
        assert!(matches.next().is_none(), "duplicate part {field}");
        found
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

async fn read_request(listener: &TcpListener) -> (TcpStream, HttpRequest) {
    let (stream, _) = listener.accept().await.expect("accept");
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await.expect("request line");
    let mut split = line.trim_end().split(' ');
    let method = split.next().expect("method").to_owned();
    let path = split.next().expect("path").to_owned();

    let mut content_length = None;
    let mut chunked = false;
    let mut content_type = None;
    loop {
        line.clear();
        reader.read_line(&mut line).await.expect("header");
        if line == "\r\n" {
            break;
        }
        let (k, v) = line.split_once(':').expect("header field");
        if k.eq_ignore_ascii_case("content-length") {
            content_length = Some(v.trim().parse::<usize>().expect("length"));
        } else if k.eq_ignore_ascii_case("transfer-encoding")
            && v.to_ascii_lowercase().contains("chunked")
        {
            chunked = true;
        } else if k.eq_ignore_ascii_case("content-type") {
            content_type = Some(v.trim().to_owned());
        }
    }
    let body = if let Some(len) = content_length {
        let mut buf = vec![0_u8; len];
        reader.read_exact(&mut buf).await.expect("body");
        buf
    } else if chunked {
        let mut buf = Vec::new();
        loop {
            line.clear();
            reader.read_line(&mut line).await.expect("chunk size");
            let size = usize::from_str_radix(line.trim(), 16).expect("hex chunk size");
            if size == 0 {
                line.clear();
                reader.read_line(&mut line).await.expect("trailer");
                break;
            }
            let start = buf.len();
            buf.resize(start + size, 0);
            reader
                .read_exact(&mut buf[start..])
                .await
                .expect("chunk data");
            let mut crlf = [0_u8; 2];
            reader.read_exact(&mut crlf).await.expect("chunk crlf");
        }
        buf
    } else {
        Vec::new()
    };
    (
        reader.into_inner(),
        HttpRequest {
            method,
            path,
            content_type,
            body,
        },
    )
}

async fn write_json(socket: &mut TcpStream, body: &str) {
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(response.as_bytes()).await.expect("reply");
}

#[tokio::test]
async fn mixed_album_path_cover_thumbnail_sticker_and_callback_photo_parse_over_http() {
    let dir = TempDir::new("uploads");
    let video_path = dir.path().join("clip.mp4");
    let video_bytes = [0_u8, 1, 2, 13, 10, 255, 254, 42];
    fs::write(&video_path, video_bytes).expect("write video");

    let (listener, api) = server().await;

    // 1. Mixed album: id + path + bytes with identical filename + video cover & thumbnail + topic fields.
    let cover_bytes = [0xFF_u8, 0xD8, 0xFF, 0x00, 0x11];
    let thumb_bytes = [0x89_u8, 0x50, 0x4E, 0x47];
    let photo_bytes = [0x10_u8, 0x20, 0x30];
    let album = Album::new()
        .photo_with(InputFile::id("cached-photo"), |p: InputMediaPhoto| {
            p.caption("Cached")
        })
        .video_with_attachments(
            InputFile::path(&video_path)
                .filename("same.bin")
                .mime_type("video/mp4"),
            Some(
                InputFile::bytes("same.bin", thumb_bytes)
                    .mime_type("image/png")
                    .into(),
            ),
            Some(
                InputFile::bytes("same.bin", cover_bytes)
                    .mime_type("image/jpeg")
                    .into(),
            ),
            |v: InputMediaVideo| v.caption("Disk clip"),
        )
        .photo(InputFile::bytes("same.bin", photo_bytes).mime_type("image/jpeg"))
        .build()
        .expect("mixed album");

    let album_req = SendMediaGroup::new(-100_555, album)
        .message_thread_id(88)
        .direct_messages_topic_id(12)
        .business_connection_id("biz-9");

    let (sent, album_http) = timeout(LIMIT, async {
        tokio::join!(api.execute(album_req), async {
            let (mut sock, req) = read_request(&listener).await;
            write_json(&mut sock, r#"{"ok":true,"result":[]}"#).await;
            req
        })
    })
    .await
    .expect("album exchange");
    assert!(sent.expect("album ok").is_empty());
    assert_eq!(
        album_http.path,
        format!("/prefix/bot{TOKEN}/sendMediaGroup")
    );
    assert_eq!(album_http.part("chat_id").body, b"-100555");
    assert_eq!(album_http.part("message_thread_id").body, b"88");
    assert_eq!(album_http.part("direct_messages_topic_id").body, b"12");
    assert_eq!(album_http.part("business_connection_id").body, b"biz-9");
    let media_json: Value = from_slice(album_http.part("media").body).expect("media json");
    assert_eq!(media_json[0]["media"], "cached-photo");
    assert_eq!(media_json[1]["media"], "attach://album_part_0");
    assert_eq!(media_json[1]["thumbnail"], "attach://album_part_1");
    assert_eq!(media_json[1]["cover"], "attach://album_part_2");
    assert_eq!(media_json[2]["media"], "attach://album_part_3");

    let p0 = album_http.part("album_part_0");
    assert_eq!(p0.body, video_bytes);
    assert!(p0.headers.contains("filename=\"same.bin\""));
    assert!(
        p0.headers
            .to_ascii_lowercase()
            .contains("content-type: video/mp4")
    );
    assert_eq!(album_http.part("album_part_1").body, thumb_bytes);
    assert_eq!(album_http.part("album_part_2").body, cover_bytes);
    assert_eq!(album_http.part("album_part_3").body, photo_bytes);
}

#[tokio::test]
async fn direct_video_nested_sticker_and_callback_photo_parse_over_http() {
    let dir = TempDir::new("uploads-extra");
    let video_path = dir.path().join("clip.mp4");
    let video_bytes = [0_u8, 1, 2, 13, 10, 255, 254, 42];
    fs::write(&video_path, video_bytes).expect("write video");
    let cover_bytes = [0xFF_u8, 0xD8, 0xFF, 0x00, 0x11];
    let thumb_bytes = [0x89_u8, 0x50, 0x4E, 0x47];
    let (listener, api) = server().await;

    // 1. Direct video with cover + thumbnail and fresh boundary across requests.
    let video_req = SendVideo::new(7, InputFile::path(&video_path).mime_type("video/mp4"))
        .thumbnail(InputFile::bytes("thumb.png", thumb_bytes).mime_type("image/png"))
        .cover(InputFile::bytes("cover.jpg", cover_bytes).mime_type("image/jpeg"));
    let (sent, video_http) = timeout(LIMIT, async {
        tokio::join!(api.execute(video_req), async {
            let (mut sock, req) = read_request(&listener).await;
            write_json(&mut sock, SENT).await;
            req
        })
    })
    .await
    .expect("video exchange");
    assert_eq!(sent.expect("video ok").message_id, 41);
    assert_eq!(video_http.part("video").body, video_bytes);
    assert_eq!(video_http.part("thumbnail").body, thumb_bytes);
    assert_eq!(video_http.part("cover").body, cover_bytes);

    // 2. Nested sticker upload gets a fresh boundary.
    let sticker = InputSticker::new("attach://stk_one", "static", vec!["⭐".to_owned()]);
    let sticker_req = CreateNewStickerSet::new(7, "s_by_bot", "Stars", vec![sticker]).attach(
        "stk_one",
        InputFile::bytes("star.webp", [1, 2, 3, 4]).mime_type("image/webp"),
    );
    let (ok, sticker_http) = timeout(LIMIT, async {
        tokio::join!(api.execute(sticker_req), async {
            let (mut sock, req) = read_request(&listener).await;
            write_json(&mut sock, r#"{"ok":true,"result":true}"#).await;
            req
        })
    })
    .await
    .expect("sticker exchange");
    assert!(ok.expect("sticker ok"));
    assert_ne!(video_http.content_type, sticker_http.content_type);
    assert_eq!(sticker_http.part("stk_one").body, [1, 2, 3, 4]);

    // 3. Photo by callback preserves ephemeral_message_parameters and omits chat_id.
    let cb_req = SendPhoto::for_callback("cb-42", InputFile::bytes("cb.jpg", [7, 8, 9]))
        .caption("Callback photo");
    let (sent, cb_http) = timeout(LIMIT, async {
        tokio::join!(api.execute(cb_req), async {
            let (mut sock, req) = read_request(&listener).await;
            write_json(&mut sock, SENT).await;
            req
        })
    })
    .await
    .expect("callback photo exchange");
    assert_eq!(sent.expect("cb photo").message_id, 41);
    assert!(
        cb_http
            .parse_multipart()
            .iter()
            .all(|p| !p.headers.contains("name=\"chat_id\""))
    );
    assert_eq!(
        from_slice::<Value>(cb_http.part("ephemeral_message_parameters").body).expect("ephemeral"),
        json!({"callback_query_id": "cb-42"})
    );
    assert_eq!(cb_http.part("photo").body, [7, 8, 9]);
}

struct StallingStream {
    sent_first: bool,
    dropped: Arc<AtomicBool>,
}

impl ByteStream for StallingStream {
    fn poll_next(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Vec<u8>, StreamError>>> {
        let this = self.get_mut();
        if !this.sent_first {
            this.sent_first = true;
            return Poll::Ready(Some(Ok(vec![0xAA; 1024])));
        }
        Poll::Pending
    }
}

impl Drop for StallingStream {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn cancelling_a_streaming_upload_closes_the_source_and_missing_file_never_connects() {
    let (listener, api) = server().await;

    // Missing file diagnosed before connecting.
    let err = api
        .execute(SendPhoto::new(
            7,
            InputFile::path("/nonexistent/relega-missing.jpg"),
        ))
        .await
        .expect_err("missing file");
    assert!(matches!(err, ClientError::FileIo { .. }));

    // Stalling ByteStream closes cleanly when the upload future is dropped.
    let dropped = Arc::new(AtomicBool::new(false));
    let req = SendPhoto::new(
        7,
        InputFile::stream(
            "live.bin",
            StallingStream {
                sent_first: false,
                dropped: dropped.clone(),
            },
        ),
    );
    timeout(LIMIT, async {
        let mut sock = tokio::select! {
            res = api.execute(req) => panic!("stalling upload must not finish: {res:?}"),
            incoming = async {
                let (mut sock, _) = listener.accept().await.expect("accept");
                let mut header_buf = [0_u8; 64];
                let n = sock.read(&mut header_buf).await.expect("initial headers");
                assert!(n > 0);
                sock
            } => incoming,
        };
        // The upload future was dropped on select exit -> source must close and socket must see EOF.
        let mut drain = [0_u8; 2048];
        while sock.read(&mut drain).await.expect("drain") > 0 {}
    })
    .await
    .expect("cancellation completes");
    assert!(
        dropped.load(Ordering::SeqCst),
        "cancelling upload must drop ByteStream"
    );

    // Cancelling download_to_file mid-transfer removes the incomplete temporary file.
    let cancel_dir = TempDir::new("cancel-dl");
    let cancel_dest = cancel_dir.path().join("cancelled.bin");
    timeout(LIMIT, async {
        let _sock = tokio::select! {
            res = api.download_path_to_file("files/stall.bin", &cancel_dest, DownloadOptions::default()) => {
                panic!("stalling download must not finish: {res:?}")
            }
            sent = async {
                let (mut sock, _) = read_request(&listener).await;
                sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10000\r\n\r\npartial-data")
                    .await
                    .expect("partial write");
                // Wait briefly until temp file is created on disk, then exit select to cancel download.
                while fs::read_dir(cancel_dir.path()).expect("dir").next().is_none() {
                    yield_now().await;
                }
                sock
            } => sent,
        };
    })
    .await
    .expect("download cancellation");
    assert!(!cancel_dest.exists());
    assert!(
        fs::read_dir(cancel_dir.path())
            .expect("dir")
            .next()
            .is_none(),
        "cancelling download_to_file must delete incomplete temp file"
    );
}

#[tokio::test]
async fn downloads_cover_memory_file_stream_empty_limit_midstream_cleanup_large_buffer_and_redaction()
 {
    let (listener, api) = server().await;
    let dir = TempDir::new("downloads");

    // 1. Missing file_path fails after getFile with zero download GETs.
    let err = timeout(LIMIT, async {
        tokio::join!(api.download_bytes("no-path"), async {
            let (mut sock, req) = read_request(&listener).await;
            assert_eq!(req.path, format!("/prefix/bot{TOKEN}/getFile"));
            write_json(
                &mut sock,
                r#"{"ok":true,"result":{"file_id":"no-path","file_unique_id":"u0"}}"#,
            )
            .await;
        })
    })
    .await
    .expect("missing path")
    .0
    .expect_err("missing path error");
    assert!(matches!(err, DownloadError::MissingFilePath { .. }));

    // 2. Empty file downloads cleanly to bytes and disk.
    let empty_dest = dir.path().join("empty.txt");
    let (bytes_res, ()) = timeout(LIMIT, async {
        tokio::join!(api.download_bytes("f-empty"), async {
            let (mut s1, r1) = read_request(&listener).await;
            assert_eq!(r1.path, format!("/prefix/bot{TOKEN}/getFile"));
            write_json(
                &mut s1,
                r#"{"ok":true,"result":{"file_id":"f-empty","file_unique_id":"u1","file_path":"docs/empty.txt"}}"#,
            )
            .await;
            let (mut s2, r2) = read_request(&listener).await;
            assert_eq!(r2.method, "GET");
            assert_eq!(r2.path, format!("/prefix/file/bot{TOKEN}/docs/empty.txt"));
            s2.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .expect("empty reply");
        })
    })
    .await
    .expect("empty download");
    assert!(bytes_res.expect("empty ok").is_empty());

    let (disk_len, ()) = timeout(LIMIT, async {
        tokio::join!(
            api.download_path_to_file("docs/empty.txt", &empty_dest, DownloadOptions::default()),
            async {
                let (mut s, _) = read_request(&listener).await;
                s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await
                    .expect("reply");
            }
        )
    })
    .await
    .expect("empty disk download");
    assert_eq!(disk_len.expect("empty disk"), 0);
    assert_eq!(fs::read(&empty_dest).expect("empty file"), b"");

    // 3. Size limit enforced on declared Content-Length and chunked body, hiding token.
    for body_headers in [
        "Content-Length: 100\r\n\r\n",
        "Transfer-Encoding: chunked\r\n\r\n6\r\nabcdef\r\n6\r\nghijkl\r\n0\r\n\r\n",
    ] {
        let (res, ()) = timeout(LIMIT, async {
            tokio::join!(
                api.download_path_bytes("docs/big.bin", DownloadOptions::new().max_bytes(8)),
                async {
                    let (mut s, _) = read_request(&listener).await;
                    let reply = format!("HTTP/1.1 200 OK\r\nConnection: close\r\n{body_headers}");
                    s.write_all(reply.as_bytes()).await.expect("reply");
                }
            )
        })
        .await
        .expect("limit check");
        let err = res.expect_err("too large");
        assert!(matches!(
            err,
            DownloadError::TooLarge { limit: 8 } | DownloadError::Transport { .. }
        ));
        let text = format!("{err} {err:?}");
        assert!(!text.contains(TOKEN) && !text.contains("prefix"));
    }

    // 4. Mid-stream disconnect removes temporary file and hides token.
}

#[tokio::test]
async fn downloads_clean_up_temp_file_on_midstream_drop_and_redact_errors() {
    let (listener, api) = server().await;
    let broken_dir = TempDir::new("broken-dl");
    let broken_dest = broken_dir.path().join("partial.bin");
    let (res, ()) = timeout(LIMIT, async {
        tokio::join!(
            api.download_path_to_file("docs/cut.bin", &broken_dest, DownloadOptions::default()),
            async {
                let (mut s, _) = read_request(&listener).await;
                s.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nConnection: close\r\n\r\npartial",
                )
                .await
                .expect("partial");
                // Drop socket before finishing the declared 1000 bytes.
            }
        )
    })
    .await
    .expect("mid-stream disconnect");
    let err = res.expect_err("mid-stream failure");
    assert!(matches!(err, DownloadError::Stream { .. }));
    assert!(err.source().is_none());
    let text = format!("{err} {err:?}");
    assert!(!text.contains(TOKEN) && !text.contains("prefix"));
    assert!(!broken_dest.exists());
    assert!(
        fs::read_dir(broken_dir.path())
            .expect("read broken dir")
            .next()
            .is_none(),
        "incomplete temp file must be removed"
    );

    // 5. HTTP 502 error hides token.
    let (res, ()) = timeout(LIMIT, async {
        tokio::join!(
            api.download_path_bytes("docs/missing.bin", DownloadOptions::default()),
            async {
                let (mut s, _) = read_request(&listener).await;
                s.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 4\r\nConnection: close\r\n\r\nfail")
                    .await
                    .expect("502");
            }
        )
    })
    .await
    .expect("502 check");
    let err = res.expect_err("502 failure");
    let text = format!("{err} {err:?}");
    assert!(!text.contains(TOKEN) && !text.contains("prefix"));
}

#[tokio::test]
async fn downloads_stream_large_files_within_bounded_chunks() {
    let (listener, api) = server().await;
    let dir = TempDir::new("downloads-large");
    let total_size: usize = 2 * 1024 * 1024;
    let chunk_cap: usize = 16 * 1024;
    let large_dest = dir.path().join("large.bin");

    let (stream_stats, ()) = timeout(LIMIT, async {
        tokio::join!(
            async {
                let mut stream = api
                    .download_path_stream(
                        "files/large.bin",
                        DownloadOptions::new()
                            .max_bytes(total_size as u64)
                            .chunk_size(chunk_cap),
                    )
                    .await
                    .expect("open large stream");
                let mut total = 0_usize;
                let mut peak_chunk = 0_usize;
                while let Some(chunk) = stream.next_chunk().await {
                    let bytes = chunk.expect("chunk");
                    peak_chunk = peak_chunk.max(bytes.len());
                    total += bytes.len();
                }
                (total, peak_chunk)
            },
            async {
                let (mut s, _) = read_request(&listener).await;
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {total_size}\r\nConnection: close\r\n\r\n"
                );
                s.write_all(header.as_bytes()).await.expect("header");
                let block = vec![0x5A_u8; 64 * 1024];
                let mut sent = 0;
                while sent < total_size {
                    let n = (total_size - sent).min(block.len());
                    s.write_all(&block[..n]).await.expect("write block");
                    sent += n;
                }
            }
        )
    })
    .await
    .expect("large stream download");
    assert_eq!(stream_stats.0, total_size);
    assert!(
        stream_stats.1 <= chunk_cap,
        "peak chunk {} exceeded bound {chunk_cap}",
        stream_stats.1
    );

    let (written, ()) = timeout(LIMIT, async {
        tokio::join!(
            api.download_path_to_file(
                "files/large.bin",
                &large_dest,
                DownloadOptions::new()
                    .max_bytes(total_size as u64)
                    .chunk_size(chunk_cap),
            ),
            async {
                let (mut s, _) = read_request(&listener).await;
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {total_size}\r\nConnection: close\r\n\r\n"
                );
                s.write_all(header.as_bytes()).await.expect("header");
                let block = vec![0x5A_u8; 64 * 1024];
                let mut sent = 0;
                while sent < total_size {
                    let n = (total_size - sent).min(block.len());
                    s.write_all(&block[..n]).await.expect("write block");
                    sent += n;
                }
            }
        )
    })
    .await
    .expect("large disk download");
    assert_eq!(written.expect("disk size"), total_size as u64);
    assert_eq!(
        fs::metadata(&large_dest).expect("meta").len(),
        total_size as u64
    );
}

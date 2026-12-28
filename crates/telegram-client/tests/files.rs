//! Unit and integration tests for explicit file sources, albums, MIME validation,
//! one-shot stream non-replayability, and bounded downloads without network I/O.

use std::env;
use std::error::Error;
use std::fs;
use std::future::ready;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::pin::{Pin, pin};
use std::process;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use relega_telegram_client::download::{
    DownloadBody, DownloadError, DownloadOptions, FileDownload,
};
use relega_telegram_client::model::{InputMediaPhoto, InputMediaVideo, InputSticker};
use relega_telegram_client::requests::{CreateNewStickerSet, SendMediaGroup, SendPhoto};
use relega_telegram_client::{
    Album, AlbumError, ByteStream, Client, ClientError, Execute, InputFile, InputSource, Multipart,
    Request, StreamError, Transport,
};
use serde_json::{Value, json};

fn complete<T>(future: impl Future<Output = T>) -> T {
    let Poll::Ready(value) = pin!(future).poll(&mut Context::from_waker(Waker::noop())) else {
        panic!("mock future must complete synchronously")
    };
    value
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!(
            "relega-telegram-client-files-{label}-{}-{id}",
            process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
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

type RecordedPart = (String, String, Option<String>, Vec<u8>);
type MultipartRecord = (&'static str, Value, Vec<RecordedPart>);

#[derive(Default)]
struct Capture {
    json_calls: Mutex<Vec<(&'static str, Value)>>,
    multipart_calls: Mutex<Vec<MultipartRecord>>,
}

#[derive(Clone, Default)]
struct CaptureTransport(Arc<Capture>);

fn read_source(source: InputSource) -> Vec<u8> {
    match source {
        InputSource::Bytes(bytes) => bytes,
        InputSource::Path(path) => fs::read(path).expect("read path"),
        InputSource::Stream(once) => {
            let mut stream = once.take().expect("unconsumed stream");
            let mut out = Vec::new();
            let mut cx = Context::from_waker(Waker::noop());
            loop {
                match stream.as_mut().poll_next(&mut cx) {
                    Poll::Ready(Some(Ok(chunk))) => out.extend_from_slice(&chunk),
                    Poll::Ready(None) => break,
                    Poll::Ready(Some(Err(err))) => panic!("stream error: {err}"),
                    Poll::Pending => panic!("unexpected pending stream"),
                }
            }
            out
        }
        _ => panic!("unexpected input source"),
    }
}

fn msg_json() -> Value {
    json!({"message_id": 10, "date": 1, "chat": {"id": 42, "type": "private"}})
}

impl Transport for CaptureTransport {
    type Error = io::Error;

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = io::Result<Vec<u8>>> {
        let value: Value = serde_json::from_slice(&body).expect("json");
        self.0
            .json_calls
            .lock()
            .expect("json lock")
            .push((method, value));
        let result = match method {
            "sendMediaGroup" => json!([msg_json(), msg_json()]),
            "createNewStickerSet" => json!(true),
            _ => msg_json(),
        };
        ready(Ok(json!({"ok": true, "result": result})
            .to_string()
            .into_bytes()))
    }

    fn post_multipart(
        &self,
        method: &'static str,
        form: Multipart,
    ) -> Option<impl Future<Output = io::Result<Vec<u8>>>> {
        let params: Value = serde_json::from_slice(&form.parameters).expect("params");
        let mut recorded = Vec::new();
        for (name, file) in form.files {
            let (filename, mime, source) = file.into_parts();
            let bytes = read_source(source);
            recorded.push((name, filename, mime, bytes));
        }
        self.0
            .multipart_calls
            .lock()
            .expect("multipart lock")
            .push((method, params, recorded));
        let result = match method {
            "sendMediaGroup" => json!([msg_json(), msg_json()]),
            "createNewStickerSet" => json!(true),
            _ => msg_json(),
        };
        Some(ready(Ok(json!({"ok": true, "result": result})
            .to_string()
            .into_bytes())))
    }
}

#[test]
fn album_validates_bounds_compatibility_and_switches_json_vs_multipart() {
    assert_eq!(Album::new().build(), Err(AlbumError::Empty));
    assert_eq!(
        Album::new().photo(InputFile::id("only-one")).build(),
        Err(AlbumError::InvalidCount(1))
    );
    let mut eleven = Album::new();
    for i in 0..11 {
        eleven = eleven.photo(InputFile::id(format!("p{i}")));
    }
    assert_eq!(eleven.build(), Err(AlbumError::InvalidCount(11)));
    assert_eq!(
        Album::new()
            .photo(InputFile::id("p1"))
            .document(InputFile::id("d1"))
            .build(),
        Err(AlbumError::IncompatibleMediaTypes)
    );
    assert_eq!(
        Album::new()
            .audio(InputFile::id("a1"))
            .video(InputFile::id("v1"))
            .build(),
        Err(AlbumError::IncompatibleMediaTypes)
    );

    // References only -> stays JSON, zero multipart calls.
    let refs_only = Album::new()
        .photo(InputFile::id("cached-photo"))
        .video(InputFile::url("https://example.com/clip.mp4"))
        .build()
        .expect("valid ref album");
    assert!(!refs_only.requires_multipart());

    let transport = CaptureTransport::default();
    let api = Client::new(transport.clone());
    let sent = complete(api.execute(SendMediaGroup::new(42, refs_only))).expect("json album");
    assert_eq!(sent.len(), 2);
    assert_eq!(transport.0.json_calls.lock().expect("lock").len(), 1);
    assert!(transport.0.multipart_calls.lock().expect("lock").is_empty());

    // Mixed sources including disk path, identical filenames, nested cover and thumbnail, and topic fields.
    let dir = TempDir::new("album");
    let video_path = dir.path().join("same.jpg");
    fs::write(&video_path, [9, 8, 7, 6]).expect("write temp video");

    let mixed = Album::new()
        .photo_with(InputFile::id("cached-photo"), |p: InputMediaPhoto| {
            p.caption("First")
        })
        .video_with_attachments(
            InputFile::path(&video_path).mime_type("video/mp4"),
            Some(
                InputFile::bytes("same.jpg", [1, 2])
                    .mime_type("image/jpeg")
                    .into(),
            ),
            Some(
                InputFile::bytes("same.jpg", [3, 4])
                    .mime_type("image/png")
                    .into(),
            ),
            |v: InputMediaVideo| v.caption("Clip"),
        )
        .photo(InputFile::bytes("same.jpg", [5, 6]))
        .build()
        .expect("mixed album");
    assert!(mixed.requires_multipart());

    let req = SendMediaGroup::new(-100_123, mixed)
        .message_thread_id(77)
        .direct_messages_topic_id(9)
        .business_connection_id("biz-42");
    assert_eq!(req.target_chat_id(), Some(-100_123));

    complete(api.execute(req)).expect("multipart album");
    let calls = transport.0.multipart_calls.lock().expect("lock");
    assert_eq!(calls.len(), 1);
    let (method, params, parts) = &calls[0];
    assert_eq!(*method, "sendMediaGroup");
    assert_eq!(params["chat_id"], -100_123);
    assert_eq!(params["message_thread_id"], 77);
    assert_eq!(params["direct_messages_topic_id"], 9);
    assert_eq!(params["business_connection_id"], "biz-42");
    assert_eq!(parts.len(), 4);
    // Unique attach names despite identical filenames ("same.jpg").
    let part_names: Vec<&str> = parts.iter().map(|(n, ..)| n.as_str()).collect();
    assert_eq!(
        part_names,
        [
            "album_part_0",
            "album_part_1",
            "album_part_2",
            "album_part_3"
        ]
    );
    assert_eq!(parts[0].2.as_deref(), Some("video/mp4"));
    assert_eq!(parts[0].3, [9, 8, 7, 6]);
    assert_eq!(parts[1].3, [1, 2]);
    assert_eq!(parts[2].3, [3, 4]);
    assert_eq!(parts[3].3, [5, 6]);
}

#[test]
fn missing_file_bad_mime_and_callback_photo_are_validated_before_transport() {
    let transport = CaptureTransport::default();
    let api = Client::new(transport.clone());

    // Missing file path fails with FileIo before transport.
    let dir = TempDir::new("missing");
    let missing = dir.path().join("does-not-exist.png");
    let err = complete(api.execute(SendPhoto::new(1, InputFile::path(&missing))))
        .expect_err("missing file");
    assert!(matches!(
        err,
        ClientError::FileIo {
            method: "sendPhoto",
            ..
        }
    ));

    // Directory path fails with FileIo before transport.
    let err = complete(api.execute(SendPhoto::new(
        1,
        InputFile::path(dir.path()).filename("dir"),
    )))
    .expect_err("directory path");
    assert!(matches!(
        err,
        ClientError::FileIo {
            method: "sendPhoto",
            ..
        }
    ));

    // Header-injection MIME types fail with InvalidRequest before transport.
    for bad_mime in [
        "",
        "image/jpeg\r\nX-Injected: yes",
        "image/jpeg; charset=utf-8",
        "image",
        "image/jpeg/extra",
        "image /jpeg",
    ] {
        let file = InputFile::bytes("ok.jpg", [1, 2, 3]).mime_type(bad_mime);
        let err = complete(api.execute(SendPhoto::new(1, file))).expect_err("bad mime");
        assert!(
            matches!(
                err,
                ClientError::InvalidRequest {
                    method: "sendPhoto",
                    ..
                }
            ),
            "mime {bad_mime:?} should fail, got {err:?}"
        );
    }

    assert!(transport.0.json_calls.lock().expect("lock").is_empty());
    assert!(transport.0.multipart_calls.lock().expect("lock").is_empty());

    // Callback-only photo upload preserves ephemeral_message_parameters without chat_id.
    let cb_photo =
        SendPhoto::for_callback("cb-9", InputFile::bytes("ok.jpg", [0, 255])).caption("Ephemeral");
    complete(api.execute(cb_photo)).expect("callback photo");
    let calls = transport.0.multipart_calls.lock().expect("lock");
    assert_eq!(calls.len(), 1);
    assert!(calls[0].1.get("chat_id").is_none());
    assert_eq!(
        calls[0].1["ephemeral_message_parameters"],
        json!({"callback_query_id": "cb-9"})
    );
}

#[test]
fn nested_sticker_upload_and_non_replayable_stream_behave_explicitly() {
    let transport = CaptureTransport::default();
    let api = Client::new(transport.clone());

    let sticker = InputSticker::new("attach://stk0", "static", vec!["🔥".to_owned()]);
    let req = CreateNewStickerSet::new(42, "pack_by_bot", "Pack", vec![sticker]).attach(
        "stk0",
        InputFile::bytes("fire.webp", [0x52, 0x49, 0x46, 0x46]).mime_type("image/webp"),
    );
    assert!(complete(api.execute(req)).expect("sticker set"));

    // One-shot reader stream succeeds once, then refuses replay with NonReplayable.
    let stream_req = SendPhoto::new(
        42,
        InputFile::reader("pipe.bin", Cursor::new(vec![10, 20, 30])),
    );
    let clone_for_retry = stream_req.clone();
    complete(api.execute(stream_req)).expect("first attempt consumes stream");
    let replay_err = complete(api.execute(clone_for_retry)).expect_err("second attempt must fail");
    assert!(matches!(
        replay_err,
        ClientError::NonReplayable {
            method: "sendPhoto",
            ..
        }
    ));
}

struct ScriptedStream {
    chunks: Vec<Result<Vec<u8>, StreamError>>,
    index: usize,
    dropped: Arc<AtomicBool>,
}

impl ByteStream for ScriptedStream {
    fn poll_next(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Vec<u8>, StreamError>>> {
        let this = self.get_mut();
        if this.index >= this.chunks.len() {
            return Poll::Ready(None);
        }
        let item = this.chunks[this.index].clone();
        this.index += 1;
        Poll::Ready(Some(item))
    }
}

impl Drop for ScriptedStream {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

struct MockDownloadTransport {
    file_path: Option<String>,
    content_length: Option<u64>,
    chunks: Vec<Result<Vec<u8>, StreamError>>,
    downloads: Arc<AtomicUsize>,
    stream_dropped: Arc<AtomicBool>,
}

impl Transport for MockDownloadTransport {
    type Error = io::Error;

    fn post_json(
        &self,
        method: &'static str,
        _: Vec<u8>,
    ) -> impl Future<Output = io::Result<Vec<u8>>> {
        assert_eq!(method, "getFile");
        let mut result = json!({"file_id": "f1", "file_unique_id": "u1"});
        if let Some(path) = &self.file_path {
            result["file_path"] = json!(path);
        }
        ready(Ok(json!({"ok": true, "result": result})
            .to_string()
            .into_bytes()))
    }
}

impl FileDownload for MockDownloadTransport {
    fn download_file(
        &self,
        _file_path: &str,
        _options: DownloadOptions,
    ) -> impl Future<Output = Result<DownloadBody, Self::Error>> + Send {
        self.downloads.fetch_add(1, Ordering::SeqCst);
        ready(Ok(DownloadBody::new(
            self.content_length,
            ScriptedStream {
                chunks: self.chunks.clone(),
                index: 0,
                dropped: self.stream_dropped.clone(),
            },
        )))
    }
}

#[test]
fn download_handles_missing_path_empty_limit_midstream_cleanup_and_bounded_chunks() {
    // 1. Missing file_path fails before download_file.
    let downloads = Arc::new(AtomicUsize::new(0));
    let api = Client::new(MockDownloadTransport {
        file_path: None,
        content_length: None,
        chunks: vec![],
        downloads: downloads.clone(),
        stream_dropped: Arc::new(AtomicBool::new(false)),
    });
    assert!(matches!(
        complete(api.download_bytes("f1")),
        Err(DownloadError::MissingFilePath { .. })
    ));
    assert_eq!(downloads.load(Ordering::SeqCst), 0);

    // 2. Empty file returns empty bytes and creates empty file on disk.
    let dir = TempDir::new("empty");
    let empty_dest = dir.path().join("empty.bin");
    let api = Client::new(MockDownloadTransport {
        file_path: Some("docs/empty.bin".to_owned()),
        content_length: Some(0),
        chunks: vec![],
        downloads: Arc::new(AtomicUsize::new(0)),
        stream_dropped: Arc::new(AtomicBool::new(false)),
    });
    assert!(
        complete(api.download_bytes("f1"))
            .expect("empty bytes")
            .is_empty()
    );
    assert_eq!(
        complete(api.download_to_file("f1", &empty_dest)).expect("empty file"),
        0
    );
    assert_eq!(fs::read(&empty_dest).expect("read empty"), b"");

    // 3. Mid-stream error deletes temporary file and leaves destination untouched.
    let err_dir = TempDir::new("midstream");
    let dest = err_dir.path().join("video.mp4");
    let dropped = Arc::new(AtomicBool::new(false));
    let api = Client::new(MockDownloadTransport {
        file_path: Some("videos/clip.mp4".to_owned()),
        content_length: Some(100),
        chunks: vec![
            Ok(vec![1, 2, 3, 4]),
            Err(StreamError::with_transient("connection reset", true)),
        ],
        downloads: Arc::new(AtomicUsize::new(0)),
        stream_dropped: dropped.clone(),
    });
    let err = complete(api.download_to_file("f1", &dest)).expect_err("mid-stream failure");
    assert!(matches!(
        err,
        DownloadError::Stream {
            transient: true,
            ..
        }
    ));
    assert!(err.source().is_none());
    assert!(
        !dest.exists(),
        "destination must not exist after mid-stream error"
    );
    assert!(
        fs::read_dir(err_dir.path())
            .expect("read dir")
            .next()
            .is_none(),
        "incomplete temp file must be removed on error"
    );
    assert!(dropped.load(Ordering::SeqCst));
}

#[test]
fn download_enforces_size_limits_and_bounded_chunks() {
    // Size limit enforced incrementally even without Content-Length.
    let api = Client::new(MockDownloadTransport {
        file_path: Some("docs/big.bin".to_owned()),
        content_length: None,
        chunks: vec![Ok(vec![0; 6]), Ok(vec![0; 6])],
        downloads: Arc::new(AtomicUsize::new(0)),
        stream_dropped: Arc::new(AtomicBool::new(false)),
    });
    let err = complete(api.download_bytes_with("f1", DownloadOptions::new().max_bytes(10)))
        .expect_err("exceeds limit");
    assert!(matches!(err, DownloadError::TooLarge { limit: 10 }));

    // 5. Large stream yields chunks strictly bounded by `chunk_size`, regardless of total file size.
    let one_mib_chunk = vec![0xAB_u8; 256 * 1024];
    let api = Client::new(MockDownloadTransport {
        file_path: Some("docs/large.bin".to_owned()),
        content_length: Some(1024 * 1024),
        chunks: vec![
            Ok(one_mib_chunk.clone()),
            Ok(one_mib_chunk.clone()),
            Ok(one_mib_chunk.clone()),
            Ok(one_mib_chunk),
        ],
        downloads: Arc::new(AtomicUsize::new(0)),
        stream_dropped: Arc::new(AtomicBool::new(false)),
    });
    let mut stream =
        complete(api.download_stream_with("f1", DownloadOptions::new().chunk_size(4096)))
            .expect("large stream");
    let mut max_chunk = 0_usize;
    let mut total = 0_usize;
    while let Some(chunk) = complete(stream.next_chunk()) {
        let bytes = chunk.expect("chunk");
        max_chunk = max_chunk.max(bytes.len());
        total += bytes.len();
    }
    assert_eq!(total, 1024 * 1024);
    assert!(max_chunk <= 4096, "peak chunk {max_chunk} exceeded 4096");
}

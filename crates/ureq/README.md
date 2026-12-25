# relega-ureq

Synchronous Telegram Bot API client for CLIs, scripts, and dedicated-thread background jobs. `execute_sync` blocks the calling thread until a response or error arrives. The crate requires `std` and system TLS. Its dependency tree contains no Tokio, reqwest, or bot core.

## Running without a runtime

In an adjacent project, a single dependency is enough.

```toml
[dependencies]
relega-ureq = { path = "../relega/crates/ureq" }
```

```rust
use relega_ureq::{client::requests::GetMe, telegram};
use std::{env, error::Error};

fn main() -> Result<(), Box<dyn Error>> {
    let api = telegram(env::var("BOT_TOKEN")?)?;
    let me = api.execute_sync(GetMe::new())?;
    println!("{}", me.first_name);
    Ok(())
}
```

The [example](examples/get_me.rs), run via `cargo run --locked -p relega-ureq --example get_me`, reads bot info without changing webhooks or sending messages. To verify without a token or external network, run `cargo relega test http`.

On the [`relega`](../../README.md) facade, the synchronous names are `telegram_sync`, `SyncTelegram`, `UreqTransport`, and `UreqError`. Both HTTP features can coexist. To exclude default `reqwest` and Tokio, set both options:

```toml
[dependencies]
relega = { path = "../relega", default-features = false, features = ["ureq"] }
```

```rust
use relega::{telegram_sync, client::{InputFile, requests::SendPhoto}};

let api = telegram_sync(token)?;
let sent = api.execute_sync(SendPhoto::new(42, InputFile::bytes("cat.jpg", bytes)))?;
```

## Configuration and limits

```rust
use relega_ureq::{Telegram, UreqTransport, client::requests::GetUpdates};
use std::time::Duration;

let transport = UreqTransport::builder(token)
    .base_url("https://bots.example.org/telegram/")
    .connect_timeout(Duration::from_secs(3))
    .timeout(Duration::from_secs(65))
    .build()?;
let api = Telegram::new(transport);
let batch = api.execute_sync(GetUpdates::new().timeout(60))?;
```

- One `GetUpdates` call returns one batch; the caller manages the offset. For an automatic loop, [`relega-tokio`](../tokio/README.md) requires an async `Execute<GetUpdates>`. The synchronous adapter spawns no hidden thread pool.
- Cloned clients share one `ureq::Agent`. The adapter explicitly selects [native TLS with system root certificates](https://docs.rs/ureq/3.6.0/ureq/tls/enum.RootCerts.html). Building on Linux requires OpenSSL development headers. Proxy auto-detection and redirects are disabled.
- Base URL, timeouts, and response size are checked under the [shared HTTP rules](../http/README.md). [Local-server tests](tests/http.rs) and [file tests](tests/files_http.rs) cover `retry_after`, memory/path/stream multipart forms, bounded downloads, disconnects without retries, and responses without `Content-Length`.
- For downloads, `download_reader_sync(file_id, DownloadOptions::default())` exposes bounded chunks. See [the file API](../client/README.md#files-albums-and-downloads) for memory and disk alternatives.
- `execute_sync` sends once. Keep blocking calls off Tokio executor threads. If you add [synchronous retries](../client/README.md#retry), account for an uncertain `sendMessage` result after a disconnect.
- Adapter errors redact the URL and token. `TRACE` logging in [ureq itself](https://docs.rs/ureq/3.6.0/ureq/#log-levels) can expose the tokenized path and request payload; disable low-level HTTP tracing in production bots.

[Transport choices and alternatives](../../docs/decisions/accepted/architecture/http-transports.md) · [Custom transport](../client/README.md#choosing-an-execution-mode)

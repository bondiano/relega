# relega-reqwest

Ready-to-use HTTP transport for the [typed client](../client/README.md). The crate can be used independently of the framework. On the `relega` facade, it is enabled by default via the `reqwest` feature.

## Sending a message

In an adjacent application outside this repository, two dependencies are enough.

```toml
[dependencies]
relega-reqwest = { path = "../relega/crates/reqwest" }
tokio = { version = "1", features = ["macros", "rt"] }
```

```rust
use relega_reqwest::{client::{Execute, requests::SendMessage}, telegram};
use std::{env, error::Error};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let api = telegram(env::var("BOT_TOKEN")?)?;
    let chat_id = env::var("CHAT_ID")?.parse::<i64>()?;
    let message = api.execute(SendMessage::new(chat_id, "Hello!")).await?;
    println!("Sent message {}", message.message_id);
    Ok(())
}
```

The [repository example](examples/send_message.rs) sends one message when run. To run checks without a token or external network, use `cargo relega test http`.

`telegram(token)` returns `Result<Telegram, TransportError>`. `Telegram` is a type alias for `Client<ReqwestTransport>`. An application creates it once per bot; clones share the connection pool. When using the facade, replace `relega_reqwest` with `relega` in imports.

## Networking and timeouts

```rust
use relega_reqwest::{ReqwestTransport, Telegram, client::{Execute, requests::GetUpdates}};
use std::time::Duration;

let transport = ReqwestTransport::builder(token)
    .base_url("https://bots.example.org/telegram/")
    .connect_timeout(Duration::from_secs(3))
    .timeout(Duration::from_secs(65))
    .build()?;
let api = Telegram::new(transport);
let updates = api.execute(GetUpdates::new().timeout(60)).await?;
```

- The default base URL is `https://api.telegram.org`. The token appears in the request path per [Bot API rules](https://core.telegram.org/bots/api#making-requests). Pass only a trusted base URL. Plain HTTP without TLS is allowed on loopback. On a self-hosted server, disable logging of full request paths.
- Connect timeout defaults to 10 seconds; total request timeout including reading the body defaults to 30 seconds. For long-polling `getUpdates`, the total deadline automatically grows to Telegram's wait timeout plus 5 seconds. An explicit timeout below that threshold fails before sending with `PollTimeout`. Cancelling the future cancels the wait.
- Method responses are capped at 16 MiB, including transfers without `Content-Length`. Override this limit with `max_response_bytes`. Uploads support memory buffers, disk paths, and streaming `ByteStream` sources for both [direct and attached parts](../client/README.md#files-albums-and-downloads), and `FileDownload` streams file downloads with bounded chunk buffers and temp-file cleanup.
- For a custom proxy, root certificates, or pool settings, pass a [`reqwest::ClientBuilder`](https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html) to `.build_with(http)`. The adapter disables redirects, automatic retries, and verbose wire logging. When configuring a custom `read_timeout`, account for long-polling waits.
- By default, [native-tls](https://docs.rs/native-tls/latest/native_tls/) uses the system TLS stack. On Linux, OpenSSL and its development headers are required. [Async reqwest](https://docs.rs/reqwest/0.13.5/reqwest/) runs on Tokio. When building a runtime manually, enable both timer and I/O drivers via [`enable_all()`](https://docs.rs/tokio/latest/tokio/runtime/struct.Builder.html#method.enable_all). Outside a Tokio context, requests return `MissingRuntime`. Context detection does not verify whether both drivers are enabled.

## Errors and swapping the transport

On HTTP 400 or 429 with a Telegram error body, the shared client returns `ClientError::Telegram` with `parameters`. Gateway HTML with status 502 yields `ClientError::Transport { cause: TransportError::Status(502), .. }`. The [disconnect test](tests/http.rs) checks that the adapter sends `sendMessage` once and reports `Outcome::Unknown` if the response is lost. For optional retries, see the [client policy](../client/README.md#retry).

A plugin can require only `A: Execute<SendMessage>`. To replace the HTTP library, implement [`Transport`](../client/src/lib.rs) and pass it to `Client::new`. To use a different runtime, depend on `relega-client` directly or disable the facade's default features. See [boundary choices and alternatives](../../docs/architecture.md#http-and-runtime).

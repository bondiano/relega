//! Exercise the client without HTTP, task spawning or a runtime.

use std::{
    cell::Cell,
    future::ready,
    io,
    pin::pin,
    rc::Rc,
    task::{Context, Poll, Waker},
};

use relega_telegram_client::requests::{GetMe, GetUpdates, SetChatPhoto};
use relega_telegram_client::{
    Client, ClientError, Execute, InputFile, LocalTransport, Multipart, SyncTransport, Transport,
};

fn complete<T>(future: impl Future<Output = T>) -> T {
    let Poll::Ready(value) = pin!(future).poll(&mut Context::from_waker(Waker::noop())) else {
        panic!("this mock has no pending I/O")
    };
    value
}

struct BrokenBatch;

impl Transport for BrokenBatch {
    type Error = io::Error;

    fn post_json(&self, _: &'static str, _: Vec<u8>) -> impl Future<Output = io::Result<Vec<u8>>> {
        ready(Ok(br#"{"ok":true,"result":[
            {"update_id":41},
            {"update_id":43,"message":"private payload"},
            {"update_id":44}
        ]}"#
        .to_vec()))
    }
}

#[test]
fn bad_update_identifies_the_item_without_returning_user_data() {
    let client = Client::new(BrokenBatch);
    let error = complete(client.execute(GetUpdates::new())).expect_err("invalid message");
    assert!(matches!(
        error,
        ClientError::Decode {
            method: "getUpdates",
            ..
        }
    ));
    assert!(error.to_string().contains("result[1]"));
    assert!(!format!("{error:?}").contains("private payload"));

    let other = complete(client.execute(GetMe::new())).expect_err("not a BotFullInfo");
    assert!(!other.to_string().contains("result["));
}

struct Probe(Rc<Cell<usize>>);

impl SyncTransport for Probe {
    type Error = io::Error;

    fn post_json(&self, method: &'static str, body: Vec<u8>) -> io::Result<Vec<u8>> {
        self.0.update(|n| n + 1);
        match method {
            "getMe" => {
                assert_eq!(body, b"{}");
                Ok(br#"{"ok":true,"result":{"id":12,"is_bot":true,"first_name":"Demo","can_join_groups":true,"can_read_all_group_messages":false,"supports_guest_queries":false,"supports_inline_queries":false,"needs_inline_query_location":false,"can_connect_to_business":false,"has_main_web_app":false,"has_topics_enabled":false,"allows_users_to_create_topics":false,"has_topic_sidebar":false,"can_manage_bots":false,"supports_join_request_queries":false}}"#.to_vec())
            }
            "getUpdates" => Ok(br#"{"ok":false,"error_code":429,"description":"Busy","parameters":{"retry_after":7}}"#.to_vec()),
            _ => panic!("unexpected call {method}"),
        }
    }

    fn post_multipart(&self, method: &'static str, form: Multipart) -> Option<io::Result<Vec<u8>>> {
        self.0.update(|n| n + 1);
        assert_eq!(method, "setChatPhoto");
        assert_eq!(form.parameters, br#"{"chat_id":7}"#);
        assert_eq!(
            form.files,
            [("photo".into(), InputFile::bytes("cat.jpg", [0, 255]))]
        );
        Some(Ok(br#"{"ok":true,"result":true}"#.to_vec()))
    }
}

impl LocalTransport for Probe {
    type Error = io::Error;

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = io::Result<Vec<u8>>> {
        ready(SyncTransport::post_json(self, method, body))
    }

    fn post_multipart(
        &self,
        method: &'static str,
        form: Multipart,
    ) -> Option<impl Future<Output = io::Result<Vec<u8>>>> {
        Some(
            async move { SyncTransport::post_multipart(self, method, form).expect("upload support") },
        )
    }
}

#[test]
fn sync_and_local_clients_share_typed_results_uploads_validation_and_telegram_errors() {
    let calls = Rc::new(Cell::new(0));
    let api = Client::new(Probe(Rc::clone(&calls)));
    let user = api.execute_sync(GetMe::new()).expect("sync result");
    assert_eq!(user.first_name, "Demo");
    assert_eq!(
        user,
        complete(api.execute_local(GetMe::new())).expect("local result")
    );

    let photo = || SetChatPhoto::new(7, InputFile::bytes("cat.jpg", [0, 255]));
    assert!(api.execute_sync(photo()).expect("sync upload"));
    assert!(complete(api.execute_local(photo())).expect("local upload"));

    for result in [
        api.execute_sync(GetUpdates::new()),
        complete(api.execute_local(GetUpdates::new())),
    ] {
        assert!(matches!(result, Err(ClientError::Telegram {
            code: 429, parameters: Some(p), ..
        }) if p.retry_after == Some(7)));
    }

    let invalid = || SetChatPhoto::new(7, InputFile::bytes("bad\nname", []));
    for result in [
        api.execute_sync(invalid()),
        complete(api.execute_local(invalid())),
    ] {
        assert!(matches!(result, Err(ClientError::InvalidRequest { .. })));
    }
    assert_eq!(calls.get(), 6);
}

struct JsonOnly;

impl SyncTransport for JsonOnly {
    type Error = io::Error;

    fn post_json(&self, _: &'static str, _: Vec<u8>) -> io::Result<Vec<u8>> {
        Err(io::Error::other("private URL"))
    }
}

impl LocalTransport for JsonOnly {
    type Error = io::Error;

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = io::Result<Vec<u8>>> {
        ready(SyncTransport::post_json(self, method, body))
    }
}

#[test]
fn json_only_transports_decline_uploads_and_hide_raw_errors_by_default() {
    let api = Client::new(JsonOnly);
    let photo = || SetChatPhoto::new(7, InputFile::bytes("cat.jpg", [255]));
    for result in [
        api.execute_sync(photo()),
        complete(api.execute_local(photo())),
    ] {
        assert!(matches!(
            result,
            Err(ClientError::MultipartUnsupported { .. })
        ));
    }
    for result in [
        api.execute_sync(GetMe::new()),
        complete(api.execute_local(GetMe::new())),
    ] {
        let error = result.expect_err("transport error");
        assert!(matches!(error, ClientError::Transport { .. }));
        assert!(!format!("{error} {error:?}").contains("private URL"));
    }
}

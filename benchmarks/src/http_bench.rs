//! `I10-http`: real loopback HTTP/1.1 keep-alive benchmarks over `hyper` comparing:
//! 1. Stateless `PathRouter` dispatch (`/api/v1/users/{id}/orders/{oid}`).
//! 2. `relega-tokio::Registry` (Scheduled Worker-Pool): O(1) `session_latest` reads and
//!    stateful `ask` actor writes.
//! 3. `relega-tokio::LocalRegistry` (thread-per-core) with per-core `SO_REUSEPORT` `hyper`
//!    listeners running directly inside each core's `!Send` Tokio `LocalSet`.

use std::convert::Infallible;
use std::future::{Future, ready};
use std::net::{Ipv4Addr, SocketAddr};
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use http::header::HOST;
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Incoming};
use hyper::client::conn::http1 as client_http1;
use hyper::server::conn::http1 as server_http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use relega_core::bot::{Bot, Change, Context, Plugin, Program as _};
use relega_core::router::PathRouter;
use relega_tokio::{LocalRegistry, Registry};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::Notify;
use tokio::task::{JoinSet, spawn_local};
use tokio::time::sleep;

use crate::stats::InternalBenchRow;

#[derive(Clone, Copy)]
struct CounterReq {
    key: u64,
    delta: u64,
}

struct HttpCounterPlugin;

impl Plugin<u64, Infallible, (), CounterReq, u64> for HttpCounterPlugin {
    fn handle(
        &self,
        ctx: Context<'_, u64, (), CounterReq>,
    ) -> impl Future<Output = Result<Change<u64, u64>, Infallible>> + Send {
        let next = ctx.session.wrapping_add(ctx.update.delta);
        ready(Ok(Change::SetAndReply(next, next)))
    }
}

/// Run the `I10-http` loopback benchmark group.
pub async fn bench_i10_http_loopback(quick: bool) -> Vec<InternalBenchRow> {
    let total_reqs = if quick { 2_000 } else { 40_000 };
    let conns = if quick { 4 } else { 16 };
    vec![
        bench_stateless_path_router(total_reqs, conns).await,
        bench_worker_pool_read(total_reqs, conns).await,
        bench_worker_pool_write(total_reqs, conns).await,
        bench_local_registry_reuseport_write(total_reqs, conns).await,
    ]
}

async fn run_http1_keepalive_load(
    addr: SocketAddr,
    method: Method,
    total_reqs: usize,
    conns: usize,
    path_for_idx: impl Fn(usize) -> String + Send + Sync + 'static,
) -> Duration {
    let path_fn = Arc::new(path_for_idx);
    let host = addr.to_string();
    let per_conn = (total_reqs / conns).max(1);
    let rem = total_reqs % conns;

    let mut clients = Vec::with_capacity(conns);
    for _ in 0..conns {
        let stream = TcpStream::connect(addr).await.expect("connect loopback");
        let _ = stream.set_nodelay(true);
        let (sender, conn) = client_http1::handshake(TokioIo::new(stream))
            .await
            .expect("http1 client handshake");
        let driver = tokio::spawn(async move {
            let _ = conn.await;
        });
        clients.push((sender, driver));
    }

    let started = Instant::now();
    let mut set = JoinSet::new();
    for (idx, (mut sender, driver)) in clients.into_iter().enumerate() {
        let count = per_conn + usize::from(idx < rem);
        let host = host.clone();
        let method = method.clone();
        let path_fn = Arc::clone(&path_fn);
        set.spawn(async move {
            let base = idx * per_conn;
            for i in 0..count {
                let uri = path_fn(base + i);
                let req = Request::builder()
                    .method(method.clone())
                    .uri(uri)
                    .header(HOST, &host)
                    .body(Full::new(Bytes::new()))
                    .expect("build request");
                let resp = sender.send_request(req).await.expect("http1 send");
                assert_eq!(resp.status(), StatusCode::OK);
                let _ = resp.into_body().collect().await.expect("collect body");
            }
            drop(sender);
            let _ = driver.await;
        });
    }
    while let Some(res) = set.join_next().await {
        res.expect("client task ok");
    }
    started.elapsed()
}

fn ok_text(body: impl Into<Bytes>) -> Response<Full<Bytes>> {
    Response::builder()
        .status(StatusCode::OK)
        .body(Full::new(body.into()))
        .expect("ok response")
}

async fn bench_stateless_path_router(total_reqs: usize, conns: usize) -> InternalBenchRow {
    let mut router = PathRouter::new();
    for i in 0..63_u16 {
        router
            .insert(&format!("/api/v1/resource{i:02}/{{id}}"), i)
            .expect("insert route");
    }
    router
        .insert("/api/v1/users/{id}/orders/{oid}", 99_u16)
        .expect("insert target route");
    let router = Arc::new(router);

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let stop = Arc::new(Notify::new());
    let stop_srv = Arc::clone(&stop);

    let srv = tokio::spawn(async move {
        loop {
            tokio::select! {
                () = stop_srv.notified() => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { break };
                    let _ = stream.set_nodelay(true);
                    let router = Arc::clone(&router);
                    tokio::spawn(async move {
                        let _ = server_http1::Builder::new()
                            .keep_alive(true)
                            .serve_connection(
                                TokioIo::new(stream),
                                service_fn(move |req: Request<Incoming>| {
                                    let router = Arc::clone(&router);
                                    async move {
                                        let path = req.uri().path();
                                        let body = if let Some((_val, params)) =
                                            router.match_path(path)
                                        {
                                            let oid = params.get("oid").unwrap_or("0");
                                            Bytes::copy_from_slice(oid.as_bytes())
                                        } else {
                                            Bytes::from_static(b"miss")
                                        };
                                        Ok::<_, Infallible>(ok_text(body))
                                    }
                                }),
                            )
                            .await;
                    });
                }
            }
        }
    });

    let elapsed = run_http1_keepalive_load(addr, Method::GET, total_reqs, conns, |i| {
        format!("/api/v1/users/{}/orders/{}", i % 512, i)
    })
    .await;
    stop.notify_waiters();
    let _ = srv.await;

    InternalBenchRow::new(
        "I10-http",
        format!("hyper HTTP/1.1 keep-alive stateless PathRouter ({conns} conns)"),
        total_reqs,
        to_ns_per_op(elapsed, total_reqs),
        "64-route radix PathRouter + param extraction over localhost TCP",
    )
}

async fn bench_worker_pool_read(total_reqs: usize, conns: usize) -> InternalBenchRow {
    let actors = Registry::keyed(
        Bot::new(()).plugin(HttpCounterPlugin),
        || 1_u64,
        |req: &CounterReq| Some(req.key),
    )
    .max_actors(2_048)
    .max_in_flight(4_096)
    .start()
    .expect("start registry");

    for k in 0..512_u64 {
        let _ = actors
            .ask(CounterReq { key: k, delta: 1 })
            .await
            .expect("warm");
    }

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let stop = Arc::new(Notify::new());
    let stop_srv = Arc::clone(&stop);
    let srv_actors = actors.clone();

    let srv = tokio::spawn(async move {
        loop {
            tokio::select! {
                () = stop_srv.notified() => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { break };
                    let _ = stream.set_nodelay(true);
                    let actors = srv_actors.clone();
                    tokio::spawn(async move {
                        let _ = server_http1::Builder::new()
                            .keep_alive(true)
                            .serve_connection(
                                TokioIo::new(stream),
                                service_fn(move |req: Request<Incoming>| {
                                    let actors = actors.clone();
                                    async move {
                                        let id = parse_counter_id(req.uri().path());
                                        let val = actors.session_latest(&id).map_or(0, |v| *v);
                                        Ok::<_, Infallible>(ok_text(val.to_string()))
                                    }
                                }),
                            )
                            .await;
                    });
                }
            }
        }
    });

    let elapsed = run_http1_keepalive_load(addr, Method::GET, total_reqs, conns, |i| {
        format!("/counter/{}", i % 512)
    })
    .await;
    stop.notify_waiters();
    let _ = srv.await;
    let _ = actors.shutdown(Duration::from_secs(5)).await;

    InternalBenchRow::new(
        "I10-http",
        format!("hyper HTTP/1.1 Registry::session_latest read ({conns} conns)"),
        total_reqs,
        to_ns_per_op(elapsed, total_reqs),
        "O(1) RwLock read-fast-path snapshot (512 warm keys)",
    )
}

async fn bench_worker_pool_write(total_reqs: usize, conns: usize) -> InternalBenchRow {
    let actors = Registry::keyed(
        Bot::new(()).plugin(HttpCounterPlugin),
        || 0_u64,
        |req: &CounterReq| Some(req.key),
    )
    .max_actors(2_048)
    .max_in_flight(4_096)
    .start()
    .expect("start registry");

    for k in 0..512_u64 {
        let _ = actors
            .ask(CounterReq { key: k, delta: 1 })
            .await
            .expect("warm");
    }

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let stop = Arc::new(Notify::new());
    let stop_srv = Arc::clone(&stop);
    let srv_actors = actors.clone();

    let srv = tokio::spawn(async move {
        loop {
            tokio::select! {
                () = stop_srv.notified() => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { break };
                    let _ = stream.set_nodelay(true);
                    let actors = srv_actors.clone();
                    tokio::spawn(async move {
                        let _ = server_http1::Builder::new()
                            .keep_alive(true)
                            .serve_connection(
                                TokioIo::new(stream),
                                service_fn(move |req: Request<Incoming>| {
                                    let actors = actors.clone();
                                    async move {
                                        let id = parse_counter_id(req.uri().path());
                                        let val = actors
                                            .ask(CounterReq { key: id, delta: 1 })
                                            .await
                                            .unwrap_or(0);
                                        Ok::<_, Infallible>(ok_text(val.to_string()))
                                    }
                                }),
                            )
                            .await;
                    });
                }
            }
        }
    });

    let elapsed = run_http1_keepalive_load(addr, Method::POST, total_reqs, conns, |i| {
        format!("/counter/{}", i % 512)
    })
    .await;
    stop.notify_waiters();
    let _ = srv.await;
    let _ = actors.shutdown(Duration::from_secs(5)).await;

    InternalBenchRow::new(
        "I10-http",
        format!("hyper HTTP/1.1 Registry Worker-Pool ask write ({conns} conns)"),
        total_reqs,
        to_ns_per_op(elapsed, total_reqs),
        "stateful per-key actor mutation over Worker-Pool (512 warm keys)",
    )
}

fn bind_reuseport_listener(addr: SocketAddr) -> TcpListener {
    let sock = TcpSocket::new_v4().expect("tcp v4 socket");
    sock.set_reuseaddr(true).expect("reuseaddr");
    #[cfg(all(unix, not(target_os = "solaris"), not(target_os = "illumos")))]
    sock.set_reuseport(true).expect("reuseport");
    sock.bind(addr).expect("bind reuseport");
    sock.listen(1_024).expect("listen reuseport")
}

async fn bench_local_registry_reuseport_write(total_reqs: usize, conns: usize) -> InternalBenchRow {
    let cores = thread::available_parallelism()
        .map_or(2, NonZeroUsize::get)
        .clamp(2, 4);

    // Reserve an ephemeral port with SO_REUSEPORT so every core binds the same SocketAddr.
    #[cfg(all(unix, not(target_os = "solaris"), not(target_os = "illumos")))]
    let (probe_guard, bind_addr) = {
        let probe = bind_reuseport_listener(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)));
        let addr = probe.local_addr().expect("probe addr");
        (Some(probe), addr)
    };
    #[cfg(not(all(unix, not(target_os = "solaris"), not(target_os = "illumos"))))]
    let (probe_guard, bind_addr): (Option<TcpListener>, SocketAddr) = {
        let probe = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("probe bind");
        let addr = probe.local_addr().expect("probe addr");
        drop(probe);
        (None, addr)
    };

    let ready_cores = Arc::new(AtomicUsize::new(0));
    let ready_clone = Arc::clone(&ready_cores);

    let actors = LocalRegistry::from_program(
        Bot::new(()).plugin(HttpCounterPlugin),
        |_key: &u64| 0_u64,
        |req: &CounterReq| Some(req.key),
    )
    .cores(cores)
    .with_core_task(move |core_id, handle| {
        let ready_cores = Arc::clone(&ready_clone);
        async move {
            #[cfg(not(all(unix, not(target_os = "solaris"), not(target_os = "illumos"))))]
            if core_id > 0 {
                ready_cores.fetch_add(1, Ordering::Release);
                return;
            }
            let _ = core_id;
            let listener = bind_reuseport_listener(bind_addr);
            ready_cores.fetch_add(1, Ordering::Release);

            while !handle.is_closed() {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let _ = stream.set_nodelay(true);
                let h = handle.clone();
                spawn_local(async move {
                    let _ = server_http1::Builder::new()
                        .keep_alive(true)
                        .serve_connection(
                            TokioIo::new(stream),
                            service_fn(move |req: Request<Incoming>| {
                                let h = h.clone();
                                async move {
                                    let id = parse_counter_id(req.uri().path());
                                    let val =
                                        h.ask(CounterReq { key: id, delta: 1 }).await.unwrap_or(0);
                                    Ok::<_, Infallible>(ok_text(val.to_string()))
                                }
                            }),
                        )
                        .await;
                });
            }
        }
    })
    .start()
    .expect("start local registry");

    // Wait until every core's SO_REUSEPORT listener is bound before dropping the probe socket.
    while ready_cores.load(Ordering::Acquire) < cores {
        sleep(Duration::from_millis(2)).await;
    }
    drop(probe_guard);

    for k in 0..512_u64 {
        let _ = actors
            .ask(CounterReq { key: k, delta: 1 })
            .await
            .expect("warm local");
    }

    let elapsed = run_http1_keepalive_load(bind_addr, Method::POST, total_reqs, conns, |i| {
        format!("/counter/{}", i % 512)
    })
    .await;
    let _ = actors.shutdown(Duration::from_secs(5)).await;

    InternalBenchRow::new(
        "I10-http",
        format!("hyper HTTP/1.1 LocalRegistry SO_REUSEPORT ({cores} cores, {conns} conns)"),
        total_reqs,
        to_ns_per_op(elapsed, total_reqs),
        "thread-per-core LocalSet listeners + zero-lock intra-core dispatch",
    )
}

fn parse_counter_id(path: &str) -> u64 {
    path.rsplit('/')
        .next()
        .and_then(|seg| seg.parse::<u64>().ok())
        .unwrap_or(0)
}

#[expect(clippy::cast_precision_loss, reason = "benchmark ns/op calculation")]
fn to_ns_per_op(elapsed: Duration, ops: usize) -> f64 {
    if ops == 0 {
        return 0.0;
    }
    elapsed.as_secs_f64() * 1e9 / (ops as f64)
}

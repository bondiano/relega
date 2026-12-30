//! Embedded WebAssembly / WASI [`SandboxBackend`] powered by `wasmtime` and `wasmtime-wasi`.
//!
//! Executes WASI Preview 1 core modules (`_start`) and WASI Preview 2 CLI components
//! (`wasi:cli/run`) with:
//! - deterministic instruction fuel caps (`policy.max_fuel`),
//! - hard linear memory caps (`StoreLimitsBuilder::memory_size`),
//! - epoch-based wall-clock timeout interruption (`policy.timeout`),
//! - bounded in-memory `stdin` / `stdout` / `stderr` pipes (`policy.max_output_bytes`),
//! - zero ambient host filesystem or network access (explicit preopened directories only).

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use tokio::task::spawn_blocking;
use tokio::time::sleep;
use wasmtime::component::{Component, Linker as ComponentLinker, ResourceTable};
use wasmtime::{
    Config, Engine, Error as WasmtimeError, Linker, Module, Store, StoreLimits, StoreLimitsBuilder,
    Trap,
};
use wasmtime_wasi::p1::{self, WasiP1Ctx};
use wasmtime_wasi::p2::bindings::sync::Command;
use wasmtime_wasi::p2::pipe::{MemoryInputPipe, MemoryOutputPipe};
use wasmtime_wasi::{FsPerms, I32Exit, WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView, p2};

use crate::policy::{
    MountMode, NetworkPolicy, SandboxBackend, SandboxError, SandboxFuture, SandboxRequest,
    SandboxResult,
};

struct WasmP1State {
    wasi: WasiP1Ctx,
    limits: StoreLimits,
}

struct WasmP2State {
    wasi: WasiCtx,
    table: ResourceTable,
    limits: StoreLimits,
}

impl WasiView for WasmP2State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

/// Embedded `wasmtime` WASI Preview 1 & Preview 2 [`SandboxBackend`].
#[derive(Clone)]
pub struct WasmSandbox {
    engine: Engine,
}

impl fmt::Debug for WasmSandbox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WasmSandbox").finish_non_exhaustive()
    }
}

impl WasmSandbox {
    /// Construct a new [`WasmSandbox`] with fuel metering, epoch interruption, and component model
    /// support enabled.
    ///
    /// # Errors
    /// Returns [`SandboxError::Execution`] if the `wasmtime::Engine` fails to initialize.
    pub fn new() -> Result<Self, SandboxError> {
        let mut cfg = Config::new();
        cfg.consume_fuel(true);
        cfg.epoch_interruption(true);
        cfg.wasm_component_model(true);
        let engine = Engine::new(&cfg)
            .map_err(|e| SandboxError::Execution(format!("wasmtime engine init failed: {e}")))?;
        Ok(Self { engine })
    }
}

impl SandboxBackend for WasmSandbox {
    fn backend_name(&self) -> &'static str {
        "wasmtime"
    }

    fn execute(
        &self,
        request: SandboxRequest,
    ) -> SandboxFuture<'_, Result<SandboxResult, SandboxError>> {
        Box::pin(async move {
            request.policy.validate()?;
            if request.policy.network != NetworkPolicy::Disabled {
                return Err(SandboxError::InvalidPolicy(String::from(
                    "WasmSandbox enforces strict offline execution (network must be Disabled)",
                )));
            }
            let wasm_bytes = request.wasm_module.clone().ok_or_else(|| {
                SandboxError::InvalidRequest(String::from(
                    "WasmSandbox requires `request.wasm_module` bytes (.wasm or .wat)",
                ))
            })?;

            let engine = self.engine.clone();
            let timeout = request.policy.timeout;
            let done = Arc::new(AtomicBool::new(false));
            let done_timer = Arc::clone(&done);
            let engine_timer = engine.clone();
            let timed_out_flag = Arc::new(AtomicBool::new(false));
            let timed_out_timer = Arc::clone(&timed_out_flag);

            let timer_handle = tokio::spawn(async move {
                sleep(timeout).await;
                if !done_timer.load(Ordering::SeqCst) {
                    timed_out_timer.store(true, Ordering::SeqCst);
                    engine_timer.increment_epoch();
                }
            });

            let exec_result = spawn_blocking(move || {
                execute_wasm_sync(&engine, &wasm_bytes, &request, &timed_out_flag)
            })
            .await;

            done.store(true, Ordering::SeqCst);
            timer_handle.abort();

            exec_result
                .map_err(|e| SandboxError::Execution(format!("wasm worker task failed: {e}")))?
        })
    }
}

fn execute_wasm_sync(
    engine: &Engine,
    wasm_bytes: &[u8],
    request: &SandboxRequest,
    timed_out_flag: &AtomicBool,
) -> Result<SandboxResult, SandboxError> {
    let started = Instant::now();
    let max_out = request.policy.max_output_bytes;
    let stdout_pipe = MemoryOutputPipe::new(max_out);
    let stderr_pipe = MemoryOutputPipe::new(max_out);

    let mut builder = WasiCtxBuilder::new();
    builder
        .stdin(MemoryInputPipe::new(request.stdin.clone()))
        .stdout(stdout_pipe.clone())
        .stderr(stderr_pipe.clone());

    if !request.command.is_empty() {
        builder.args(&request.command);
    }
    for (k, v) in &request.env {
        builder.env(k, v);
    }
    for mount in &request.policy.mounts {
        let perms = match mount.mode {
            MountMode::ReadOnly => FsPerms::ReadOnly,
            MountMode::ReadWrite => FsPerms::ReadWrite,
        };
        builder
            .preopened_dir(&mount.host_path, &mount.guest_path, perms)
            .map_err(|e| {
                SandboxError::InvalidPolicy(format!(
                    "failed to preopen `{}` -> `{}`: {e}",
                    mount.host_path.display(),
                    mount.guest_path
                ))
            })?;
    }

    let mem_cap = usize::try_from(request.policy.max_memory_bytes).unwrap_or(usize::MAX);
    let limits = StoreLimitsBuilder::new()
        .memory_size(mem_cap)
        .instances(4)
        .tables(8)
        .build();

    let is_component = is_wasm_component_binary(wasm_bytes);
    let (exit_code, fuel_remaining, exec_err) = if is_component {
        run_wasi_p2_component(engine, wasm_bytes, builder.build(), limits, request)
    } else {
        run_wasi_p1_module(engine, wasm_bytes, builder.build_p1(), limits, request)
    }?;

    let timed_out = timed_out_flag.load(Ordering::SeqCst);
    let fuel_consumed = request
        .policy
        .max_fuel
        .checked_sub(fuel_remaining)
        .unwrap_or(request.policy.max_fuel);
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

    if let Some(err) = exec_err {
        if timed_out {
            return Ok(SandboxResult {
                exit_code: -1,
                stdout: stdout_pipe.contents().to_vec(),
                stderr: stderr_pipe.contents().to_vec(),
                stdout_truncated: stdout_pipe.contents().len() >= max_out,
                stderr_truncated: stderr_pipe.contents().len() >= max_out,
                timed_out: true,
                fuel_consumed: Some(fuel_consumed),
                duration_ms,
            });
        }
        return Err(err);
    }

    let stdout = stdout_pipe.contents().to_vec();
    let stderr = stderr_pipe.contents().to_vec();
    let stdout_truncated = stdout.len() >= max_out;
    let stderr_truncated = stderr.len() >= max_out;

    Ok(SandboxResult {
        exit_code,
        stdout,
        stderr,
        stdout_truncated,
        stderr_truncated,
        timed_out,
        fuel_consumed: Some(fuel_consumed),
        duration_ms,
    })
}

fn is_wasm_component_binary(bytes: &[u8]) -> bool {
    // Component binary header: `\0asm` followed by version `0x0d, 0x00, 0x01, 0x00` (layer 1).
    bytes.len() >= 8 && bytes[0..4] == *b"\0asm" && bytes[4] == 0x0d && bytes[5] == 0x00
}

fn run_wasi_p1_module(
    engine: &Engine,
    wasm_bytes: &[u8],
    wasi: WasiP1Ctx,
    limits: StoreLimits,
    request: &SandboxRequest,
) -> Result<(i32, u64, Option<SandboxError>), SandboxError> {
    let module = Module::new(engine, wasm_bytes)
        .map_err(|e| SandboxError::InvalidRequest(format!("invalid WASM/WAT module: {e}")))?;
    let mut linker: Linker<WasmP1State> = Linker::new(engine);
    p1::add_to_linker_sync(&mut linker, |state: &mut WasmP1State| &mut state.wasi)
        .map_err(|e| SandboxError::Execution(format!("WASI p1 linker failed: {e}")))?;

    let mut store = Store::new(engine, WasmP1State { wasi, limits });
    store.limiter(|state| &mut state.limits);
    store
        .set_fuel(request.policy.max_fuel)
        .map_err(|e| SandboxError::Execution(format!("set_fuel failed: {e}")))?;
    store.set_epoch_deadline(1);

    let instance = match linker.instantiate(&mut store, &module) {
        Ok(inst) => inst,
        Err(err) => {
            let rem = store.get_fuel().unwrap_or(0);
            return Ok((-1, rem, Some(classify_wasmtime_err(&err))));
        }
    };
    let start_fn = instance
        .get_typed_func::<(), ()>(&mut store, "_start")
        .map_err(|e| {
            SandboxError::InvalidRequest(format!("WASI p1 module missing `_start` export: {e}"))
        })?;

    match start_fn.call(&mut store, ()) {
        Ok(()) => Ok((0, store.get_fuel().unwrap_or(0), None)),
        Err(err) => {
            let rem = store.get_fuel().unwrap_or(0);
            if let Some(exit) = err.downcast_ref::<I32Exit>() {
                Ok((exit.0, rem, None))
            } else {
                Ok((-1, rem, Some(classify_wasmtime_err(&err))))
            }
        }
    }
}

fn run_wasi_p2_component(
    engine: &Engine,
    wasm_bytes: &[u8],
    wasi: WasiCtx,
    limits: StoreLimits,
    request: &SandboxRequest,
) -> Result<(i32, u64, Option<SandboxError>), SandboxError> {
    let component = Component::new(engine, wasm_bytes)
        .map_err(|e| SandboxError::InvalidRequest(format!("invalid WASI p2 component: {e}")))?;
    let mut linker: ComponentLinker<WasmP2State> = ComponentLinker::new(engine);
    p2::add_to_linker_sync(&mut linker)
        .map_err(|e| SandboxError::Execution(format!("WASI p2 linker failed: {e}")))?;

    let mut store = Store::new(
        engine,
        WasmP2State {
            wasi,
            table: ResourceTable::new(),
            limits,
        },
    );
    store.limiter(|state| &mut state.limits);
    store
        .set_fuel(request.policy.max_fuel)
        .map_err(|e| SandboxError::Execution(format!("set_fuel failed: {e}")))?;
    store.set_epoch_deadline(1);

    let command = match Command::instantiate(&mut store, &component, &linker) {
        Ok(cmd) => cmd,
        Err(err) => {
            let rem = store.get_fuel().unwrap_or(0);
            return Ok((-1, rem, Some(classify_wasmtime_err(&err))));
        }
    };

    match command.wasi_cli_run().call_run(&mut store) {
        Ok(Ok(())) => Ok((0, store.get_fuel().unwrap_or(0), None)),
        Ok(Err(())) => Ok((1, store.get_fuel().unwrap_or(0), None)),
        Err(err) => {
            let rem = store.get_fuel().unwrap_or(0);
            if let Some(exit) = err.downcast_ref::<I32Exit>() {
                Ok((exit.0, rem, None))
            } else {
                Ok((-1, rem, Some(classify_wasmtime_err(&err))))
            }
        }
    }
}

fn classify_wasmtime_err(err: &WasmtimeError) -> SandboxError {
    if let Some(trap) = err.downcast_ref::<Trap>()
        && matches!(trap, Trap::OutOfFuel | Trap::Interrupt)
    {
        return SandboxError::ResourceLimit(format!("wasm trap: {trap}"));
    }
    let msg = err.to_string();
    if msg.contains("fuel") || msg.contains("memory") || msg.contains("resource limiter") {
        SandboxError::ResourceLimit(msg)
    } else {
        SandboxError::Execution(msg)
    }
}

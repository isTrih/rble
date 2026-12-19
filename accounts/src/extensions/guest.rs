//! ABI 1. Guest pointers are offsets into a fresh limited linear memory.
//! No WASI, clocks, threads, network, file handles or raw host pointers.
use crate::{Error, Result};
use serde::Deserialize;
use serde_json::Value;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    sync::{Mutex, Semaphore},
    time::timeout,
};
use wasmtime::{Caller, Config, Engine, Linker, Module, Store, StoreLimits, StoreLimitsBuilder};

pub(super) const MAX_MODULE: usize = 1024 * 1024;
const MEMORY: usize = 8 * 1024 * 1024;
const FUEL: u64 = 2_000_000;
const INPUT: usize = 96 * 1024;
const OUTPUT: usize = 32 * 1024;
const MAX_COMMANDS: usize = 12;
const INVALID: Error = Error::bad("plugin_invalid");
const BAD_RETURN: Error = Error::bad("plugin_output");
const TIMEOUT: Error = Error::bad("plugin_timeout");

// Keep headroom for Argon2, TLS and the voice bridge even with many
// independent hooks. Queue time counts towards the same invocation deadline.
#[derive(Clone)]
pub(super) struct Slots(Arc<Semaphore>);
impl Default for Slots {
    fn default() -> Self {
        Self(Arc::new(Semaphore::new(2)))
    }
}

pub(super) struct Program {
    slots: Slots,
    engine: Engine,
    module: Module,
    lane: Arc<Mutex<()>>,
}
struct Host {
    limits: StoreLimits,
    remaining: usize,
    commands: Vec<Value>,
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Output {
    pub allow: Option<bool>,
    pub settings: Option<Value>,
    #[serde(skip)]
    pub commands: Vec<Value>,
}
pub(super) struct Invocation {
    pub output: Output,
    pub fuel: u64,
    pub micros: u64,
}

/// Limit compile cost before passing an admin-selected module to Cranelift.
/// Wasmtime validates types, section order, imports and bytecode again.
fn preflight(bytes: &[u8]) -> Result<()> {
    use wasmparser::Payload;
    if !(8..=MAX_MODULE).contains(&bytes.len()) {
        return Err(INVALID);
    }
    let mut locals = 0u64;
    for payload in wasmparser::Parser::new(0).parse_all(bytes) {
        match payload.map_err(|_| INVALID)? {
            Payload::Version {
                encoding: wasmparser::Encoding::Component,
                ..
            }
            | Payload::StartSection { .. } => return Err(INVALID),
            Payload::CodeSectionStart { count, size, .. } if count > 2048 || size > 256 * 1024 => {
                return Err(INVALID);
            }
            Payload::TypeSection(types) => {
                if types.count() > 2048 {
                    return Err(INVALID);
                }
                for ty in types.into_iter_err_on_gc_types() {
                    let ty = ty.map_err(|_| INVALID)?;
                    if ty.params().len() > 64 || ty.results().len() > 8 {
                        return Err(INVALID);
                    }
                }
            }
            Payload::ImportSection(imports) if imports.count() > 1 => return Err(INVALID),
            Payload::GlobalSection(globals) if globals.count() > 512 => return Err(INVALID),
            Payload::ExportSection(exports) if exports.count() > 128 => return Err(INVALID),
            Payload::DataSection(data) if data.count() > 1024 => return Err(INVALID),
            Payload::ElementSection(elements) if elements.count() > 256 => return Err(INVALID),
            Payload::CodeSectionEntry(body) => {
                if body.range().len() > 32768 {
                    return Err(INVALID);
                }
                let mut count = 0u64;
                for row in body.get_locals_reader().map_err(|_| INVALID)? {
                    count += u64::from(row.map_err(|_| INVALID)?.0);
                    if count > 1024 {
                        return Err(INVALID);
                    }
                }
                locals += count;
                if locals > 65536 {
                    return Err(INVALID);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

impl Program {
    pub(super) fn compile(bytes: &[u8], slots: Slots) -> Result<Arc<Self>> {
        preflight(bytes)?;
        let mut cfg = Config::new();
        cfg.consume_fuel(true)
            .epoch_interruption(true)
            .max_wasm_stack(128 * 1024)
            .wasm_multi_memory(false)
            .wasm_memory64(false)
            .wasm_relaxed_simd(false)
            .wasm_simd(false)
            .memory_reservation(MEMORY as u64)
            .memory_reservation_for_growth(0)
            .memory_guard_size(65536)
            .cranelift_opt_level(wasmtime::OptLevel::None);
        let engine = Engine::new(&cfg).map_err(|_| INVALID)?;
        let module = Module::from_binary(&engine, bytes).map_err(|_| INVALID)?;
        if module
            .imports()
            .any(|i| i.module() != "rble_v1" || i.name() != "emit")
        {
            return Err(Error::bad("plugin_import"));
        }
        Ok(Arc::new(Self {
            slots,
            engine,
            module,
            lane: Arc::new(Mutex::new(())),
        }))
    }

    pub(super) async fn call(
        self: &Arc<Self>,
        input: Value,
        deadline: Duration,
    ) -> Result<Invocation> {
        let data = serde_json::to_vec(&input)?;
        if data.len() > INPUT {
            return Err(Error::bad("plugin_input"));
        }
        let this = self.clone();
        let expires = Instant::now() + deadline;
        // Waiters time out without interrupting the invocation ahead of them.
        timeout(deadline, async move {
            // Hold the lane in both futures. A canceled request must never
            // interrupt the next store, even if the worker already finished.
            let hold = Arc::new(this.lane.clone().lock_owned().await);
            let slot = this
                .slots
                .0
                .clone()
                .acquire_owned()
                .await
                .map_err(|_| Error::INTERNAL)?;
            let lane = hold.clone();
            let mut guard = Interrupt(Some(this.engine.clone()));
            let job = tokio::task::spawn_blocking(move || {
                let _guards = (lane, slot);
                this.run(&data, expires)
            });
            let result = job.await.map_err(|_| Error::INTERNAL)?;
            guard.0 = None;
            result
        })
        .await
        .map_err(|_| TIMEOUT)?
    }

    fn run(&self, data: &[u8], expires: Instant) -> Result<Invocation> {
        let start = Instant::now();
        let limits = StoreLimitsBuilder::new()
            .instances(1)
            .tables(1)
            .table_elements(2048)
            .memories(1)
            .memory_size(MEMORY)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(
            &self.engine,
            Host {
                limits,
                remaining: OUTPUT,
                commands: Vec::new(),
            },
        );
        store.limiter(|host| &mut host.limits);
        store.set_fuel(FUEL).map_err(|_| INVALID)?;
        store.set_epoch_deadline(1);
        if Instant::now() >= expires {
            return Err(TIMEOUT);
        }
        let mut linker = Linker::new(&self.engine);
        // emit queues a request. No externally visible write is possible until
        // all commands and the live grant pass host validation in one transaction.
        linker
            .func_wrap(
                "rble_v1",
                "emit",
                |mut caller: Caller<'_, Host>, ptr: u32, len: u32| -> wasmtime::Result<()> {
                    let len = len as usize;
                    if caller.data().commands.len() >= MAX_COMMANDS || len > caller.data().remaining
                    {
                        return Err(wasmtime::Error::msg("command limit"));
                    }
                    let memory = caller
                        .get_export("memory")
                        .and_then(|v| v.into_memory())
                        .ok_or_else(|| wasmtime::Error::msg("memory"))?;
                    let mut bytes = vec![0; len];
                    memory.read(&caller, ptr as usize, &mut bytes)?;
                    let cmd: Value = serde_json::from_slice(&bytes)?;
                    let host = caller.data_mut();
                    host.remaining -= len;
                    host.commands.push(cmd);
                    Ok(())
                },
            )
            .map_err(|_| INVALID)?;
        let instance = linker
            .instantiate(&mut store, &self.module)
            .map_err(|_| INVALID)?;
        let memory = instance.get_memory(&mut store, "memory").ok_or(INVALID)?;
        let alloc = instance
            .get_typed_func::<u32, u32>(&mut store, "rble_alloc")
            .map_err(|_| INVALID)?;
        let handle = instance
            .get_typed_func::<(u32, u32), u64>(&mut store, "rble_handle")
            .map_err(|_| INVALID)?;
        let len = data.len() as u32;
        let ptr = alloc.call(&mut store, len).map_err(trap)?;
        memory
            .write(&mut store, ptr as usize, data)
            .map_err(|_| INVALID)?;
        let encoded = handle.call(&mut store, (ptr, len)).map_err(trap)?;
        if Instant::now() >= expires {
            return Err(TIMEOUT);
        }
        let len = encoded as u32 as usize;
        if len > store.data().remaining {
            return Err(BAD_RETURN);
        }
        let mut output = if encoded == 0 {
            Output::default()
        } else {
            let mut bytes = vec![0; len];
            memory
                .read(&store, (encoded >> 32) as usize, &mut bytes)
                .map_err(|_| BAD_RETURN)?;
            serde_json::from_slice(&bytes).map_err(|_| BAD_RETURN)?
        };
        output.commands = std::mem::take(&mut store.data_mut().commands);
        let fuel = FUEL - store.get_fuel().map_err(|_| INVALID)?;
        Ok(Invocation {
            output,
            fuel,
            micros: start.elapsed().as_micros() as u64,
        })
    }
}

fn trap(error: wasmtime::Error) -> Error {
    match error.downcast_ref::<wasmtime::Trap>() {
        Some(wasmtime::Trap::OutOfFuel) => Error::bad("plugin_fuel"),
        Some(wasmtime::Trap::Interrupt) => TIMEOUT,
        _ => Error::bad("plugin_trap"),
    }
}

// This guard also runs when a client disconnects and the request is canceled.
struct Interrupt(Option<Engine>);
impl Drop for Interrupt {
    fn drop(&mut self) {
        if let Some(engine) = self.0.take() {
            engine.increment_epoch()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn program(ops: &str) -> Arc<Program> {
        let wat = format!(
            r#"(module (memory (export "memory") 1)
            (func (export "rble_alloc") (param i32) (result i32) i32.const 64)
            (func (export "rble_handle") (param i32 i32) (result i64)
            {ops} i64.const 0))"#
        );
        Program::compile(&wat::parse_str(wat).unwrap(), Slots::default()).unwrap()
    }

    #[tokio::test]
    async fn no_ambient_imports_no_pre_activation_start_and_no_guest_state_retention() {
        for wat in [
            r#"(module (import "wasi_snapshot_preview1" "path_open" (func)))"#,
            r#"(module (func $bad (loop br 0)) (start $bad))"#,
            r#"(module (memory 1 3 shared))"#,
        ] {
            assert!(Program::compile(&wat::parse_str(wat).unwrap(), Slots::default()).is_err());
        }
        assert!(Program::compile(&vec![0; MAX_MODULE + 1], Slots::default()).is_err());
        let guest =
            program("i32.const 0 i32.load if unreachable end i32.const 0 i32.const 1 i32.store");
        for _ in 0..2 {
            let result = guest
                .call(json!({"hook":"init"}), Duration::from_millis(250))
                .await
                .unwrap();
            assert!(result.fuel > 0 && result.output.commands.is_empty());
        }
    }

    #[test]
    fn bound_compilation_before_creating_an_engine() {
        let module = |s: String| wat::parse_str(format!("(module {s})")).unwrap();
        for source in [
            format!("(func (param {}))", "i32 ".repeat(65)),
            format!("(func (local {}))", "i32 ".repeat(1025)),
            format!("(func {})", "nop ".repeat(32769)),
            "(func)".repeat(2049),
            "(func (result i32 i32 i32 i32 i32 i32 i32 i32 i32) unreachable)".into(),
        ] {
            assert!(preflight(&module(source)).is_err());
        }
    }

    #[tokio::test]
    async fn budget_rejects_spinning_growth_and_forged_pointers() {
        for (ops, code) in [
            ("(loop br 0)", "plugin_fuel"),
            ("i32.const 129 memory.grow drop", "plugin_trap"),
            ("i64.const -1 return", "plugin_output"),
            ("i64.const 281474976710663 return", "plugin_output"),
            ("unreachable", "plugin_trap"),
        ] {
            let res = program(ops)
                .call(json!({}), Duration::from_millis(500))
                .await;
            assert_eq!(res.err().unwrap().code, code);
        }
        let guest = program("nop");
        let slots = guest.slots.0.clone().acquire_many_owned(2).await.unwrap();
        assert_eq!(
            guest
                .call(json!(null), Duration::from_millis(2))
                .await
                .err()
                .unwrap()
                .code,
            "plugin_timeout"
        );
        drop(slots);
        let _hold = guest.lane.clone().lock_owned().await;
        let res = guest.call(json!(null), Duration::from_millis(2)).await;
        assert_eq!(res.err().unwrap().code, "plugin_timeout");
    }
}

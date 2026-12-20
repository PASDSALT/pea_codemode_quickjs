//! Runs one codemode VM and drives it over stdin and stdout: codemode runtime
//! protocol v1.
//!
//!     codemode-host <codemode.wasm>
//!
//! Each input line is one request. The first must be `init`, and it comes once:
//!
//!     {"init": {"prelude": "<js source>", "timeout_ms": 1000, "memory_mb": 64}}
//!     {"call": {"method": "start", "arg": <json>}}
//!
//! `call` invokes that prelude method with `arg` as JSON text, drains the job
//! queue, and returns what the prelude's flush() returned. Each request gets one
//! line back:
//!
//!     {"ok": <json>}                        init: {"protocol": 1, "engine": "..."}
//!                                           call: flush()'s string, parsed as JSON
//!     {"error": "<text>"}                   the method threw; the VM is still usable
//!     {"trap": "timeout" | "<message>"}     the VM is dead; the host exits with status 1
//!
//! A prelude that fails to load is a trap.
//!
//! One process is one VM. Pea starts a process per script run.
//!
//! wasmtime vocabulary used below:
//!   Engine   compiler and global settings; shared by everything below it
//!   Module   a compiled .wasm, not yet running
//!   Linker   supplies the module's imports, by name
//!   Store    all state for running instances, plus our own host data (State)
//!   Instance a running module: its exports, memory, and globals
//!   Trap     wasm stopped abnormally (timeout, stack exhausted, ...); the instance is done

use std::io::{BufRead, Write}; // .lines() on stdin; writeln!/flush on stdout
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, anyhow}; // Result<T> = Result<T, anyhow::Error>, any error type
use serde_json::{Value, json}; // json!({...}) builds a Value; Value is any JSON
use wasmtime::{
    Config, Engine, Instance, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, Trap,
};
use wasmtime_wasi::WasiCtxBuilder;
use wasmtime_wasi::p1::{self, WasiP1Ctx}; // WASI preview 1, the import set codemode.wasm expects

// How often the epoch ticker advances. Timeouts are measured in these ticks.
const TICK: Duration = Duration::from_millis(10);

// Our data inside the Store. wasmtime hands it back to imports and the limiter.
struct State {
    wasi: WasiP1Ctx,     // what WASI calls (clock, random, fd_write) can see
    limits: StoreLimits, // caps on memory growth
}

// One running codemode module and the handles we need to drive it.
struct Vm {
    store: Store<State>, // owns the instance's state; every wasm call borrows it
    instance: Instance,  // to look up exports by name
    memory: Memory,      // the module's linear memory, for reading and writing strings
    timeout_ticks: u64,  // per-call deadline, in TICKs
}

// What a shim export reported, from its status code.
enum Outcome {
    Ok(String),    // status 0: the out string (flush() output, or empty for init)
    Error(String), // status 1: the out string is JS error text
}

impl Vm {
    fn new(wasm: &[u8], timeout_ms: u64, memory_mb: usize) -> Result<Self> {
        let mut config = Config::new();
        // Compiled code checks an "epoch" counter at loop heads and function
        // entries. Past the store's deadline, wasm traps. This is the timeout.
        config.epoch_interruption(true);
        // Native stack for wasm calls. Room for QuickJS's own stack check to fire before wasmtime's.
        config.max_wasm_stack(1 << 20);
        let engine = Engine::new(&config)?;

        // The epoch only advances when someone increments it: a background
        // thread does, every TICK. It runs until the process exits.
        let ticker = engine.clone(); // Engine is a cheap shared handle
        thread::spawn(move || {
            loop {
                thread::sleep(TICK);
                ticker.increment_epoch();
            }
        });

        // Compile the wasm to native code with Cranelift. Most of the ~100 ms startup.
        let module = Module::new(&engine, wasm)?;
        // Register WASI's imports (clock_time_get, random_get, fd_write, ...).
        // The closure tells each one where to find the WASI context in our State.
        let mut linker = Linker::new(&engine);
        p1::add_to_linker_sync(&mut linker, |state: &mut State| &mut state.wasi)?;

        let state = State {
            // An empty context: no files, environment, arguments, or stdio.
            // The guest gets clocks and randomness, and writes go nowhere.
            wasi: WasiCtxBuilder::new().build_p1(),
            // Linear memory may not grow past this. QuickJS's malloc then fails,
            // and JS sees "out of memory" instead of a trap.
            limits: StoreLimitsBuilder::new()
                .memory_size(memory_mb * 1024 * 1024)
                .build(),
        };
        let mut store = Store::new(&engine, state);
        // Tell the store where the limits live inside State.
        store.limiter(|state| &mut state.limits);
        // At the deadline, trap. (The alternative is yielding, for async hosts.)
        store.epoch_deadline_trap();
        // Effectively no deadline during setup; each call sets a real one.
        store.set_epoch_deadline(u64::MAX / 2);

        // Resolve imports and create the instance. Its memory now exists.
        let instance = linker.instantiate(&mut store, &module)?;
        let memory = instance
            .get_memory(&mut store, "memory") // every C-built module exports "memory"
            .ok_or_else(|| anyhow!("module exports no memory"))?;
        // Reactors must run _initialize once: it sets up libc (malloc and friends).
        instance
            .get_typed_func::<(), ()>(&mut store, "_initialize")? // type-checked: () -> ()
            .call(&mut store, ())?;

        // Milliseconds to ticks, at least one.
        let timeout_ticks = (timeout_ms / TICK.as_millis() as u64).max(1);
        Ok(Vm {
            store,
            instance,
            memory,
            timeout_ticks,
        })
    }

    /// Copies `s` into a buffer from the module's `alloc`. The module frees it.
    fn put(&mut self, s: &str) -> Result<(u32, u32)> {
        // size_t and pointers are 32-bit in wasm32, so alloc is u32 -> u32.
        let alloc = self
            .instance
            .get_typed_func::<u32, u32>(&mut self.store, "alloc")?;
        let len = u32::try_from(s.len())?; // fails over 4 GB, which wasm32 can't hold anyway
        let ptr = alloc.call(&mut self.store, len)?; // an offset into linear memory
        if ptr == 0 {
            // malloc returned NULL: the memory limit was hit.
            return Err(anyhow!("alloc returned null"));
        }
        // Write the bytes at that offset. alloc already put the zero byte after them.
        self.memory
            .write(&mut self.store, ptr as usize, s.as_bytes())?;
        Ok((ptr, len))
    }

    /// Reads the shim's `out` string and pairs it with the export's status.
    fn take_out(&mut self, status: u32) -> Result<Outcome> {
        // A wasm function returns one number, so offset and length are separate calls.
        let ptr = self
            .instance
            .get_typed_func::<(), u32>(&mut self.store, "out_ptr")?
            .call(&mut self.store, ())?;
        let len = self
            .instance
            .get_typed_func::<(), u32>(&mut self.store, "out_len")?
            .call(&mut self.store, ())?;
        // Copy the bytes out of linear memory.
        let mut bytes = vec![0; len as usize];
        self.memory.read(&self.store, ptr as usize, &mut bytes)?;
        // QuickJS emits UTF-8. Lossy just guards against a bad byte.
        let text = String::from_utf8_lossy(&bytes).into_owned();
        Ok(if status == 0 {
            Outcome::Ok(text)
        } else {
            Outcome::Error(text)
        })
    }

    /// Calls the shim's `init` with the prelude source.
    fn init(&mut self, prelude: &str) -> Result<Outcome> {
        // The deadline counts from now: `timeout_ticks` ticks beyond the current epoch.
        self.store.set_epoch_deadline(self.timeout_ticks);
        let (ptr, len) = self.put(prelude)?;
        let status = self
            .instance
            .get_typed_func::<(u32, u32), u32>(&mut self.store, "init")?
            // Err here is a trap: timeout, stack exhausted, or a crash in C.
            .call(&mut self.store, (ptr, len))?;
        self.take_out(status)
    }

    /// Calls the shim's `call`: one prelude method, then the job queue, then flush().
    fn call(&mut self, method: &str, arg: &str) -> Result<Outcome> {
        // A fresh deadline per call. Time spent between calls doesn't count.
        self.store.set_epoch_deadline(self.timeout_ticks);
        let (name_ptr, name_len) = self.put(method)?;
        let (arg_ptr, arg_len) = self.put(arg)?;
        let status = self
            .instance
            .get_typed_func::<(u32, u32, u32, u32), u32>(&mut self.store, "call")?
            .call(&mut self.store, (name_ptr, name_len, arg_ptr, arg_len))?;
        self.take_out(status)
    }
}

/// Short text for a trap: "timeout" for the epoch deadline, wasmtime's name otherwise.
fn trap_message(error: &anyhow::Error) -> String {
    match error.downcast_ref::<Trap>() {
        Some(Trap::Interrupt) => "timeout".to_string(), // the epoch deadline passed
        Some(trap) => trap.to_string(),                 // e.g. "call stack exhausted"
        None => format!("{error:#}"),                   // not a trap: a host-side error
    }
}

/// Writes one JSON line to stdout and flushes, so a reader sees it immediately.
fn emit(line: Value) {
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{line}").ok(); // Value's Display is compact JSON, no newlines
    stdout.flush().ok();
}

/// flush() returns JSON text: embed it as JSON, or as a string if it isn't valid.
fn ok_value(text: String) -> Value {
    serde_json::from_str(&text).unwrap_or(Value::String(text))
}

/// Codemode runtime protocol version spoken by this host.
const PROTOCOL: u64 = 1;

/// "quickjs-ng v0.17.0", from the vendored sources' VERSION file.
fn engine() -> String {
    let version = include_str!("../../vendor/quickjs-ng/VERSION");
    version
        .split_whitespace()
        .take(2)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Reports a trap and ends the process.
fn trap(error: &anyhow::Error) -> ! {
    emit(json!({ "trap": trap_message(error) }));
    std::process::exit(1);
}

/// Reads a required non-negative integer field of `init`.
fn limit(init: &Value, name: &str) -> Result<u64, String> {
    init.get(name)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("init needs a \"{name}\" integer"))
}

/// Starts the VM from an `init` request and loads its prelude. An invalid
/// request is an error and leaves the host waiting for another `init`.
fn init(wasm: &[u8], init: &Value) -> Result<Vm, String> {
    let prelude = init
        .get("prelude")
        .and_then(Value::as_str)
        .ok_or("init needs a \"prelude\" string")?;
    let timeout_ms = limit(init, "timeout_ms")?;
    let memory_mb = limit(init, "memory_mb")? as usize;

    // Setup errors (bad wasm, missing exports) are traps: no VM will come of it.
    let mut vm = Vm::new(wasm, timeout_ms, memory_mb).unwrap_or_else(|error| trap(&error));
    // Without a prelude there's nothing to call, so any failure here is fatal.
    match vm.init(prelude) {
        Ok(Outcome::Ok(_)) => Ok(vm),
        Ok(Outcome::Error(text)) => {
            // The prelude threw or didn't parse.
            emit(json!({ "trap": format!("prelude failed: {text}") }));
            std::process::exit(1);
        }
        Err(error) => trap(&error),
    }
}

/// Runs one `call` request against the VM.
fn call(vm: &mut Vm, call: &Value) -> Value {
    let Some(method) = call.get("method").and_then(Value::as_str) else {
        return json!({ "error": "call needs a \"method\" string" });
    };
    // Re-serialize `arg` to JSON text: the prelude always receives JSON. Missing means null.
    let arg = call.get("arg").cloned().unwrap_or(Value::Null).to_string();
    match vm.call(method, &arg) {
        Ok(Outcome::Ok(text)) => json!({ "ok": ok_value(text) }),
        Ok(Outcome::Error(text)) => json!({ "error": text }), // the method threw
        Err(error) => trap(&error),                           // the instance is unusable
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 2 {
        eprintln!("usage: codemode-host <codemode.wasm>");
        std::process::exit(2);
    }
    let wasm = std::fs::read(&args[1]).with_context(|| format!("reading {}", args[1]))?;
    // None until a valid `init` arrives.
    let mut vm: Option<Vm> = None;

    // One request per line until stdin closes (EOF ends the loop and the process).
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue; // tolerate blank lines when typing by hand
        }
        // Bad requests get an error line; the VM is untouched.
        let request: Value = match serde_json::from_str(&line) {
            Ok(request) => request,
            Err(error) => {
                emit(json!({ "error": format!("invalid request: {error}") }));
                continue;
            }
        };
        let response = match (&mut vm, request.get("init"), request.get("call")) {
            (None, Some(request), None) => match init(&wasm, request) {
                Ok(started) => {
                    vm = Some(started);
                    json!({ "ok": { "protocol": PROTOCOL, "engine": engine() } })
                }
                Err(text) => json!({ "error": text }),
            },
            (Some(vm), None, Some(request)) => call(vm, request),
            (Some(_), Some(_), None) => json!({ "error": "init was already sent" }),
            (None, None, Some(_)) => json!({ "error": "send init first" }),
            _ => json!({ "error": "request needs exactly one of \"init\" or \"call\"" }),
        };
        emit(response);
    }
    Ok(())
}

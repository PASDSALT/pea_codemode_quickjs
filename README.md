# Pea.Codemode.QuickJS

**Pea.Codemode.QuickJS** is a lightweight JavaScript codemode runtime for [Pea](https://github.com/PASDSALT/pea) (Pat's Elixir Agent). It implements `Pea.Codemode.Runtime` by running the [QuickJS-NG](https://github.com/quickjs-ng/quickjs) JavaScript engine (`v0.17.0`) compiled to WebAssembly inside a small Rust host powered by [Wasmtime](https://wasmtime.dev/).

When `Pea.Tool.Codemode` is enabled on a Pea session, the model can write a short async JavaScript script to call multiple Pea tools, filter or combine their results in code, and print or return only what matters—keeping bulky intermediate tool output out of the conversation context.

> **Note:** Building this package requires Rust and Cargo (`mix compile` compiles the local `priv/codemode-host` binary from `native/`); the prebuilt QuickJS WebAssembly module (`priv/codemode.wasm`) is checked into the repository so normal installs do not need `wasi-sdk`. JavaScript scripts themselves run inside a WebAssembly sandbox with no host filesystem or network access, **but** any Pea tools you expose to scripts (`:shared` or `:exclusive`) still execute inside the session's `Pea.Env` with whatever permissions those tools have.

## Why this exists

In a standard tool-calling loop, inspecting a dozen files or chaining several tool calls forces multiple model round trips and dumps every raw intermediate result into the context window.

Pea's `Pea.Tool.Codemode` lets a model replace those round trips with one JavaScript snippet that calls `await tools.<name>(...)` (including `Promise.all` for parallel calls) and returns only the distilled result. Running model-written JavaScript safely, however, calls for an isolated engine with strict time and memory limits—without baking any single JS runtime into Pea's core library.

`Pea.Codemode.QuickJS` provides a small, WebAssembly-isolated runtime:

- **WebAssembly sandbox for untrusted scripts.** QuickJS-NG is compiled to `wasm32-wasip1` (without its CLI `std` or `os` modules) and run under Wasmtime with no preopened host directories and no network access. The guest module receives only a clock and randomness, and communicates strictly over Pea's codemode runtime protocol v1.
- **Predictable resource limits.** Requests past `timeout_ms` terminate with a `"timeout"` trap; scripts exceeding `memory_mb` receive a catchable `out of memory` error; deep recursion throws a catchable `RangeError`.
- **Self-contained footprint.** No Node.js, Deno, or external JS daemon is required—the committed QuickJS WebAssembly module is ~697 KB and runs through the locally built `priv/codemode-host` executable.

## How it works

### Components

- **`priv/codemode.wasm`** — Committed WebAssembly reactor module built from vendored `quickjs-ng v0.17.0` (`vendor/quickjs-ng/`) and a small C shim (`c/shim.c`).
- **`priv/codemode-host`** — Small Rust host (`native/`) built on Wasmtime (`wasmtime` and `wasmtime-wasi` 49.0.1), compiled automatically during `mix compile` via `cargo build --release --locked`. It speaks Pea's [codemode runtime protocol v1](https://github.com/PASDSALT/pea/blob/v0.1.0/guides/reference/codemode-runtime-protocol.md) over stdin/stdout and reports its engine as `quickjs-ng v0.17.0`.
- **`Pea.Codemode.QuickJS`** — Elixir module implementing `Pea.Codemode.Runtime` (`Pea.Codemode.QuickJS.command/1`), returning `{:ok, {executable, args}}` on success for `Pea.Codemode.Client` and `Pea.Tool.Codemode`.

### Scripts vs. the tools they invoke

Keep the two execution boundaries distinct:

- **Inside the script (Wasm sandbox):** JavaScript code has no filesystem, network, subprocess, or host environment access. Its only interface to the outside world is the `tools.*` RPC bridge provided by `Pea.Tool.Codemode`.
- **Inside tool calls (Pea session's `Pea.Env`):** Whenever a script calls `await tools.read(...)` or another exposed tool, `Pea.Tool.Codemode` runs that tool on the Elixir side inside the session's `Pea.Env` (`Pea.Env.Local` on the host by default, or an isolated env driver). Expose only the tools you intend scripts to call (via `codemode: :on` / `:shared` or `codemode: :only` / `:exclusive`), and pair with an isolated `Pea.Env` when running untrusted work.

### Layout

```text
c/                   shim.c and the Makefile for priv/codemode.wasm
native/              Rust host (Wasmtime + codemode runtime protocol v1)
vendor/quickjs-ng/   QuickJS-NG v0.17.0 engine sources
priv/codemode.wasm   Committed WebAssembly build of c/ and vendor/
notices/             Third-party license notices for vendored and WASI SDK components
```

## Try it

### Prerequisites

Requires Elixir 1.20 or later, Erlang/OTP 29, and Rust with Cargo (verified on Elixir 1.20.4, OTP 29, and Rust 1.98.1). Install Rust from [rustup.rs](https://rustup.rs). `mix compile` locates `cargo` on `PATH` or in `~/.cargo/bin` (a cold Cargo cache needs crates.io access to fetch the crates locked in `native/Cargo.lock`).

### Install

Add `:pea` and `:pea_codemode_quickjs` to your `mix.exs` dependencies:

```elixir
def deps do
  [
    {:pea, github: "PASDSALT/pea", tag: "v0.1.0"},
    {:pea_codemode_quickjs, github: "PASDSALT/pea_codemode_quickjs", tag: "v0.1.0"}
  ]
end
```

### Run the standalone offline example (no `llama-server` or API keys needed)

From a checkout of this repository, run [examples/offline.exs](https://github.com/PASDSALT/pea_codemode_quickjs/blob/v0.1.0/examples/offline.exs). It executes a JavaScript script through `Pea.Tool.Codemode` that calls `Pea.Tool.Read` on itself, prints its line count, and returns a boolean—making no model calls:

```sh
mix deps.get --check-locked
mix run examples/offline.exs
```

### Use in a Pea session

Pass `runtime: Pea.Codemode.QuickJS` in a session's `:codemode` options and tag the tools scripts may call with `codemode: :on` (available to both the model and scripts) or `codemode: :only` (available to scripts only):

```elixir
{:ok, session} =
  Pea.start_session(
    model: Pea.Model.new(Pea.API.LlamaCpp, "qwen3-8b"),
    root: File.cwd!(),
    tools: [
      {Pea.Tool.Read, codemode: :on},
      {Pea.Tool.Bash, codemode: :only}
    ],
    codemode: [
      runtime: Pea.Codemode.QuickJS,
      timeout_ms: 5_000,
      memory_mb: 64
    ]
  )
```

To inspect the resolved host executable and WebAssembly module path directly, call `Pea.Codemode.QuickJS.command/1`:

```elixir
{:ok, {executable, args}} = Pea.Codemode.QuickJS.command([])
# executable: ".../priv/codemode-host"
# args:       [".../priv/codemode.wasm"]
```

See Pea's [How to batch tool calls with codemode](https://github.com/PASDSALT/pea/blob/v0.1.0/guides/howtos/how-to-batch-tool-calls-with-codemode.md) guide for full session usage and structured tool outputs.

### Run the test suite and rebuild `priv/codemode.wasm`

From a checkout of this repository:

```sh
mix test
mix check
```

- `mix test` runs 42 offline tests covering `Pea.Codemode.ConformanceTest` (protocol v1 compliance) and QuickJS-specific limit and error-handling behavior.
- `mix check` runs formatting (`format --check-formatted`), strict compilation (`compile --warnings-as-errors`), `credo --strict`, ExDoc (`docs --warnings-as-errors`), `mix test`, and Dialyzer.

`priv/codemode.wasm` is committed so ordinary installs do not need a C or WebAssembly toolchain. If you change files in `c/` or `vendor/`, rebuild it with [wasi-sdk](https://github.com/WebAssembly/wasi-sdk) `32.0` (Clang 22.1.0):

```sh
make -B -C c                             # uses ~/.local/opt/wasi-sdk
make -B -C c WASI_SDK=/path/to/wasi-sdk
```

## License and dependencies

The [MIT License](https://github.com/PASDSALT/pea_codemode_quickjs/blob/v0.1.0/LICENSE) covers this repository's original Elixir, Rust, and C shim code, tests, examples, and documentation.

See [third-party notices](https://github.com/PASDSALT/pea_codemode_quickjs/blob/v0.1.0/notices/README.md) for the vendored QuickJS-NG `v0.17.0` engine sources and the WASI SDK `32.0` runtime components (`wasi-libc`, `dlmalloc`, and LLVM `compiler-rt`) linked into `priv/codemode.wasm`.

Mix and Cargo fetch dependencies separately, each under its own license:

- **Elixir runtime:** [pea](https://github.com/PASDSALT/pea) (MIT, pinned at `v0.1.0`), along with Pea's Hex dependencies.
- **Elixir development and test:** [credo](https://hex.pm/packages/credo) (MIT), [dialyxir](https://hex.pm/packages/dialyxir) (Apache 2.0), and [ex_doc](https://hex.pm/packages/ex_doc) (Apache 2.0).
- **Rust host (`native/`):** `wasmtime`, `wasmtime-wasi`, `anyhow`, and `serde_json` (plus their transitive crates), locked in `native/Cargo.lock`.

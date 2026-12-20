defmodule Pea.Codemode.QuickJS do
  @moduledoc """
  Runs codemode scripts in QuickJS, compiled to WebAssembly and run on Wasmtime.

  The codemode runtime is `priv/codemode-host`, a Rust program `mix compile`
  builds with cargo. It runs `priv/codemode.wasm`, which holds quickjs-ng and a
  small C shim. It speaks codemode runtime protocol v1 and reports its engine as
  `quickjs-ng v0.17.0`.

      {:ok, {executable, args}} = Pea.Codemode.QuickJS.command([])
      # executable: ".../priv/codemode-host"
      # args:       [".../priv/codemode.wasm"]

  ## Sandbox

  The host gives the module a clock and randomness. It preopens no host directories.
  Scripts can call the tools configured on `Pea.Tool.Codemode`. Those calls run
  in the Pea environment and can access resources available to each tool.

  ## Limits

  A request past `timeout_ms` is a `"timeout"` trap.
  A script over `memory_mb` gets a catchable `out of memory` error.
  Deep recursion throws a catchable `RangeError`.
  """

  @behaviour Pea.Codemode.Runtime

  @doc "Returns the native host executable and the path to the bundled WebAssembly module."
  @impl true
  @spec command(keyword()) :: {:ok, {Path.t(), [String.t()]}} | {:error, String.t()}
  def command(_opts) do
    priv = Application.app_dir(:pea_codemode_quickjs, "priv")
    host = Path.join(priv, "codemode-host")

    if File.exists?(host) do
      {:ok, {host, [Path.join(priv, "codemode.wasm")]}}
    else
      {:error, "codemode-host not found at #{host}. Run mix compile."}
    end
  end
end

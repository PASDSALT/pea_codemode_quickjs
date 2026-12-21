defmodule Mix.Tasks.Compile.CodemodeHost do
  @moduledoc false
  # Builds the Rust host in native/ with cargo and copies it to priv/codemode-host.
  # Defined here so the project compiles it with no build dependency.
  use Mix.Task.Compiler

  @root __DIR__
  @output Path.join(@root, "priv/codemode-host")

  @impl true
  def run(_args) do
    sources =
      [Path.join(@root, "native/Cargo.toml"), Path.join(@root, "native/Cargo.lock")] ++
        Path.wildcard(Path.join(@root, "native/src/**/*.rs"))

    if Mix.Utils.stale?(sources, [@output]), do: build(), else: {:noop, []}
  end

  defp build do
    Mix.shell().info("Compiling codemode-host with cargo")
    manifest = Path.join(@root, "native/Cargo.toml")

    args = [
      "build",
      "--release",
      "--locked",
      "--manifest-path",
      manifest,
      "--message-format=json-render-diagnostics"
    ]

    {output, status} = System.cmd(cargo(), args)
    if status != 0, do: Mix.raise("cargo build failed with status #{status}")

    # Cargo can place artifacts outside native/target.
    host =
      output
      |> String.split("\n", trim: true)
      |> Enum.find_value(fn line ->
        case JSON.decode!(line) do
          %{
            "reason" => "compiler-artifact",
            "target" => %{"name" => "codemode-host"},
            "executable" => path
          }
          when is_binary(path) ->
            path

          _ ->
            nil
        end
      end)

    unless host, do: Mix.raise("cargo did not report a codemode-host executable")
    File.mkdir_p!(Path.dirname(@output))
    File.cp!(host, @output)
    {:ok, []}
  end

  # rustup installs cargo to ~/.cargo/bin, which is not always on PATH.
  defp cargo do
    home = System.get_env("CARGO_HOME", Path.expand("~/.cargo"))
    fallback = Path.join([home, "bin", "cargo"])

    cond do
      path = System.find_executable("cargo") ->
        path

      File.exists?(fallback) ->
        fallback

      true ->
        Mix.raise(
          "cargo not found on PATH or in #{home}/bin. Install Rust from https://rustup.rs"
        )
    end
  end
end

defmodule PeaCodemodeQuickJS.MixProject do
  use Mix.Project

  def project do
    [
      app: :pea_codemode_quickjs,
      version: "0.2.0",
      description:
        "Run JavaScript tool calls for Pea with QuickJS-NG compiled to WebAssembly and hosted by Wasmtime.",
      source_url: "https://github.com/PASDSALT/pea_codemode_quickjs",
      package: [
        licenses: ["MIT"],
        links: %{
          "GitHub" => "https://github.com/PASDSALT/pea_codemode_quickjs",
          "Changelog" => "https://github.com/PASDSALT/pea_codemode_quickjs/blob/main/CHANGELOG.md"
        },
        files:
          ~w(lib mix.exs README.md CHANGELOG.md LICENSE .formatter.exs examples native/Cargo.toml native/Cargo.lock native/src c/Makefile c/shim.c vendor/quickjs-ng notices priv/codemode.wasm)
      ],
      elixir: "~> 1.20",
      compilers: [:codemode_host | Mix.compilers()],
      start_permanent: Mix.env() == :prod,
      deps: deps(),
      dialyzer: dialyzer(),
      aliases: aliases(),
      name: "Pea.Codemode.QuickJS",
      docs: &docs/0
    ]
  end

  def cli do
    # `mix check` runs `mix test`, which must not run in :dev.
    [preferred_envs: [check: :test]]
  end

  def application do
    [extra_applications: [:logger]]
  end

  defp deps do
    [
      {:pea, "~> 0.2.0"},
      {:credo, "~> 1.7", only: [:dev, :test], runtime: false},
      {:dialyxir, "~> 1.4", only: [:dev, :test], runtime: false},
      # :test too, so the `docs` step of `mix check` (preferred env: test) can run.
      {:ex_doc, "~> 0.40.3", only: [:dev, :test], runtime: false}
    ]
  end

  # The gate every step has to pass. Dialyzer is last because it's the slowest.
  defp aliases do
    [
      check: [
        "format --check-formatted",
        "compile --warnings-as-errors",
        "credo --strict",
        "docs --warnings-as-errors",
        "test",
        "dialyzer"
      ]
    ]
  end

  defp docs do
    [main: "readme", source_ref: "v0.2.0", extras: ["README.md", "CHANGELOG.md"]]
  end

  defp dialyzer do
    [
      plt_file: {:no_warn, "priv/plts/project.plt"},
      plt_core_path: "priv/plts",
      flags: [:error_handling, :unmatched_returns, :extra_return, :missing_return]
    ]
  end
end

defmodule Pea.Codemode.QuickJSTest do
  # What QuickJS does where the protocol lets a codemode runtime choose.
  # Pea.Codemode.QuickJS.ConformanceTest covers the protocol.
  use ExUnit.Case, async: true

  alias Pea.Codemode.ConformanceTest
  alias Pea.Codemode.QuickJS

  describe "command/1" do
    test "returns the host and the wasm module in priv" do
      assert {:ok, {host, [wasm]}} = QuickJS.command([])
      assert File.exists?(host)
      assert File.exists?(wasm)
    end
  end

  describe "the codemode runtime" do
    setup do
      port = ConformanceTest.open(QuickJS)
      %{port: port, init: ConformanceTest.send_init(port, memory_mb: 32)}
    end

    test "reports quickjs-ng as its engine", %{init: init} do
      assert init == %{"ok" => %{"protocol" => 1, "engine" => "quickjs-ng v0.17.0"}}
    end

    test "throws a catchable RangeError on deep recursion", %{port: port} do
      assert ConformanceTest.send_call(port, "recurse", nil) == %{"ok" => ["RangeError"]}
    end

    test "throws a catchable out of memory error", %{port: port} do
      assert %{"ok" => [message]} = ConformanceTest.send_call(port, "hog", nil)
      assert message =~ "out of memory"
    end

    test "names the request it can't take", %{port: port} do
      assert ConformanceTest.send_init(port) == %{"error" => "init was already sent"}
    end
  end

  describe "requests out of order" do
    test "a call before init is an error naming init" do
      port = ConformanceTest.open(QuickJS)
      assert ConformanceTest.send_call(port, "echo", 1) == %{"error" => "send init first"}
    end

    test "a prelude that fails to load names the SyntaxError" do
      port = ConformanceTest.open(QuickJS)

      assert %{"trap" => "prelude failed: SyntaxError" <> _} =
               ConformanceTest.send_init(port, prelude: "(")
    end
  end
end

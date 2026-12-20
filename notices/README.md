# Third-party components

The [MIT license](../LICENSE) covers this project's original code.
The repository includes [QuickJS-NG v0.17.0](https://github.com/quickjs-ng/quickjs/tree/6d46d07d04041b40f4f49eaa7fdebe44c314c699)
engine sources and their [license](../vendor/quickjs-ng/LICENSE).

The checked-in `priv/codemode.wasm` contains that engine, the project's C shim
and runtime code linked by WASI SDK 32.0.

- [wasi-libc](https://github.com/WebAssembly/wasi-libc/tree/2fc32bc81b9f07f8d9525edea59bfbaf760c06d6)
  includes a [license overview](wasi-libc/LICENSE) and the
  [MIT](wasi-libc/LICENSE-MIT), [Apache 2.0](wasi-libc/LICENSE-APACHE)
  and [Apache 2.0 with LLVM exceptions](wasi-libc/LICENSE-APACHE-LLVM) terms.
  See also the [musl copyright](wasi-libc/libc-top-half/musl/COPYRIGHT)
  and [cloudlibc license](wasi-libc/libc-bottom-half/cloudlibc/LICENSE).
  Doug Lea released [dlmalloc](https://github.com/WebAssembly/wasi-libc/blob/2fc32bc81b9f07f8d9525edea59bfbaf760c06d6/dlmalloc/src/malloc.c)
  to the public domain under [CC0](https://creativecommons.org/publicdomain/zero/1.0/).
- LLVM compiler-rt builtins come from the SDK's LLVM 22.1.0 build at
  `4434dabb6991`. See the [compiler-rt license](compiler-rt-LICENSE.txt).

Mix and Cargo fetch the Elixir and Rust dependencies separately. The native
host is built locally from [native/](../native/).

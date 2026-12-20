# Builds priv/codemode.wasm: quickjs-ng plus shim.c, compiled to WebAssembly.
#
#   make -C c                             # uses ~/.local/opt/wasi-sdk
#   make -C c WASI_SDK=/path/to/wasi-sdk
#
# wasi-sdk is clang plus wasi-libc: a C compiler and standard library that
# target wasm instead of a real CPU and OS.

# `?=` sets a default the command line can override.
WASI_SDK ?= $(HOME)/.local/opt/wasi-sdk
# wasi-sdk's clang, which can emit wasm. Not the system clang.
CC = $(WASI_SDK)/bin/clang
# The vendored QuickJS sources.
QJS = ../vendor/quickjs-ng
# Intermediate object files go here (ignored by version control).
BUILD = build
# The finished module. Committed, so `mix compile` needs no wasi-sdk.
OUTPUT = ../priv/codemode.wasm

# The QuickJS engine is these four files. The rest of quickjs-ng (qjs.c,
# quickjs-libc.c) is the command-line tool and its std/os modules, left out.
SRCS = $(QJS)/quickjs.c $(QJS)/dtoa.c $(QJS)/libregexp.c $(QJS)/libunicode.c shim.c
# One .o per source, all in build/: quickjs.c -> build/quickjs.o.
OBJS = $(patsubst %.c,$(BUILD)/%.o,$(notdir $(SRCS)))

# ---- Compiler flags (each .c -> .o) -------------------------------------------

# wasm with 32-bit pointers, against WASI preview 1 (the import set the host provides).
CFLAGS += --target=wasm32-wasip1
# Optimize for size, aggressively.
CFLAGS += -Oz
# Link-time optimization: defer codegen to link, so unused QuickJS code is dropped.
CFLAGS += -flto
# Find quickjs.h and friends.
CFLAGS += -I$(QJS)
# Symbols are private by default. Only EXPORT(...) functions leave the module.
CFLAGS += -fvisibility=hidden

# ---- Linker flags (all .o -> .wasm) -------------------------------------------

LDFLAGS += --target=wasm32-wasip1
LDFLAGS += -Oz
LDFLAGS += -flto
# A "reactor" is a library-style module: no main(), the host calls exports.
# It exports _initialize, which sets up libc and must run once before anything else.
LDFLAGS += -mexec-model=reactor
# Drop debug info from the output.
LDFLAGS += -Wl,--strip-debug
# Put the C stack at the bottom of memory, below data and heap. It grows down,
# so an overflow runs off address 0 and traps instead of corrupting data.
LDFLAGS += -Wl,--stack-first
# 1 MB C stack. QuickJS's own limit (in shim.c) is set below this.
LDFLAGS += -Wl,-z,stack-size=1048576

# ---- Rules ------------------------------------------------------------------
#
# A rule is `target: prerequisites`, then the commands that build the target.
# $@ is the target, $^ all prerequisites, $< the first one.
# Everything after `|` only has to exist; its timestamp doesn't trigger rebuilds.

# Link every object into the module.
$(OUTPUT): $(OBJS)
	$(CC) $(LDFLAGS) -o $@ $^

# Compile a QuickJS source: build/quickjs.o from ../vendor/quickjs-ng/quickjs.c.
$(BUILD)/%.o: $(QJS)/%.c | $(BUILD)
	$(CC) $(CFLAGS) -MMD -MP -c -o $@ $<

# Compile the shim, which lives in this directory.
$(BUILD)/shim.o: shim.c | $(BUILD)
	$(CC) $(CFLAGS) -MMD -MP -c -o $@ $<

$(BUILD):
	mkdir -p $(BUILD)

# `clean` is a command, not a file to build.
.PHONY: clean
clean:
	rm -rf $(BUILD)

# Track the headers each object includes. The first build has no .d files yet.
-include $(OBJS:.o=.d)

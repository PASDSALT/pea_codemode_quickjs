/*
 * The codemode wasm module's whole outside surface.
 *
 * This file is the wasm guest. It does two jobs:
 *   - drive QuickJS: create it, call into it, run its promise job queue
 *   - adapt it to the wasm boundary, which only carries numbers
 *
 * The host loads a prelude with init(). The prelude evaluates to an object of
 * methods. call() invokes one method with a JSON string, runs every pending
 * promise job, and then returns the string from the object's flush() method.
 *
 * Strings cross the boundary as an offset and a length into linear memory:
 *
 *   p = alloc(len)                   host writes len bytes at p
 *   status = call(name, name_len, p, len)
 *   read out_len() bytes at out_ptr()
 *
 * init() and call() take ownership of the buffers they are given and free them.
 * Status is 0 on success. On failure it is 1 and out holds the error text.
 *
 * Memory model: inside wasm, all memory is one flat byte array ("linear
 * memory"). A C pointer is just an offset into it, a 32-bit integer. That is
 * what lets char * and size_t cross the boundary as plain numbers.
 */

#include <stdlib.h> // malloc, free
#include <string.h> // memcpy, strlen

#include "quickjs.h" // the QuickJS C API, from vendor/quickjs-ng

// Marks a function as a wasm export: callable by the host under this name.
// Anything not marked stays internal. These five are the module's entire API.
#define EXPORT(name) __attribute__((export_name(name)))

// ---- State ------------------------------------------------------------------
//
// Plain C globals. They persist between calls because the wasm instance stays
// alive: each export is a fresh entry into the same running program.

// The engine instance: heap, garbage collector, limits, and the job queue.
static JSRuntime *rt;
// A realm: one global object with its own Array, JSON, Promise, and so on.
static JSContext *ctx;
// The object the prelude evaluated to. Its methods are what call() invokes.
static JSValue api;
// The last result, parked here until the host reads it via out_ptr/out_len.
static char *out;
static size_t out_len;

// ---- Helpers ----------------------------------------------------------------

// Copies a string into `out`, replacing the previous result.
static void set_out(const char *s, size_t len)
{
    free(out);                 // drop the previous result (free(NULL) is a no-op)
    out = malloc(len + 1);     // +1 for a trailing zero byte
    memcpy(out, s, len);       // copy the bytes
    out[len] = '\0';           // zero-terminate; harmless, and handy in C
    out_len = len;             // the host reads exactly this many bytes
}

// Converts a JS value to a string and stores it in `out`.
static void set_out_value(JSValueConst value)
{
    size_t len;
    // Same as String(value) in JS. Returns NULL if that conversion throws
    // (for example, an object whose toString() throws).
    const char *s = JS_ToCStringLen(ctx, &len, value);
    if (!s) {
        // The conversion left an exception on the context. Collect and drop it.
        JS_FreeValue(ctx, JS_GetException(ctx));
        set_out("<value cannot be converted to a string>", 39);
        return;
    }
    set_out(s, len);           // copy into our own buffer
    JS_FreeCString(ctx, s);    // QuickJS owns `s`; hand it back
}

// The error path. QuickJS functions don't throw in C: they return JS_EXCEPTION
// and leave the error stored on the context. This collects that error, formats
// it as "Name: message\n<stack>", stores it in `out`, and returns status 1.
static int fail(void)
{
    // Take the stored exception. We now own this JSValue and must free it.
    JSValue error = JS_GetException(ctx);
    // Only Error objects have a stack. Anything can be thrown in JS, even 42.
    JSValue stack = JS_IsError(error) ? JS_GetPropertyStr(ctx, error, "stack") : JS_UNDEFINED;
    // String(error) gives "TypeError: message" for Error objects.
    const char *head = JS_ToCString(ctx, error);
    // The stack is a string of "    at fn (file:line:col)" lines.
    const char *frames = JS_IsString(stack) ? JS_ToCString(ctx, stack) : NULL;
    // If String(error) itself threw, drop that second exception too.
    if (!head) JS_FreeValue(ctx, JS_GetException(ctx));

    // Fall back to placeholders so we always produce some text.
    const char *h = head ? head : "<exception cannot be converted to a string>";
    const char *f = frames ? frames : "";
    size_t hlen = strlen(h), flen = strlen(f);

    // Build "head\nframes" in a scratch buffer.
    char *text = malloc(hlen + 1 + flen + 1);
    memcpy(text, h, hlen);
    text[hlen] = '\n';
    memcpy(text + hlen + 1, f, flen);
    // No frames: leave off the newline.
    set_out(text, flen ? hlen + 1 + flen : hlen);
    free(text);

    // Release everything we took. Every JSValue and C string we received
    // from QuickJS is reference-counted or owned, and must go back.
    if (head) JS_FreeCString(ctx, head);
    if (frames) JS_FreeCString(ctx, frames);
    JS_FreeValue(ctx, stack);  // freeing JS_UNDEFINED is a no-op
    JS_FreeValue(ctx, error);
    return 1;
}

// ---- Exports ----------------------------------------------------------------

// The host can't call malloc (it isn't exported), so it asks for buffers here.
// Allocates len + 1 bytes and zeroes the last one: JS_Eval requires source to
// be zero-terminated, so the host never has to think about it.
EXPORT("alloc")
char *alloc(size_t len)
{
    char *p = malloc(len + 1);
    if (p) p[len] = '\0';      // malloc can return NULL; the host checks for 0
    return p;                  // returned to the host as a plain offset
}

// A wasm function returns one number, but a string needs two: where and how
// long. So the host fetches them separately, then reads the bytes itself.
EXPORT("out_ptr")
const char *out_ptr(void) { return out; }

EXPORT("out_len")
size_t out_len_(void) { return out_len; } // trailing _ avoids clashing with the global

// Starts the engine and evaluates the prelude. Called once per VM.
EXPORT("init")
int init(char *src, size_t len)
{
    rt = JS_NewRuntime();      // the engine: heap, GC, job queue
    // Cap the JS stack. Low enough that QuickJS throws a catchable RangeError
    // before wasmtime's own 1 MB wasm stack runs out and traps the whole VM.
    JS_SetMaxStackSize(rt, 256 * 1024);
    ctx = JS_NewContext(rt);   // a fresh global object with all the built-ins
    // Remove the globals QuickJS adds beyond ECMAScript. The codemode runtime protocol
    // promises scripts the same globals in every engine.
    static const char *extras[] = {
        "queueMicrotask", "performance", "DOMException", "atob", "btoa", "InternalError",
    };
    JSValue global = JS_GetGlobalObject(ctx);
    for (size_t i = 0; i < sizeof extras / sizeof *extras; i++) {
        JSAtom atom = JS_NewAtom(ctx, extras[i]);
        JS_DeleteProperty(ctx, global, atom, 0); // 0: no throw if it can't be deleted
        JS_FreeAtom(ctx, atom);
    }
    JS_FreeValue(ctx, global);
    // Run the prelude source. It's written as one expression, so the result
    // is the object it evaluates to: the methods call() will invoke.
    // "prelude.js" is only the file name shown in stack traces.
    // JS_EVAL_TYPE_GLOBAL means a classic script, not an ES module.
    api = JS_Eval(ctx, src, len, "prelude.js", JS_EVAL_TYPE_GLOBAL);
    free(src);                 // we own the buffer from alloc(); done with it
    if (JS_IsException(api)) return fail(); // prelude threw or didn't parse
    set_out("", 0);            // success has no output; clear any stale result
    return 0;
}

// Calls api[name](arg), drains the job queue, then returns api.flush().
EXPORT("call")
int call(char *name, size_t name_len, char *arg, size_t arg_len)
{
    // Property names are looked up by atom (an interned string), not raw text.
    JSAtom method = JS_NewAtomLen(ctx, name, name_len);
    // Wrap the argument bytes as a JS string. It holds JSON text, but the shim
    // doesn't care: parsing is the prelude's job.
    JSValue argument = JS_NewStringLen(ctx, arg, arg_len);
    free(name);                // both are copied into QuickJS now
    free(arg);

    // 1. Call the method. In JS terms: api[name](argument).
    JSValue result = JS_Invoke(ctx, api, method, 1, (JSValueConst *)&argument);
    JS_FreeAtom(ctx, method);  // atoms are reference-counted too
    JS_FreeValue(ctx, argument);
    if (JS_IsException(result)) return fail(); // the method threw, or doesn't exist
    // Results travel through the outbox, not return values, so discard this.
    JS_FreeValue(ctx, result);

    // 2. Drain the job queue. When a promise settles, the code waiting on it
    // (.then callbacks, the rest of an async function after an await) is
    // queued as a job. The engine never runs these on its own: running them
    // is the host's job, and here we are the host. Jobs can queue more jobs,
    // so loop until the queue is empty (return value 0).
    JSContext *job_ctx;        // the context a job ran in; always ours here
    int ran;                   // 1 = ran a job, 0 = queue empty, -1 = job threw
    while ((ran = JS_ExecutePendingJob(rt, &job_ctx)) != 0) {
        // A job threw. That error already rejected whatever promise the job
        // was settling, so the script sees it there. Drop the stored copy.
        if (ran < 0) JS_FreeValue(job_ctx, JS_GetException(job_ctx));
    }

    // 3. Collect the outbox. In JS terms: api.flush().
    JSAtom flush = JS_NewAtom(ctx, "flush");
    JSValue events = JS_Invoke(ctx, api, flush, 0, NULL);
    JS_FreeAtom(ctx, flush);
    if (JS_IsException(events)) return fail(); // flush threw: a prelude bug
    set_out_value(events);     // park the string for the host to read
    JS_FreeValue(ctx, events);
    return 0;
}

# Modified copy of ipc-channel 0.23.2

Original: <https://github.com/servo/ipc-channel>, under the MIT and Apache 2.0 licenses.

On Windows, the original gives handles to another process by opening it with the right to duplicate
handles, which is enough to take control of it. A page could then leave its sandbox. Here, sandboxed
processes never open the one they talk to: see `src/platform/windows/sandbox.rs`.

On Linux, sandboxed processes cannot connect to the main one: they give the number of a socket that
is already connected instead of a name. See `connect` in `src/platform/unix/mod.rs`.

Everything else is unchanged, apart from the benchmarks and integration tests, left out.
To be updated along with Servo.

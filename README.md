# keral

`keral` is an early Rust wrapper around `liblkl.so` with two concrete pieces in place:

- direct LKL-backed file access for simple inspection commands like `cat` and `ls`
- a ptrace proof-of-concept that redirects selected filesystem syscalls into LKL while the traced process otherwise keeps running on the host

That second part is intentionally narrow. LKL does not provide a normal user-process environment, so this prototype focuses on redirecting `/proc` and `/sys` style access rather than claiming full bash or dynamic-loader compatibility yet.

## Commands

```bash
cargo run -- cat /proc/version
cargo run -- ls /proc
cargo run -- trace -- /bin/cat /proc/version
cargo run -- trace --prefix /proc --prefix /sys -- /bin/ls -1 /proc
```

## Current trace behavior

The ptrace path currently emulates a small syscall set against LKL:

- `openat`
- `close`
- `read`
- `write`
- `lseek`
- `getdents64`
- `fstat`
- `newfstatat`

Only paths under configured prefixes are redirected. By default those prefixes are `/proc` and `/sys`.

## Why this shape

LKL is great at exposing kernel subsystems through its syscall API, but it is not a drop-in full process runtime. In practice that means a useful first attempt is to:

1. boot LKL once
2. mount the LKL kernel views we care about
3. intercept a traced process's filesystem syscalls
4. translate a targeted subset into LKL calls

That is what this repo now does.

use std::collections::HashMap;
use std::env;
use std::ffi::{CString, c_char, c_int, c_long, c_void};
use std::io::{self, Write};
use std::mem;
use std::process;
use std::ptr;

const SYNTHETIC_FD_BASE: i32 = 100_000;
const MAX_STRING_LEN: usize = 4096;
const LKL_CMDLINE: &str = "mem=128M quiet loglevel=0";

#[repr(C)]
struct LinuxDirent64 {
    d_ino: u64,
    d_off: i64,
    d_reclen: u16,
    d_type: u8,
}

unsafe extern "C" {
    fn keral_lkl_boot(cmdline: *const c_char) -> c_int;
    fn keral_lkl_shutdown();
    fn keral_lkl_open(path: *const c_char, flags: c_int, mode: c_int) -> c_long;
    fn keral_lkl_close(fd: c_int) -> c_long;
    fn keral_lkl_read(fd: c_int, buf: *mut c_void, len: usize) -> c_long;
    fn keral_lkl_write(fd: c_int, buf: *const c_void, len: usize) -> c_long;
    fn keral_lkl_lseek(fd: c_int, offset: i64, whence: c_int) -> i64;
    fn keral_lkl_getdents64(fd: c_int, buf: *mut c_void, count: u32) -> c_long;
    fn keral_lkl_fstat(fd: c_int, out: *mut libc::stat) -> c_long;
    fn keral_lkl_fstatat(
        dirfd: c_int,
        path: *const c_char,
        out: *mut libc::stat,
        flags: c_int,
    ) -> c_long;
}

struct LklGuard;

impl LklGuard {
    fn boot() -> Result<Self, String> {
        let cmdline = CString::new(LKL_CMDLINE).unwrap();
        let rc = unsafe { keral_lkl_boot(cmdline.as_ptr()) };
        if rc < 0 {
            return Err(format!("failed to boot LKL: {}", -rc));
        }
        Ok(Self)
    }
}

impl Drop for LklGuard {
    fn drop(&mut self) {
        unsafe { keral_lkl_shutdown() };
    }
}

#[derive(Clone, Copy)]
enum PendingAction {
    Skip { result: i64 },
}

#[derive(Default)]
struct TraceState {
    synthetic_fds: HashMap<i32, i32>,
    next_synthetic_fd: i32,
    pending: Option<PendingAction>,
    entering: bool,
}

impl TraceState {
    fn new() -> Self {
        Self {
            synthetic_fds: HashMap::new(),
            next_synthetic_fd: SYNTHETIC_FD_BASE,
            pending: None,
            entering: true,
        }
    }

    fn alloc_fd(&mut self, lkl_fd: i32) -> i32 {
        let fd = self.next_synthetic_fd;
        self.next_synthetic_fd += 1;
        self.synthetic_fds.insert(fd, lkl_fd);
        fd
    }

    fn lkl_fd(&self, synthetic_fd: i32) -> Option<i32> {
        self.synthetic_fds.get(&synthetic_fd).copied()
    }

    fn remove_fd(&mut self, synthetic_fd: i32) -> Option<i32> {
        self.synthetic_fds.remove(&synthetic_fd)
    }
}

fn main() {
    if let Err(err) = run() {
        eprintln!("keral: {err}");
        process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut args = env::args().skip(1).collect::<Vec<_>>();
    if args.is_empty() {
        return Err(usage());
    }

    let cmd = args.remove(0);
    match cmd.as_str() {
        "cat" => {
            if args.len() != 1 {
                return Err("usage: keral cat <path>".into());
            }
            let _guard = LklGuard::boot()?;
            cmd_cat(&args[0])
        }
        "ls" => {
            if args.len() > 1 {
                return Err("usage: keral ls [path]".into());
            }
            let _guard = LklGuard::boot()?;
            cmd_ls(args.first().map(String::as_str).unwrap_or("/proc"))
        }
        "trace" => cmd_trace(args),
        _ => Err(usage()),
    }
}

fn usage() -> String {
    "usage: keral <cat|ls|trace> ...".into()
}

fn cmd_cat(path: &str) -> Result<(), String> {
    let c_path = CString::new(path).map_err(|_| "path contains NUL byte".to_string())?;
    let fd = unsafe { keral_lkl_open(c_path.as_ptr(), libc::O_RDONLY, 0) };
    if fd < 0 {
        return Err(format!("open({path}) failed: {}", -fd));
    }

    let mut stdout = io::stdout().lock();
    let mut buf = vec![0_u8; 8192];

    loop {
        let rc = unsafe { keral_lkl_read(fd as i32, buf.as_mut_ptr().cast(), buf.len()) };
        if rc < 0 {
            unsafe {
                keral_lkl_close(fd as i32);
            }
            return Err(format!("read({path}) failed: {}", -rc));
        }
        if rc == 0 {
            break;
        }
        if let Err(err) = stdout.write_all(&buf[..rc as usize]) {
            unsafe {
                keral_lkl_close(fd as i32);
            }
            if err.kind() == io::ErrorKind::BrokenPipe {
                return Ok(());
            }
            return Err(format!("stdout write failed: {err}"));
        }
    }

    let rc = unsafe { keral_lkl_close(fd as i32) };
    if rc < 0 {
        return Err(format!("close({path}) failed: {}", -rc));
    }

    Ok(())
}

fn cmd_ls(path: &str) -> Result<(), String> {
    let c_path = CString::new(path).map_err(|_| "path contains NUL byte".to_string())?;
    let fd = unsafe { keral_lkl_open(c_path.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY, 0) };
    if fd < 0 {
        return Err(format!("open({path}) failed: {}", -fd));
    }

    let mut stdout = io::stdout().lock();
    let mut buf = vec![0_u8; 8192];
    loop {
        let rc =
            unsafe { keral_lkl_getdents64(fd as i32, buf.as_mut_ptr().cast(), buf.len() as u32) };
        if rc < 0 {
            unsafe {
                keral_lkl_close(fd as i32);
            }
            return Err(format!("getdents64({path}) failed: {}", -rc));
        }
        if rc == 0 {
            break;
        }

        let mut offset = 0usize;
        while offset < rc as usize {
            let dirent = unsafe { &*(buf.as_ptr().add(offset) as *const LinuxDirent64) };
            let name_ptr =
                unsafe { (dirent as *const _ as *const u8).add(mem::size_of::<LinuxDirent64>()) };
            let name = read_c_string_bytes(name_ptr);
            if !name.is_empty() {
                if let Err(err) = writeln!(stdout, "{name}") {
                    unsafe {
                        keral_lkl_close(fd as i32);
                    }
                    if err.kind() == io::ErrorKind::BrokenPipe {
                        return Ok(());
                    }
                    return Err(format!("stdout write failed: {err}"));
                }
            }
            if dirent.d_reclen == 0 {
                break;
            }
            offset += dirent.d_reclen as usize;
        }
    }

    let rc = unsafe { keral_lkl_close(fd as i32) };
    if rc < 0 {
        return Err(format!("close({path}) failed: {}", -rc));
    }

    Ok(())
}

fn read_c_string_bytes(ptr: *const u8) -> String {
    let mut len = 0usize;
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).into_owned()
    }
}

fn cmd_trace(mut args: Vec<String>) -> Result<(), String> {
    let mut prefixes = vec!["/proc".to_string(), "/sys".to_string()];
    let mut command = Vec::new();

    let mut i = 0usize;
    while i < args.len() {
        if args[i] == "--" {
            command.extend(args.drain(i + 1..));
            break;
        }
        if args[i] == "--prefix" {
            if i + 1 >= args.len() {
                return Err("trace: --prefix requires a value".into());
            }
            prefixes.push(args[i + 1].clone());
            args.drain(i..=i + 1);
            continue;
        }
        i += 1;
    }

    if command.is_empty() {
        command = args;
    }

    if command.is_empty() {
        return Err("usage: keral trace [--prefix /proc]... -- command [args...]".into());
    }

    let _guard = LklGuard::boot()?;
    trace_command(&command, &prefixes)
}

fn trace_command(command: &[String], prefixes: &[String]) -> Result<(), String> {
    let cstrings = command
        .iter()
        .map(|arg| {
            CString::new(arg.as_bytes()).map_err(|_| format!("argument contains NUL byte: {arg}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut argv = cstrings.iter().map(|s| s.as_ptr()).collect::<Vec<_>>();
    argv.push(ptr::null());

    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(format!("fork failed: {}", io::Error::last_os_error()));
    }

    if pid == 0 {
        unsafe {
            if libc::ptrace(
                libc::PTRACE_TRACEME,
                0,
                ptr::null_mut::<c_void>(),
                ptr::null_mut::<c_void>(),
            ) < 0
            {
                libc::_exit(127);
            }
            libc::raise(libc::SIGSTOP);
            libc::execvp(cstrings[0].as_ptr(), argv.as_ptr());
            libc::_exit(127);
        }
    }

    trace_parent(pid, prefixes)
}

fn trace_parent(pid: libc::pid_t, prefixes: &[String]) -> Result<(), String> {
    wait_for_stop(pid)?;
    let options = libc::PTRACE_O_TRACESYSGOOD;
    ptrace_request(
        libc::PTRACE_SETOPTIONS,
        pid,
        ptr::null_mut(),
        options as usize as *mut c_void,
    )?;

    let mut state = TraceState::new();
    let mut deliver_signal = 0;

    loop {
        let signal_ptr = if deliver_signal == 0 {
            ptr::null_mut()
        } else {
            deliver_signal as usize as *mut c_void
        };
        ptrace_request(libc::PTRACE_SYSCALL, pid, ptr::null_mut(), signal_ptr)?;
        deliver_signal = 0;

        let mut status = 0;
        let waited = unsafe { libc::waitpid(pid, &mut status, 0) };
        if waited < 0 {
            return Err(format!("waitpid failed: {}", io::Error::last_os_error()));
        }

        if libc::WIFEXITED(status) {
            let code = libc::WEXITSTATUS(status);
            if code == 0 {
                return Ok(());
            }
            return Err(format!("traced command exited with status {code}"));
        }

        if libc::WIFSIGNALED(status) {
            return Err(format!(
                "traced command killed by signal {}",
                libc::WTERMSIG(status)
            ));
        }

        if !libc::WIFSTOPPED(status) {
            continue;
        }

        let sig = libc::WSTOPSIG(status);
        if sig == (libc::SIGTRAP | 0x80) {
            handle_syscall_stop(pid, prefixes, &mut state)?;
            continue;
        }
        if sig == libc::SIGTRAP || sig == libc::SIGSTOP {
            continue;
        }
        deliver_signal = sig;
    }
}

fn handle_syscall_stop(
    pid: libc::pid_t,
    prefixes: &[String],
    state: &mut TraceState,
) -> Result<(), String> {
    let mut regs = read_regs(pid)?;

    if state.entering {
        if let Some(action) = emulate_syscall_entry(pid, prefixes, state, &mut regs)? {
            write_regs(pid, &regs)?;
            state.pending = Some(action);
        }
    } else if let Some(PendingAction::Skip { result }) = state.pending.take() {
        regs.rax = result as u64;
        write_regs(pid, &regs)?;
    }

    state.entering = !state.entering;
    Ok(())
}

fn emulate_syscall_entry(
    pid: libc::pid_t,
    prefixes: &[String],
    state: &mut TraceState,
    regs: &mut libc::user_regs_struct,
) -> Result<Option<PendingAction>, String> {
    match regs.orig_rax as i64 {
        x if x == libc::SYS_openat => {
            let path = read_child_cstring(pid, regs.rsi as usize, MAX_STRING_LEN)?;
            if !path_matches_prefixes(&path, prefixes) {
                return Ok(None);
            }
            let c_path =
                CString::new(path.as_bytes()).map_err(|_| "path contains NUL byte".to_string())?;
            let rc = unsafe { keral_lkl_open(c_path.as_ptr(), regs.rdx as i32, regs.r10 as i32) };
            let result = if rc >= 0 {
                state.alloc_fd(rc as i32) as i64
            } else {
                rc as i64
            };
            skip_syscall(regs, result);
            Ok(Some(PendingAction::Skip { result }))
        }
        x if x == libc::SYS_close => {
            let fd = regs.rdi as i32;
            let Some(lkl_fd) = state.remove_fd(fd) else {
                return Ok(None);
            };
            let rc = unsafe { keral_lkl_close(lkl_fd) };
            let result = rc as i64;
            skip_syscall(regs, result);
            Ok(Some(PendingAction::Skip { result }))
        }
        x if x == libc::SYS_read => {
            let fd = regs.rdi as i32;
            let Some(lkl_fd) = state.lkl_fd(fd) else {
                return Ok(None);
            };
            let mut buf = vec![0_u8; regs.rdx as usize];
            let rc = unsafe { keral_lkl_read(lkl_fd, buf.as_mut_ptr().cast(), buf.len()) };
            if rc > 0 {
                write_child_memory(pid, regs.rsi as usize, &buf[..rc as usize])?;
            }
            let result = rc as i64;
            skip_syscall(regs, result);
            Ok(Some(PendingAction::Skip { result }))
        }
        x if x == libc::SYS_write => {
            let fd = regs.rdi as i32;
            let Some(lkl_fd) = state.lkl_fd(fd) else {
                return Ok(None);
            };
            let buf = read_child_memory(pid, regs.rsi as usize, regs.rdx as usize)?;
            let rc = unsafe { keral_lkl_write(lkl_fd, buf.as_ptr().cast(), buf.len()) };
            let result = rc as i64;
            skip_syscall(regs, result);
            Ok(Some(PendingAction::Skip { result }))
        }
        x if x == libc::SYS_lseek => {
            let fd = regs.rdi as i32;
            let Some(lkl_fd) = state.lkl_fd(fd) else {
                return Ok(None);
            };
            let rc = unsafe { keral_lkl_lseek(lkl_fd, regs.rsi as i64, regs.rdx as i32) };
            let result = rc as i64;
            skip_syscall(regs, result);
            Ok(Some(PendingAction::Skip { result }))
        }
        x if x == libc::SYS_getdents64 => {
            let fd = regs.rdi as i32;
            let Some(lkl_fd) = state.lkl_fd(fd) else {
                return Ok(None);
            };
            let mut buf = vec![0_u8; regs.rdx as usize];
            let rc =
                unsafe { keral_lkl_getdents64(lkl_fd, buf.as_mut_ptr().cast(), buf.len() as u32) };
            if rc > 0 {
                write_child_memory(pid, regs.rsi as usize, &buf[..rc as usize])?;
            }
            let result = rc as i64;
            skip_syscall(regs, result);
            Ok(Some(PendingAction::Skip { result }))
        }
        x if x == libc::SYS_newfstatat => {
            let dirfd = regs.rdi as i32;
            let path = read_child_cstring(pid, regs.rsi as usize, MAX_STRING_LEN)?;
            let synthetic_dirfd = state.lkl_fd(dirfd).unwrap_or(dirfd);
            if !path_matches_prefixes(&path, prefixes) && state.lkl_fd(dirfd).is_none() {
                return Ok(None);
            }
            let c_path =
                CString::new(path.as_bytes()).map_err(|_| "path contains NUL byte".to_string())?;
            let mut st = unsafe { mem::zeroed::<libc::stat>() };
            let rc = unsafe {
                keral_lkl_fstatat(synthetic_dirfd, c_path.as_ptr(), &mut st, regs.r10 as i32)
            };
            if rc == 0 {
                let bytes = unsafe {
                    std::slice::from_raw_parts(
                        (&st as *const libc::stat).cast::<u8>(),
                        mem::size_of::<libc::stat>(),
                    )
                };
                write_child_memory(pid, regs.rdx as usize, bytes)?;
            }
            let result = rc as i64;
            skip_syscall(regs, result);
            Ok(Some(PendingAction::Skip { result }))
        }
        x if x == libc::SYS_fstat => {
            let fd = regs.rdi as i32;
            let Some(lkl_fd) = state.lkl_fd(fd) else {
                return Ok(None);
            };
            let mut st = unsafe { mem::zeroed::<libc::stat>() };
            let rc = unsafe { keral_lkl_fstat(lkl_fd, &mut st) };
            if rc == 0 {
                let bytes = unsafe {
                    std::slice::from_raw_parts(
                        (&st as *const libc::stat).cast::<u8>(),
                        mem::size_of::<libc::stat>(),
                    )
                };
                write_child_memory(pid, regs.rsi as usize, bytes)?;
            }
            let result = rc as i64;
            skip_syscall(regs, result);
            Ok(Some(PendingAction::Skip { result }))
        }
        _ => Ok(None),
    }
}

fn skip_syscall(regs: &mut libc::user_regs_struct, result: i64) {
    regs.orig_rax = u64::MAX;
    regs.rax = result as u64;
}

fn path_matches_prefixes(path: &str, prefixes: &[String]) -> bool {
    prefixes
        .iter()
        .any(|prefix| path_matches_prefix(path, prefix))
}

fn path_matches_prefix(path: &str, prefix: &str) -> bool {
    path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn read_child_cstring(pid: libc::pid_t, addr: usize, max_len: usize) -> Result<String, String> {
    let mut bytes = Vec::new();
    let word_size = mem::size_of::<libc::c_long>();
    let mut offset = 0usize;

    while offset < max_len {
        let data = unsafe {
            errno_reset();
            libc::ptrace(
                libc::PTRACE_PEEKDATA,
                pid,
                (addr + offset) as *mut c_void,
                ptr::null_mut::<c_void>(),
            )
        };
        if data == -1 && errno_value() != 0 {
            return Err(format!(
                "ptrace(PEEKDATA) failed: {}",
                io::Error::last_os_error()
            ));
        }

        let chunk = data.to_ne_bytes();
        for byte in chunk.iter().take(word_size) {
            if *byte == 0 {
                return String::from_utf8(bytes)
                    .map_err(|_| "child string was not valid UTF-8".to_string());
            }
            bytes.push(*byte);
            if bytes.len() >= max_len {
                break;
            }
        }
        offset += word_size;
    }

    Err("child string exceeded maximum length".into())
}

fn read_child_memory(pid: libc::pid_t, remote_addr: usize, len: usize) -> Result<Vec<u8>, String> {
    let mut buf = vec![0_u8; len];
    let local = libc::iovec {
        iov_base: buf.as_mut_ptr().cast(),
        iov_len: buf.len(),
    };
    let remote = libc::iovec {
        iov_base: remote_addr as *mut c_void,
        iov_len: len,
    };
    let rc = unsafe { libc::process_vm_readv(pid, &local, 1, &remote, 1, 0) };
    if rc < 0 {
        return Err(format!(
            "process_vm_readv failed: {}",
            io::Error::last_os_error()
        ));
    }
    buf.truncate(rc as usize);
    Ok(buf)
}

fn write_child_memory(pid: libc::pid_t, remote_addr: usize, data: &[u8]) -> Result<(), String> {
    let local = libc::iovec {
        iov_base: data.as_ptr() as *mut c_void,
        iov_len: data.len(),
    };
    let remote = libc::iovec {
        iov_base: remote_addr as *mut c_void,
        iov_len: data.len(),
    };
    let rc = unsafe { libc::process_vm_writev(pid, &local, 1, &remote, 1, 0) };
    if rc < 0 {
        return Err(format!(
            "process_vm_writev failed: {}",
            io::Error::last_os_error()
        ));
    }
    if rc as usize != data.len() {
        return Err(format!(
            "short process_vm_writev: wrote {rc} of {}",
            data.len()
        ));
    }
    Ok(())
}

fn wait_for_stop(pid: libc::pid_t) -> Result<(), String> {
    let mut status = 0;
    let waited = unsafe { libc::waitpid(pid, &mut status, 0) };
    if waited < 0 {
        return Err(format!("waitpid failed: {}", io::Error::last_os_error()));
    }
    if libc::WIFSTOPPED(status) {
        return Ok(());
    }
    Err("child did not stop as expected".into())
}

fn read_regs(pid: libc::pid_t) -> Result<libc::user_regs_struct, String> {
    let mut regs = unsafe { mem::zeroed::<libc::user_regs_struct>() };
    ptrace_request(
        libc::PTRACE_GETREGS,
        pid,
        ptr::null_mut(),
        (&mut regs as *mut libc::user_regs_struct).cast(),
    )?;
    Ok(regs)
}

fn write_regs(pid: libc::pid_t, regs: &libc::user_regs_struct) -> Result<(), String> {
    ptrace_request(
        libc::PTRACE_SETREGS,
        pid,
        ptr::null_mut(),
        (regs as *const libc::user_regs_struct as *mut libc::user_regs_struct).cast(),
    )
}

fn ptrace_request(
    request: libc::c_uint,
    pid: libc::pid_t,
    addr: *mut c_void,
    data: *mut c_void,
) -> Result<(), String> {
    let rc = unsafe { libc::ptrace(request, pid, addr, data) };
    if rc < 0 {
        return Err(format!(
            "ptrace request {request} failed: {}",
            io::Error::last_os_error()
        ));
    }
    Ok(())
}

fn errno_reset() {
    unsafe {
        *libc::__errno_location() = 0;
    }
}

fn errno_value() -> i32 {
    unsafe { *libc::__errno_location() }
}

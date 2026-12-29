// The viewer under a pseudo-terminal, as a terminal app runs it: the input thread waits for keys
// instead of spinning (macOS's poll reports `/dev/tty` invalid at once, which once read as
// "readable" and pinned a core for the whole session), and `q` quits.
use std::ffi::CString;
use std::io::Read;
use std::os::fd::{FromRawFd, OwnedFd};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

struct Child {
    pid: libc::pid_t,
    master: OwnedFd,
}

/// Runs scribe on `args` in a new session whose controlling terminal is a fresh pseudo-terminal,
/// with the terminal on stdin, stdout and stderr.
fn spawn_under_terminal(args: &[&str]) -> Child {
    let program = CString::new(env!("CARGO_BIN_EXE_scribe")).unwrap();
    let mut argv: Vec<CString> = vec![program.clone()];
    argv.extend(args.iter().map(|arg| CString::new(*arg).unwrap()));
    let mut env: Vec<CString> = std::env::vars()
        .filter(|(key, _)| key != "TERM" && key != "XDG_CONFIG_HOME")
        .map(|(key, value)| CString::new(format!("{key}={value}")).unwrap())
        .collect();
    env.push(CString::new("TERM=xterm-256color").unwrap());
    let config_home = std::env::temp_dir().join(format!("scribe-terminal-{}", std::process::id()));
    std::fs::create_dir_all(config_home.join("scribe")).unwrap();
    // No test asks GitHub for a newer version.
    std::fs::write(
        config_home.join("scribe/config.toml"),
        "update-check = false\n",
    )
    .unwrap();
    env.push(CString::new(format!("XDG_CONFIG_HOME={}", config_home.display())).unwrap());
    let mut argv_ptrs: Vec<*const libc::c_char> = argv.iter().map(|arg| arg.as_ptr()).collect();
    argv_ptrs.push(std::ptr::null());
    let mut env_ptrs: Vec<*const libc::c_char> = env.iter().map(|var| var.as_ptr()).collect();
    env_ptrs.push(std::ptr::null());
    let mut size = libc::winsize {
        ws_row: 24,
        ws_col: 80,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let mut master: libc::c_int = -1;
    // SAFETY: forkpty creates the pseudo-terminal and forks; the child only calls execve with
    // pointers built before the fork (no allocation after it), then _exit on failure. `size`
    // outlives the call and forkpty only reads it: a raw pointer, since libc declares winp as
    // *mut winsize on Apple and *const on Linux (`&mut size` makes Linux clippy ask for `&size`,
    // which does not compile on Apple).
    let pid = unsafe {
        libc::forkpty(
            &mut master,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut size,
        )
    };
    assert!(
        pid >= 0,
        "forkpty failed: {}",
        std::io::Error::last_os_error()
    );
    if pid == 0 {
        // SAFETY: the vectors outlive the call and are NULL-terminated; execve does not return on success.
        unsafe {
            libc::execve(program.as_ptr(), argv_ptrs.as_ptr(), env_ptrs.as_ptr());
            libc::_exit(127);
        }
    }
    // SAFETY: forkpty returned this descriptor to us and nothing else owns it.
    let master = unsafe { OwnedFd::from_raw_fd(master) };
    Child { pid, master }
}

/// Keeps the terminal's output flowing so the child never blocks on a full buffer.
fn drain(master: &OwnedFd) {
    let mut file = std::fs::File::from(master.try_clone().unwrap());
    thread::spawn(move || {
        let mut sink = [0u8; 4096];
        while file.read(&mut sink).is_ok_and(|n| n > 0) {}
    });
}

/// CPU time the process has used so far, in seconds, as `ps` reports it.
fn cpu_seconds(pid: libc::pid_t) -> f64 {
    let output = Command::new("ps")
        .args(["-o", "time=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let text = text.trim();
    assert!(!text.is_empty(), "ps shows no process {pid}");
    text.split(':')
        .map(|part| part.parse::<f64>().unwrap())
        .fold(0.0, |total, part| total * 60.0 + part)
}

/// The exit status once the process ends within `limit`, None when it is still running.
fn wait_for_exit(pid: libc::pid_t, limit: Duration) -> Option<libc::c_int> {
    let deadline = Instant::now() + limit;
    loop {
        let mut status = 0;
        // SAFETY: pid is our own child, not yet waited for.
        let waited = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        if waited == pid {
            return Some(status);
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn the_viewer_idles_under_a_terminal_and_q_quits() {
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/readme-sample.md"
    );
    let child = spawn_under_terminal(&[fixture]);
    drain(&child.master);
    // Start-up (highlighter, first frame) is not idle time: measure after it.
    thread::sleep(Duration::from_secs(1));
    assert!(
        wait_for_exit(child.pid, Duration::ZERO).is_none(),
        "scribe exited before it was asked to"
    );
    let before = cpu_seconds(child.pid);
    let idle = Duration::from_secs(2);
    thread::sleep(idle);
    let spent = cpu_seconds(child.pid) - before;
    eprintln!("idle CPU over {idle:?}: {spent:.2}s");
    assert!(
        spent < 0.5,
        "scribe used {spent:.2}s of CPU in {idle:?} of idle time: the input thread is spinning"
    );
    // SAFETY: the master descriptor is open; one byte from a stack buffer.
    let written = unsafe {
        libc::write(
            std::os::fd::AsRawFd::as_raw_fd(&child.master),
            b"q".as_ptr().cast(),
            1,
        )
    };
    assert_eq!(written, 1);
    let status =
        wait_for_exit(child.pid, Duration::from_secs(5)).expect("scribe did not quit on q");
    assert!(
        libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0,
        "exit status {status:#x}"
    );
}

// The diagram worker: one long-lived child process (`scribe --render-diagram`) renders diagrams,
// one at a time, so a render can be stopped (a thread cannot be killed; a process can) and a
// crash or runaway memory takes only the job it was on. Fonts load once, in the child.
//
// Frames on its stdin and stdout: a 4-byte big-endian length, then that many bytes. A request
// is one JSON frame; a reply is a JSON frame, then (when it succeeded) the PNG as a second frame.
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::render::{RenderRequest, Rendered, render_diagram};

/// A frame larger than this is not a reply we sent: the stream is broken.
const MAX_FRAME: usize = 64 * 1024 * 1024;

fn write_frame(out: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    let len = u32::try_from(bytes.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "frame too large"))?;
    out.write_all(&len.to_be_bytes())?;
    out.write_all(bytes)?;
    out.flush()
}

/// The next frame, or None at the end of the stream.
fn read_frame(input: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match input.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a {len}-byte frame"),
        ));
    }
    let mut bytes = vec![0u8; len];
    input.read_exact(&mut bytes)?;
    Ok(Some(bytes))
}

#[derive(Serialize, Deserialize)]
enum Reply {
    Ok(Rendered),
    Failed(String),
}

/// The child's side: render each request on stdin, reply on stdout, until stdin closes.
/// The longest one render may take in the worker before it ends itself: past the viewer's
/// 20 s deadline, which normally kills it first.
const SELF_LIMIT_SECS: u32 = 30;

pub fn serve() -> io::Result<()> {
    let mut input = BufReader::new(io::stdin().lock());
    let mut output = BufWriter::new(io::stdout().lock());
    while let Some(frame) = read_frame(&mut input)? {
        let request: RenderRequest = serde_json::from_slice(&frame).map_err(io::Error::other)?;
        // A render is killed by the viewer past its deadline; if the viewer has gone (quit
        // mid-render), the alarm ends this process instead of leaving it running.
        // SAFETY: alarm() only arms or clears this process's SIGALRM timer.
        unsafe { libc::alarm(SELF_LIMIT_SECS) };
        // A panic in the renderer fails this diagram, not the worker.
        let result = std::panic::catch_unwind(|| render_diagram(&request))
            .unwrap_or_else(|_| Err("the renderer crashed".into()));
        // SAFETY: as above.
        unsafe { libc::alarm(0) };
        match result {
            Ok(rendered) => {
                write_frame(
                    &mut output,
                    &serde_json::to_vec(&Reply::Ok(rendered.clone())).map_err(io::Error::other)?,
                )?;
                write_frame(&mut output, &rendered.png)?;
            }
            Err(e) => write_frame(
                &mut output,
                &serde_json::to_vec(&Reply::Failed(e)).map_err(io::Error::other)?,
            )?,
        }
    }
    Ok(())
}

/// One render to do: an id the caller matches results by.
pub struct Job {
    pub id: u64,
    pub request: RenderRequest,
}

pub struct Finished {
    pub id: u64,
    pub result: Result<Rendered, String>,
    /// It was stopped at the deadline (the worker was killed).
    pub timed_out: bool,
}

/// The running child and the thread reading its replies.
struct Process {
    child: Child,
    stdin: ChildStdin,
    replies: Receiver<io::Result<Reply>>,
}

impl Process {
    fn spawn() -> io::Result<Process> {
        let exe = std::env::current_exe()?;
        let mut child = Command::new(exe)
            .arg("--render-diagram")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Its stderr would land on the viewer's screen.
            .stderr(Stdio::null())
            // Its own process group: a Ctrl-C typed in the editor must not kill it.
            .process_group(0)
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("no stdin for the worker"))?;
        let mut stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("no stdout for the worker"))?,
        );
        let (tx, replies) = mpsc::channel();
        thread::spawn(move || {
            loop {
                let reply = read_reply(&mut stdout);
                let end = !matches!(reply, Ok(Some(_)));
                let message = match reply {
                    Ok(Some(r)) => Ok(r),
                    Ok(None) => Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the renderer exited",
                    )),
                    Err(e) => Err(e),
                };
                if tx.send(message).is_err() || end {
                    return;
                }
            }
        });
        Ok(Process {
            child,
            stdin,
            replies,
        })
    }

    fn kill(mut self) {
        // It may already be gone; then there is nothing to kill or wait for.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_reply(input: &mut impl Read) -> io::Result<Option<Reply>> {
    let Some(head) = read_frame(input)? else {
        return Ok(None);
    };
    let reply: Reply = serde_json::from_slice(&head).map_err(io::Error::other)?;
    match reply {
        Reply::Ok(mut rendered) => {
            let png = read_frame(input)?.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the renderer stopped mid-reply",
                )
            })?;
            rendered.png = png;
            Ok(Some(Reply::Ok(rendered)))
        }
        failed => Ok(Some(failed)),
    }
}

/// Start the thread that owns the worker process. Jobs sent to it are rendered one at a time;
/// each gets `deadline`, past which the worker is killed (the next job starts a fresh one).
/// `deliver` returns false once nobody listens, which ends the thread and the worker.
pub fn spawn_renderer(
    deadline: Duration,
    deliver: impl Fn(Finished) -> bool + Send + 'static,
) -> Sender<Job> {
    let (tx, jobs) = mpsc::channel::<Job>();
    thread::spawn(move || {
        let mut process: Option<Process> = None;
        for job in jobs {
            let finished = render_one(&mut process, &job, deadline);
            if !deliver(finished) {
                break;
            }
        }
        if let Some(p) = process {
            p.kill();
        }
    });
    tx
}

fn render_one(process: &mut Option<Process>, job: &Job, deadline: Duration) -> Finished {
    let failed = |message: String| Finished {
        id: job.id,
        result: Err(message),
        timed_out: false,
    };
    let request = match serde_json::to_vec(&job.request) {
        Ok(bytes) => bytes,
        Err(e) => return failed(e.to_string()),
    };
    // A worker that died while idle (killed from outside) fails the write: start a fresh one and
    // send the job again, once.
    let mut attempt = 0;
    loop {
        attempt += 1;
        if process.is_none() {
            match Process::spawn() {
                Ok(p) => *process = Some(p),
                Err(e) => return failed(format!("cannot start the renderer: {e}")),
            }
        }
        let Some(p) = process.as_mut() else {
            return failed("no renderer".into());
        };
        let Err(e) = write_frame(&mut p.stdin, &request) else {
            break;
        };
        if let Some(dead) = process.take() {
            dead.kill();
        }
        if attempt == 2 {
            return failed(format!("the renderer stopped: {e}"));
        }
    }
    let Some(p) = process.as_mut() else {
        return failed("no renderer".into());
    };
    match p.replies.recv_timeout(deadline) {
        Ok(Ok(Reply::Ok(rendered))) => Finished {
            id: job.id,
            result: Ok(rendered),
            timed_out: false,
        },
        Ok(Ok(Reply::Failed(error))) => failed(error),
        Ok(Err(e)) => {
            if let Some(dead) = process.take() {
                dead.kill();
            }
            failed(format!("the renderer stopped: {e}"))
        }
        Err(RecvTimeoutError::Disconnected) => {
            if let Some(dead) = process.take() {
                dead.kill();
            }
            failed("the renderer stopped".into())
        }
        Err(RecvTimeoutError::Timeout) => {
            if let Some(stuck) = process.take() {
                stuck.kill();
            }
            Finished {
                id: job.id,
                result: Err(format!(
                    "gave up after {} s (too many edges to lay out)",
                    deadline.as_secs()
                )),
                timed_out: true,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_and_the_end_is_none() {
        let mut buf = Vec::new();
        write_frame(&mut buf, b"hello").unwrap();
        let mut input = &buf[..];
        assert_eq!(read_frame(&mut input).unwrap(), Some(b"hello".to_vec()));
        assert_eq!(read_frame(&mut input).unwrap(), None);
    }
}

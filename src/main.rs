use clap::{CommandFactory, FromArgMatches, Parser};
use rand::RngExt;
use std::env;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;

#[derive(Parser, Debug)]
#[command(
    name = "retry",
    version,
    about = "Repeat command until a criteria is met, usually success.",
    after_help = "CRITERIA:\n  \
        success, true   Exit code is 0 (default)\n  \
        fail, false     Exit code is non-zero\n  \
        N               Exit code equals N\n  \
        N-M             Exit code is between N and M (inclusive)\n\n\
        EXAMPLES:\n  \
        retry curl -f http://localhost:8080/health\n  \
        retry -d 1,2,4,8 -t 5 -- my-flaky-job\n  \
        retry -u 0,2-4 -j 3 ./check-status.sh",
    trailing_var_arg = true,
    allow_hyphen_values = true
)]
struct Cli {
    /// Seconds to delay between attempts (comma-separated list; last value repeats)
    #[arg(
        short = 'd',
        long = "delay",
        value_name = "SECONDS",
        default_value = "10",
        value_delimiter = ','
    )]
    delay: Vec<u64>,

    /// Maximum random jitter in seconds added to each delay
    #[arg(
        short = 'j',
        long = "jitter",
        value_name = "SECONDS",
        default_value_t = 0
    )]
    jitter: u64,

    /// Custom command name shown in retry status messages
    #[arg(
        short = 'm',
        long = "message",
        value_name = "MESSAGE",
        conflicts_with = "quiet"
    )]
    message: Option<String>,

    /// Suppress retry status messages
    #[arg(short = 'q', long = "quiet")]
    quiet: bool,

    /// Maximum number of attempts (-1 for infinite)
    #[arg(
        short = 't',
        long = "times",
        value_name = "COUNT",
        default_value_t = -1,
        allow_hyphen_values = true
    )]
    times: i64,

    /// Comma-separated exit criteria that stop retrying when matched
    #[arg(
        short = 'u',
        long = "until",
        value_name = "CRITERIA",
        conflicts_with = "while_criteria",
        value_delimiter = ',',
        value_parser = parse_criterion
    )]
    until: Option<Vec<Criterion>>,

    /// Comma-separated exit criteria that continue retrying while matched
    #[arg(
        short = 'w',
        long = "while",
        value_name = "CRITERIA",
        value_delimiter = ',',
        value_parser = parse_criterion
    )]
    while_criteria: Option<Vec<Criterion>>,

    /// Command and arguments to execute
    #[arg(required = true)]
    command: Vec<String>,
}

#[derive(Clone, Debug)]
enum Criterion {
    Success,
    Fail,
    Exact(i32),
    Range(i32, i32),
}

impl Criterion {
    fn matches(&self, status: i32) -> bool {
        match self {
            Criterion::Success => status == 0,
            Criterion::Fail => status != 0,
            Criterion::Exact(code) => status == *code,
            Criterion::Range(start, end) => status >= *start && status <= *end,
        }
    }
}

fn parse_criterion(part: &str) -> Result<Criterion, String> {
    match part {
        "success" | "true" => Ok(Criterion::Success),
        "fail" | "false" => Ok(Criterion::Fail),
        _ if part.contains('-') => {
            let mut bounds = part.splitn(2, '-');
            let r1 = bounds
                .next()
                .and_then(|v| v.parse::<i32>().ok())
                .ok_or_else(|| format!("Invalid range in criteria: '{part}'"))?;
            let r2 = bounds
                .next()
                .and_then(|v| v.parse::<i32>().ok())
                .ok_or_else(|| format!("Invalid range in criteria: '{part}'"))?;
            Ok(Criterion::Range(r1, r2))
        }
        _ => {
            let code = part
                .parse::<i32>()
                .map_err(|_| format!("Invalid criteria: '{part}'"))?;
            Ok(Criterion::Exact(code))
        }
    }
}

fn invoked_bin_name() -> String {
    env::args()
        .next()
        .as_deref()
        .and_then(|arg0| Path::new(arg0).file_name())
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("retry")
        .to_string()
}

/// Spawns a signal listener that forwards SIGINT/SIGTERM to any active child PID
/// and flags `terminated` so backoff sleeps can abort immediately.
fn setup_signal_forwarding(active_pid: Arc<AtomicU32>, terminated: Arc<AtomicBool>) {
    #[cfg(unix)]
    {
        use signal_hook::consts::{SIGINT, SIGTERM};
        use signal_hook::iterator::Signals;

        if let Ok(mut signals) = Signals::new([SIGINT, SIGTERM]) {
            thread::spawn(move || {
                for sig in signals.forever() {
                    terminated.store(true, Ordering::SeqCst);
                    let pid = active_pid.load(Ordering::SeqCst);
                    if pid != 0 {
                        // SAFETY: `pid` is a live child process ID not yet reaped by `wait()`.
                        unsafe {
                            libc::kill(pid as libc::pid_t, sig);
                        }
                    }
                }
            });
        }
    }
}

enum StdinMsg {
    Data(Vec<u8>),
    Eof,
    Err(io::Error),
}

/// Reads parent stdin on a detached thread so an open/idle stdin pipe never blocks
/// attempt completion when a child exits without reading stdin.
fn spawn_stdin_reader() -> Receiver<StdinMsg> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut stdin = io::stdin();
        let mut buf = [0u8; 64 * 1024];
        loop {
            match stdin.read(&mut buf) {
                Ok(0) => {
                    let _ = tx.send(StdinMsg::Eof);
                    break;
                }
                Ok(n) => {
                    if tx.send(StdinMsg::Data(buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(StdinMsg::Err(e));
                    break;
                }
            }
        }
    });
    rx
}

fn main() -> ExitCode {
    let bin_name = invoked_bin_name();
    let matches = Cli::command().bin_name(&bin_name).get_matches();
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());

    if cli.times < -1 || cli.times == 0 {
        eprintln!("{bin_name}: Times must be bigger than 0, or -1 for infinite.");
        return ExitCode::FAILURE;
    }

    let active_pid = Arc::new(AtomicU32::new(0));
    let terminated = Arc::new(AtomicBool::new(false));
    setup_signal_forwarding(Arc::clone(&active_pid), Arc::clone(&terminated));

    let until = if cli.until.is_none() && cli.while_criteria.is_none() {
        Some(vec![Criterion::Success])
    } else {
        cli.until
    };

    let cmd_name = &cli.command[0];
    let cmd_args = &cli.command[1..];
    let display_msg = cli.message.as_deref().unwrap_or(cmd_name);

    // Retained across attempts because a pipe/stream stdin cannot be rewound on retry.
    let mut captured_stdin: Vec<u8> = Vec::new();
    let mut stdin_eof = false;
    let mut stdin_rx = spawn_stdin_reader();

    let mut remaining_times = cli.times;
    let mut delay_idx = 0;

    while remaining_times != 0 {
        if terminated.load(Ordering::SeqCst) {
            return ExitCode::from(130);
        }

        let mut child = match Command::new(cmd_name)
            .args(cmd_args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                eprintln!("{bin_name}: Could not execute '{cmd_name}', giving up: {e}");
                return ExitCode::FAILURE;
            }
        };

        active_pid.store(child.id(), Ordering::SeqCst);
        if terminated.load(Ordering::SeqCst) {
            #[cfg(unix)]
            unsafe {
                libc::kill(child.id() as libc::pid_t, libc::SIGINT);
            }
        }

        let mut child_stdin = child.stdin.take().expect("Failed to open child stdin");
        let mut child_stdout = child.stdout.take().expect("Failed to open child stdout");
        let child_exited = AtomicBool::new(false);

        // Concurrent read/write avoids OS pipe buffer deadlocks when child emits stdout while consuming stdin.
        let (stdin_result, returned_rx, returned_buf, returned_eof) = thread::scope(|s| {
            let child_exited_ref = &child_exited;
            let rx_for_attempt = stdin_rx;
            let writer_handle = s.spawn(
                move || -> (io::Result<()>, Receiver<StdinMsg>, Vec<u8>, bool) {
                    if !captured_stdin.is_empty()
                        && let Err(e) = child_stdin.write_all(&captured_stdin)
                    {
                        // Child exited early without reading all stdin; not a fatal I/O failure.
                        if e.kind() != io::ErrorKind::BrokenPipe {
                            return (Err(e), rx_for_attempt, captured_stdin, stdin_eof);
                        }
                        return (Ok(()), rx_for_attempt, captured_stdin, stdin_eof);
                    }

                    while !stdin_eof {
                        match rx_for_attempt.recv_timeout(Duration::from_millis(20)) {
                            Ok(StdinMsg::Data(chunk)) => {
                                captured_stdin.extend_from_slice(&chunk);
                                if let Err(e) = child_stdin.write_all(&chunk) {
                                    if e.kind() == io::ErrorKind::BrokenPipe {
                                        break;
                                    }
                                    return (Err(e), rx_for_attempt, captured_stdin, stdin_eof);
                                }
                            }
                            Ok(StdinMsg::Eof) => {
                                stdin_eof = true;
                                break;
                            }
                            Ok(StdinMsg::Err(e)) => {
                                return (Err(e), rx_for_attempt, captured_stdin, stdin_eof);
                            }
                            Err(RecvTimeoutError::Timeout) => {
                                if child_exited_ref.load(Ordering::Acquire) {
                                    break;
                                }
                            }
                            Err(RecvTimeoutError::Disconnected) => {
                                stdin_eof = true;
                                break;
                            }
                        }
                    }
                    drop(child_stdin);
                    (Ok(()), rx_for_attempt, captured_stdin, stdin_eof)
                },
            );

            let mut captured_stdout = Vec::new();
            let read_res = child_stdout.read_to_end(&mut captured_stdout);
            child_exited.store(true, Ordering::Release);
            let (write_res, rx_back, buf_back, eof_back) = writer_handle.join().unwrap();

            (
                read_res.and(write_res).map(|_| captured_stdout),
                rx_back,
                buf_back,
                eof_back,
            )
        });

        stdin_rx = returned_rx;
        captured_stdin = returned_buf;
        stdin_eof = returned_eof;

        let captured_stdout = match stdin_result {
            Ok(out) => out,
            Err(e) => {
                eprintln!("{bin_name}: I/O error during command execution: {e}");
                let _ = child.wait();
                active_pid.store(0, Ordering::SeqCst);
                return ExitCode::FAILURE;
            }
        };

        let status = match child.wait() {
            Ok(s) => {
                // Clear PID immediately after reaping so a late signal never targets a recycled PID.
                active_pid.store(0, Ordering::SeqCst);
                s
            }
            Err(e) => {
                active_pid.store(0, Ordering::SeqCst);
                eprintln!("{bin_name}: wait failed for '{cmd_name}', giving up: {e}");
                return ExitCode::FAILURE;
            }
        };

        if let Some(code) = status.code() {
            let done = if let Some(ref u) = until {
                u.iter().any(|c| c.matches(code))
            } else if let Some(ref w) = cli.while_criteria {
                !w.iter().any(|c| c.matches(code))
            } else {
                code == 0
            };

            if done {
                let _ = io::stdout().write_all(&captured_stdout);
                let _ = io::stdout().flush();
                return ExitCode::from(code as u8);
            }

            // Failed attempt output goes to stderr so stdout only ever receives the final successful run.
            let _ = io::stderr().write_all(&captured_stdout);
            let _ = io::stderr().flush();

            // Abort retries if the child exited with a regular status after receiving our forwarded signal.
            if terminated.load(Ordering::SeqCst) {
                return ExitCode::from(code as u8);
            }

            if remaining_times == 1 {
                if !cli.quiet {
                    eprintln!("{bin_name}: {display_msg} returned {code}, giving up.");
                }
                return ExitCode::from(code as u8);
            }

            let base_delay = cli.delay[delay_idx];
            if delay_idx + 1 < cli.delay.len() {
                delay_idx += 1;
            }

            let mut sleep_dur = Duration::from_secs(base_delay);
            if cli.jitter > 0 {
                let mut rng = rand::rng();
                sleep_dur += rng.random_range(Duration::ZERO..Duration::from_secs(cli.jitter));
            }

            if !sleep_dur.is_zero() {
                if !cli.quiet {
                    let secs = sleep_dur.as_secs();
                    eprintln!(
                        "{bin_name}: {display_msg} returned {code}, backing off for {secs} second{} and trying again...",
                        if secs != 1 { "s" } else { "" }
                    );
                }
                if !sleep_interruptible(sleep_dur, &terminated) {
                    return ExitCode::from(130);
                }
            } else if !cli.quiet {
                eprintln!("{bin_name}: {display_msg} returned {code}, trying again...");
            }

            if remaining_times > 0 {
                remaining_times -= 1;
            }
        } else {
            #[cfg(unix)]
            if let Some(sig) = status.signal() {
                // Match standard shell convention (128 + signal) when child is killed by a signal.
                return ExitCode::from((128 + sig) as u8);
            }
            // Fallback to sysexits.h EX_OSERR (71) if no exit code or Unix signal is available.
            return ExitCode::from(71);
        }
    }

    ExitCode::SUCCESS
}

/// Polls in short slices so a termination signal interrupts long backoffs immediately.
fn sleep_interruptible(dur: Duration, terminated: &AtomicBool) -> bool {
    let start = Instant::now();
    while let Some(rem) = dur.checked_sub(start.elapsed()) {
        if terminated.load(Ordering::SeqCst) {
            return false;
        }
        thread::sleep(rem.min(Duration::from_millis(50)));
    }
    !terminated.load(Ordering::SeqCst)
}

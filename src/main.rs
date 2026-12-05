use clap::Parser;
use rand::Rng;
use std::io::{self, Read, Write};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;

#[derive(Parser, Debug)]
#[command(
    name = "retry",
    version,
    about = "Repeat command until a criteria is met, usually success.",
    // Stop parsing flags at the first positional arg so child command flags pass through untouched.
    trailing_var_arg = true,
    allow_hyphen_values = true
)]
struct Cli {
    #[arg(short = 'd', long = "delay", default_value = "10", value_parser = parse_delays)]
    delay: Vec<u64>,

    #[arg(short = 'j', long = "jitter", default_value_t = 0)]
    jitter: u64,

    #[arg(short = 'm', long = "message", conflicts_with = "quiet")]
    message: Option<String>,

    #[arg(short = 'q', long = "quiet")]
    quiet: bool,

    #[arg(short = 't', long = "times", default_value_t = -1, allow_hyphen_values = true)]
    times: i64,

    #[arg(short = 'u', long = "until", conflicts_with = "while_criteria", value_parser = parse_criteria)]
    until: Option<Vec<Criterion>>,

    #[arg(short = 'w', long = "while", value_parser = parse_criteria)]
    while_criteria: Option<Vec<Criterion>>,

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

fn parse_delays(s: &str) -> Result<Vec<u64>, String> {
    let mut delays = Vec::new();
    for part in s.split(',') {
        let val = part
            .parse::<u64>()
            .map_err(|_| "Delay(s) must be bigger or equal to 0.".to_string())?;
        delays.push(val);
    }
    if delays.is_empty() {
        return Err("Delay(s) must be bigger or equal to 0.".to_string());
    }
    Ok(delays)
}

fn parse_criteria(s: &str) -> Result<Vec<Criterion>, String> {
    let mut list = Vec::new();
    for part in s.split(',') {
        match part {
            "success" | "true" => list.push(Criterion::Success),
            "fail" | "false" => list.push(Criterion::Fail),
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
                list.push(Criterion::Range(r1, r2));
            }
            _ => {
                let code = part
                    .parse::<i32>()
                    .map_err(|_| format!("Invalid criteria: '{part}'"))?;
                list.push(Criterion::Exact(code));
            }
        }
    }
    Ok(list)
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

fn main() -> ExitCode {
    let cli = Cli::parse();

    if cli.times < -1 {
        eprintln!("retry: Times must be bigger or equal to -1.");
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
    let mut stdin_handle = io::stdin();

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
                eprintln!("retry: Could not execute '{cmd_name}', giving up: {e}");
                return ExitCode::FAILURE;
            }
        };

        active_pid.store(child.id(), Ordering::SeqCst);

        let mut child_stdin = child.stdin.take().expect("Failed to open child stdin");
        let mut child_stdout = child.stdout.take().expect("Failed to open child stdout");

        // Concurrent read/write avoids OS pipe buffer deadlocks when child emits stdout while consuming stdin.
        let stdin_result = thread::scope(|s| {
            let writer_handle = s.spawn(|| -> io::Result<()> {
                if !captured_stdin.is_empty() {
                    if let Err(e) = child_stdin.write_all(&captured_stdin) {
                        // Child exited early without reading all stdin; not a fatal I/O failure.
                        if e.kind() != io::ErrorKind::BrokenPipe {
                            return Err(e);
                        }
                        return Ok(());
                    }
                }

                if !stdin_eof {
                    let mut buf = [0u8; 64 * 1024];
                    loop {
                        let n = stdin_handle.read(&mut buf)?;
                        if n == 0 {
                            stdin_eof = true;
                            break;
                        }
                        captured_stdin.extend_from_slice(&buf[..n]);
                        if let Err(e) = child_stdin.write_all(&buf[..n]) {
                            if e.kind() == io::ErrorKind::BrokenPipe {
                                break;
                            }
                            return Err(e);
                        }
                    }
                }
                drop(child_stdin);
                Ok(())
            });

            let mut captured_stdout = Vec::new();
            let read_res = child_stdout.read_to_end(&mut captured_stdout);
            let write_res = writer_handle.join().unwrap();

            read_res.and(write_res).map(|_| captured_stdout)
        });

        let captured_stdout = match stdin_result {
            Ok(out) => out,
            Err(e) => {
                eprintln!("retry: I/O error during command execution: {e}");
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
                eprintln!("retry: wait failed for '{cmd_name}', giving up: {e}");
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
                    eprintln!("retry: {display_msg} returned {code}, giving up.");
                }
                return ExitCode::from(code as u8);
            }

            let base_delay = cli.delay[delay_idx];
            if delay_idx + 1 < cli.delay.len() {
                delay_idx += 1;
            }

            let mut sleep_dur = Duration::from_secs(base_delay);
            if cli.jitter > 0 {
                let mut rng = rand::thread_rng();
                let jitter_secs = rng.gen_range(0..cli.jitter);
                let jitter_nanos = rng.gen_range(0..1_000_000_000);
                sleep_dur += Duration::new(jitter_secs, jitter_nanos);
            }

            if !sleep_dur.is_zero() {
                if !cli.quiet {
                    let secs = sleep_dur.as_secs();
                    eprintln!(
                        "retry: {display_msg} returned {code}, backing off for {secs} second{} and trying again...",
                        if secs != 1 { "s" } else { "" }
                    );
                }
                if !sleep_interruptible(sleep_dur, &terminated) {
                    return ExitCode::from(130);
                }
            } else if !cli.quiet {
                eprintln!("retry: {display_msg} returned {code}, trying again...");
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

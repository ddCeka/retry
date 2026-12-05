use assert_cmd::Command;
use predicates::prelude::*;
use std::process::{Command as StdCommand, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::tempdir;

#[test]
fn succeeds_immediately_without_retrying() {
    Command::cargo_bin("retry")
        .unwrap()
        .args(["-d", "0", "--", "sh", "-c", "echo ok"])
        .assert()
        .success()
        .stdout("ok\n")
        .stderr("");
}

#[test]
fn retries_until_success_and_redirects_failed_stdout_to_stderr() {
    let dir = tempdir().unwrap();
    let counter = dir.path().join("count");
    let script = format!(
        "c=$(cat '{0}' 2>/dev/null || echo 0); c=$((c + 1)); echo $c > '{0}'; echo \"attempt-$c\"; [ $c -ge 3 ]",
        counter.display()
    );

    Command::cargo_bin("retry")
        .unwrap()
        .args(["-d", "0", "--", "sh", "-c", &script])
        .assert()
        .success()
        .stdout("attempt-3\n")
        .stderr(
            predicate::str::contains("attempt-1\n")
                .and(predicate::str::contains("attempt-2\n"))
                .and(predicate::str::contains("trying again...")),
        );
}

#[test]
fn stops_after_max_times_and_propagates_exit_code() {
    Command::cargo_bin("retry")
        .unwrap()
        .args([
            "-d",
            "0",
            "-t",
            "2",
            "--",
            "sh",
            "-c",
            "echo fail-out; exit 42",
        ])
        .assert()
        .code(42)
        .stdout("")
        .stderr(
            predicate::str::contains("fail-out\n")
                .and(predicate::str::contains("returned 42, trying again..."))
                .and(predicate::str::contains("returned 42, giving up.")),
        );
}

#[test]
fn replays_stdin_across_retries() {
    let dir = tempdir().unwrap();
    let counter = dir.path().join("count");
    let script = format!(
        "input=$(cat); c=$(cat '{0}' 2>/dev/null || echo 0); c=$((c + 1)); echo $c > '{0}'; printf '%s\\n' \"$input\"; [ $c -ge 2 ]",
        counter.display()
    );

    Command::cargo_bin("retry")
        .unwrap()
        .args(["-d", "0", "-q", "--", "sh", "-c", &script])
        .write_stdin("hello stream\n")
        .assert()
        .success()
        .stdout("hello stream\n")
        .stderr("hello stream\n");
}

#[test]
fn respects_until_range_criteria() {
    Command::cargo_bin("retry")
        .unwrap()
        .args(["-d", "0", "-u", "2-5", "--", "sh", "-c", "exit 3"])
        .assert()
        .code(3);
}

#[test]
fn respects_while_criteria() {
    let dir = tempdir().unwrap();
    let counter = dir.path().join("count");
    let script = format!(
        "c=$(cat '{0}' 2>/dev/null || echo 0); c=$((c + 1)); echo $c > '{0}'; [ $c -eq 1 ] && exit 75 || exit 2",
        counter.display()
    );

    Command::cargo_bin("retry")
        .unwrap()
        .args(["-d", "0", "-q", "-w", "75", "--", "sh", "-c", &script])
        .assert()
        .code(2);
}

#[test]
fn passes_child_flags_through_without_parsing_them() {
    Command::cargo_bin("retry")
        .unwrap()
        .args(["-d", "0", "printf", "%s:%s\n", "-d", "-t"])
        .assert()
        .success()
        .stdout("-d:-t\n");
}

#[test]
fn quiet_suppresses_retry_messages_but_keeps_child_output() {
    Command::cargo_bin("retry")
        .unwrap()
        .args([
            "-d",
            "0",
            "-t",
            "2",
            "-q",
            "--",
            "sh",
            "-c",
            "echo child-msg; exit 1",
        ])
        .assert()
        .code(1)
        .stdout("")
        .stderr("child-msg\nchild-msg\n");
}

#[cfg(unix)]
#[test]
fn forwards_sigint_to_child_and_aborts_retry() {
    let dir = tempdir().unwrap();
    let ready = dir.path().join("ready");
    let trapped = dir.path().join("trapped");
    let script = format!(
        "trap 'touch \"{1}\"; exit 130' INT; touch \"{0}\"; while true; do :; done",
        ready.display(),
        trapped.display()
    );

    let bin = assert_cmd::cargo::cargo_bin("retry");
    let child = StdCommand::new(bin)
        .args(["-d", "30", "-q", "--", "sh", "-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let start = Instant::now();
    while !ready.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "Child process never started"
        );
        thread::sleep(Duration::from_millis(20));
    }

    // Give retry's signal-hook thread a brief moment to register handlers before sending SIGINT.
    thread::sleep(Duration::from_millis(50));

    unsafe {
        libc::kill(child.id() as libc::pid_t, libc::SIGINT);
    }

    let output = child.wait_with_output().unwrap();
    assert!(
        trapped.exists(),
        "Child process did not receive forwarded SIGINT"
    );
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "retry did not abort backoff promptly after SIGINT"
    );
    assert_eq!(output.status.code(), Some(130));
}

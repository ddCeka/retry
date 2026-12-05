use assert_cmd::Command;
use predicates::prelude::*;
use std::process::{Command as StdCommand, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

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
    let dir = TempDir::new().unwrap();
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
        .stderr(predicate::str::contains("attempt-1\n"))
        .stderr(predicate::str::contains("attempt-2\n"))
        .stderr(predicate::str::contains("trying again..."));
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
        .stderr(predicate::str::contains("fail-out\n"))
        .stderr(predicate::str::contains("returned 42, giving up."));
}

#[test]
fn replays_stdin_across_retries() {
    let dir = TempDir::new().unwrap();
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
        .code(3)
        .stderr("");
}

#[test]
fn respects_while_criteria() {
    let dir = TempDir::new().unwrap();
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
        .args(["-d", "0", "printf", "%s:%s\\n", "-d", "-t"])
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

#[test]
#[cfg(unix)]
fn uses_invoked_binary_name_in_messages() {
    let dir = TempDir::new().unwrap();
    let custom_bin = dir.path().join("custom-retry");
    let orig_bin = assert_cmd::cargo::cargo_bin("retry");

    std::os::unix::fs::symlink(&orig_bin, &custom_bin).unwrap();

    Command::new(&custom_bin)
        .args(["-d", "0", "-t", "1", "--", "sh", "-c", "exit 7"])
        .assert()
        .code(7)
        .stderr("custom-retry: sh returned 7, giving up.\n");
}

#[test]
#[cfg(unix)]
fn forwards_sigint_to_child_and_aborts_retry() {
    let dir = TempDir::new().unwrap();
    let started = dir.path().join("started");
    let trapped = dir.path().join("trapped");

    let script = format!(
        "trap 'touch \"{1}\"; exit 130' INT; touch \"{0}\"; while true; do :; done",
        started.display(),
        trapped.display()
    );

    let bin = assert_cmd::cargo::cargo_bin("retry");
    let child = StdCommand::new(bin)
        .args(["-d", "30", "-t", "5", "--", "sh", "-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    while !started.exists() {
        assert!(Instant::now() < deadline, "Child process never started");
        thread::sleep(Duration::from_millis(20));
    }

    unsafe {
        libc::kill(child.id() as libc::pid_t, libc::SIGINT);
    }

    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());

    let trap_deadline = Instant::now() + Duration::from_secs(2);
    while !trapped.exists() && Instant::now() < trap_deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(trapped.exists(), "Child did not receive forwarded SIGINT");
}

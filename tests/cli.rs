use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use std::time::Duration;
use tempfile::TempDir;

#[test]
fn succeeds_immediately_without_retrying() {
    let mut cmd = Command::cargo_bin("retry").unwrap();
    cmd.args(["-d", "0", "--", "sh", "-c", "echo ok"])
        .assert()
        .success()
        .stdout(predicate::eq("ok\n"))
        .stderr(predicate::str::is_empty());
}

#[test]
fn retries_until_success_and_redirects_failed_stdout_to_stderr() {
    let dir = TempDir::new().unwrap();
    let counter = dir.path().join("count");

    let script = format!(
        "c=$(cat '{0}' 2>/dev/null || echo 0); c=$((c + 1)); echo $c > '{0}'; echo \"attempt-$c\"; [ $c -ge 3 ]",
        counter.display()
    );

    let mut cmd = Command::cargo_bin("retry").unwrap();
    cmd.args(["-d", "0", "--", "sh", "-c", &script])
        .assert()
        .success()
        .stdout(predicate::eq("attempt-3\n"))
        .stderr(predicate::str::contains("attempt-1\n"))
        .stderr(predicate::str::contains("attempt-2\n"))
        .stderr(predicate::str::contains("backing off").not())
        .stderr(predicate::str::contains("trying again..."));
}

#[test]
fn stops_after_max_times_and_propagates_exit_code() {
    let mut cmd = Command::cargo_bin("retry").unwrap();
    cmd.args([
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
    .stdout(predicate::str::is_empty())
    .stderr(predicate::str::contains("fail-out\n"))
    .stderr(predicate::str::contains("giving up."));
}

#[test]
fn replays_stdin_across_retries() {
    let dir = TempDir::new().unwrap();
    let counter = dir.path().join("count");

    let script = format!(
        "input=$(cat); c=$(cat '{0}' 2>/dev/null || echo 0); c=$((c + 1)); echo $c > '{0}'; printf '%s' \"$input\"; [ $c -ge 2 ]",
        counter.display()
    );

    let mut cmd = Command::cargo_bin("retry").unwrap();
    cmd.args(["-d", "0", "-q", "--", "sh", "-c", &script])
        .write_stdin("hello stream\n")
        .assert()
        .success()
        .stdout(predicate::eq("hello stream\n"))
        .stderr(predicate::eq("hello stream\n"));
}

#[test]
fn respects_until_range_criteria() {
    let mut cmd = Command::cargo_bin("retry").unwrap();
    cmd.args(["-d", "0", "-u", "2-5", "--", "sh", "-c", "exit 3"])
        .assert()
        .code(3);
}

#[test]
fn respects_while_criteria() {
    let dir = TempDir::new().unwrap();
    let counter = dir.path().join("count");

    let script = format!(
        "c=$(cat '{0}' 2>/dev/null || echo 0); c=$((c + 1)); echo $c > '{0}'; [ $c -eq 1 ] && exit 75 || exit 2",
        counter.display()
    );

    let mut cmd = Command::cargo_bin("retry").unwrap();
    cmd.args(["-d", "0", "-q", "-w", "75", "--", "sh", "-c", &script])
        .assert()
        .code(2);
}

#[test]
fn passes_child_flags_through_without_parsing_them() {
    let mut cmd = Command::cargo_bin("retry").unwrap();
    cmd.args(["-d", "0", "printf", "%s:%s\n", "-d", "-t"])
        .assert()
        .success()
        .stdout(predicate::eq("-d:-t\n"));
}

#[test]
fn quiet_suppresses_retry_messages_but_keeps_child_output() {
    let mut cmd = Command::cargo_bin("retry").unwrap();
    cmd.args([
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
    .stderr(predicate::eq("child-msg\nchild-msg\n"));
}

#[cfg(unix)]
#[test]
fn forwards_sigint_to_child_and_aborts_retry() {
    use std::process::{Command as StdCommand, Stdio};
    use std::thread;

    let dir = TempDir::new().unwrap();
    let ready_file = dir.path().join("ready");
    let sig_file = dir.path().join("got_sigint");

    let script = format!(
        "trap 'touch \"{1}\"; exit 130' INT; touch \"{0}\"; while true; do sleep 0.05; done",
        ready_file.display(),
        sig_file.display()
    );

    let bin = assert_cmd::cargo::cargo_bin("retry");
    let mut child = StdCommand::new(bin)
        .args(["-d", "60", "-q", "--", "sh", "-c", &script])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    for _ in 0..100 {
        if ready_file.exists() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(ready_file.exists(), "Child process never started");

    unsafe {
        libc::kill(child.id() as libc::pid_t, libc::SIGINT);
    }

    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(130));
    assert!(
        fs::metadata(&sig_file).is_ok(),
        "Child did not receive forwarded SIGINT"
    );
}

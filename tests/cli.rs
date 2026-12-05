use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use tempfile::TempDir;

#[test]
fn succeeds_immediately_and_forwards_stdout() {
    let mut cmd = Command::cargo_bin("retry").unwrap();
    cmd.args(["-q", "sh", "-c", "printf 'hello world'"])
        .assert()
        .success()
        .stdout("hello world")
        .stderr("");
}

#[test]
fn retries_until_success_and_redirects_failed_stdout_to_stderr() {
    let dir = TempDir::new().unwrap();
    let counter_file = dir.path().join("count");
    let script = format!(
        "c=$(cat '{0}' 2>/dev/null || echo 0); c=$((c + 1)); echo $c > '{0}';          if [ $c -lt 3 ]; then echo "fail-$c"; exit 1; else echo "ok-$c"; exit 0; fi",
        counter_file.display()
    );

    let mut cmd = Command::cargo_bin("retry").unwrap();
    cmd.args(["-d", "0", "-t", "5", "-m", "worker", "sh", "-c", &script])
        .assert()
        .success()
        .stdout("ok-3\n")
        .stderr(predicate::str::contains("fail-1"))
        .stderr(predicate::str::contains("fail-2"))
        .stderr(predicate::str::contains("retry: worker returned 1, trying again..."));
}

#[test]
fn gives_up_after_max_times_and_propagates_exit_code() {
    let mut cmd = Command::cargo_bin("retry").unwrap();
    cmd.args(["-d", "0", "-t", "2", "sh", "-c", "echo bad; exit 42"])
        .assert()
        .code(42)
        .stdout("")
        .stderr(predicate::str::contains("bad"))
        .stderr(predicate::str::contains("retry: sh returned 42, giving up."));
}

#[test]
fn replays_stdin_across_retries() {
    let dir = TempDir::new().unwrap();
    let counter_file = dir.path().join("count");
    let script = format!(
        "input=$(cat); c=$(cat '{0}' 2>/dev/null || echo 0); c=$((c + 1)); echo $c > '{0}';          printf '%s' "$input"; [ $c -ge 2 ]",
        counter_file.display()
    );

    let mut cmd = Command::cargo_bin("retry").unwrap();
    cmd.args(["-q", "-d", "0", "-t", "3", "sh", "-c", &script])
        .write_stdin("payload-data")
        .assert()
        .success()
        .stdout("payload-data")
        .stderr("payload-data");
}

#[test]
fn matches_until_ranges_and_lists() {
    let mut cmd = Command::cargo_bin("retry").unwrap();
    cmd.args(["-q", "-d", "0", "-u", "2,5-7", "sh", "-c", "exit 6"])
        .assert()
        .code(6);
}

#[test]
fn repeats_while_criteria_matches() {
    let dir = TempDir::new().unwrap();
    let counter_file = dir.path().join("count");
    let script = format!(
        "c=$(cat '{0}' 2>/dev/null || echo 0); c=$((c + 1)); echo $c > '{0}';          if [ $c -eq 1 ]; then exit 75; else exit 2; fi",
        counter_file.display()
    );

    let mut cmd = Command::cargo_bin("retry").unwrap();
    cmd.args(["-q", "-d", "0", "-w", "75", "sh", "-c", &script])
        .assert()
        .code(2);
}

#[test]
fn passes_child_flags_through_untouched() {
    let mut cmd = Command::cargo_bin("retry").unwrap();
    cmd.args(["-q", "printf", "%s:%s", "-t", "-d"])
        .assert()
        .success()
        .stdout("-t:-d");
}

#[cfg(unix)]
#[test]
fn forwards_sigint_to_child_and_aborts_retries() {
    use std::process::{Command as StdCommand, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    let dir = TempDir::new().unwrap();
    let ready_file = dir.path().join("ready");
    let trap_file = dir.path().join("trapped");
    let script = format!(
        "trap 'echo caught > "{1}"; exit 130' INT; touch "{0}"; sleep 10",
        ready_file.display(),
        trap_file.display()
    );

    let bin = assert_cmd::cargo::cargo_bin("retry");
    let mut child = StdCommand::new(bin)
        .args(["-q", "-d", "10", "-t", "5", "sh", "-c", &script])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let start = Instant::now();
    while !ready_file.exists() && start.elapsed() < Duration::from_secs(3) {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(ready_file.exists(), "child script did not start in time");

    unsafe {
        libc::kill(child.id() as libc::pid_t, libc::SIGINT);
    }

    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(130));
    assert_eq!(fs::read_to_string(&trap_file).unwrap().trim(), "caught");
}

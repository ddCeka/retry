# retry

A Rust port of Graham Leggett's (`minfrin`) [`retry`](https://github.com/minfrin/retry) utility. `retry` executes a command repeatedly until a stop condition is met—by default, when the command exits with status `0`.

## Features

- **Configurable Backoff & Jitter:** Specify a comma-separated backoff sequence (`-d 1,2,5,10`) with optional randomized jitter (`-j`).
- **Flexible Exit Criteria:** Stop on success (`0`), failure (`!= 0`), specific exit codes (`-u 0,2`), inclusive code ranges (`-u 200-299`), or retry while specific statuses occur (`-w 75`).
- **Clean Output Routing:** Failed attempts route `stdout` to `stderr` so downstream pipes only receive the clean `stdout` of the final succeeding execution.
- **Transparent `stdin` Replay:** Captures standard input incrementally and replays it across retries without rewinding or breaking streams.
- **Signal Forwarding:** Propagates `SIGINT` and `SIGTERM` directly to the active child process and immediately aborts active backoff sleeps.
- **Dynamic Program Name:** Prefixes diagnostic and backoff logs with the invoked binary name (`argv[0]`), supporting symlinks and aliases.

## Installation

### From Source

```bash
cargo install --path .
```

### Build Release Binary

```bash
cargo build --release
```

The compiled binary will be located at `target/release/retry`.

### Shell Completions

Static completion scripts are provided in `completions/`:

- **Bash:**
  ```bash
  mkdir -p ~/.local/share/bash-completion/completions
  cp completions/retry.bash ~/.local/share/bash-completion/completions/retry
  ```
- **Zsh** (ensure the target directory is in your `$fpath`):
  ```bash
  mkdir -p ~/.zfunc
  cp completions/_retry ~/.zfunc/_retry
  ```
- **Fish:**
  ```bash
  mkdir -p ~/.config/fish/completions
  cp completions/retry.fish ~/.config/fish/completions/retry.fish
  ```

### Man Page

```bash
sudo mkdir -p /usr/local/share/man/man1
sudo cp man/retry.1 /usr/local/share/man/man1/retry.1
```

## Usage

```text
retry [OPTIONS] [--] <COMMAND> [ARGS]...
```

Flags appearing after `<COMMAND>` (or after `--`) are passed directly to the child command without being interpreted by `retry`.

## Options

| Flag | Long Flag | Default | Description |
| :--- | :--- | :--- | :--- |
| `-d <SECONDS>` | `--delay <SECONDS>` | `10` | Comma-separated list of seconds to back off after each failed attempt. The last value repeats for all subsequent retries. |
| `-j <SECONDS>` | `--jitter <SECONDS>` | `0` | Maximum random seconds (with sub-second precision) added to each backoff delay. |
| `-m <MESSAGE>` | `--message <MESSAGE>` | Command name | Custom label displayed in backoff and failure messages. Conflicts with `--quiet`. |
| `-q` | `--quiet` | `false` | Suppress `retry` backoff and exit-status diagnostic messages. Child `stderr` is still emitted. |
| `-t <COUNT>` | `--times <COUNT>` | `-1` | Total number of attempts to run the command (`>= 1`, or `-1` to retry indefinitely; `0` is invalid). |
| `-u <CRITERIA>` | `--until <CRITERIA>` | `success` | Keep retrying **until** any comma-separated criterion matches. Conflicts with `--while`. |
| `-w <CRITERIA>` | `--while <CRITERIA>` | None | Keep retrying **while** any comma-separated criterion matches. Conflicts with `--until`. |
| `-h` | `--help` | — | Print help information. |
| `-V` | `--version` | — | Print version information. |

## Criteria Syntax (`--until` / `--while`)

Criteria accept a comma-separated list of keywords, integers, or inclusive integer ranges:

- `success` or `true`: Matches exit code `0`.
- `fail` or `false`: Matches any non-zero exit code (`!= 0`).
- `<N>` (e.g., `2`, `75`): Matches the exact exit code `N`.
- `<START>-<END>` (e.g., `2-5`, `100-199`): Matches any exit code `c` where `START <= c <= END`.

## Exit Code Rules

- **Criterion Met:** Exits with the child process's exact exit status code and writes the final attempt's `stdout` to `stdout`.
- **Retries Exhausted (`--times` reached):** Exits with the final attempt's exit status code after routing its `stdout` to `stderr`.
- **Child Killed by Signal (Unix):** Exits with `128 + <SIGNAL_NUMBER>` (e.g., `130` for `SIGINT`, `143` for `SIGTERM`).
- **Interrupted by Signal:** If `retry` receives `SIGINT` or `SIGTERM` during a backoff sleep or trapped child exit, it aborts immediately and returns `130` (or the child's exit code).
- **Startup / Internal Error:** Returns `1` on invalid CLI arguments (such as `-t 0`) or spawn failures, and `71` (`EX_OSERR`) if a child terminates without an exit code or Unix signal.

## Examples

Retry a flaky `curl` request indefinitely with a 5-second delay until it succeeds:

```bash
retry -d 5 -- curl -fsSL https://example.com/health
```

Use an exponential-style backoff sequence (`1s`, `2s`, `5s`, `10s` repeating) with up to `2s` of random jitter, stopping after 6 attempts:

```bash
retry -d 1,2,5,10 -j 2 -t 6 -- ./deploy.sh
```

Pipe `stdin` into a command that retries on temporary errors while preserving clean `stdout` for downstream tools:

```bash
cat payload.json | retry -d 2 -q -- ./upload-worker | jq .id
```

Retry while a command returns temporary exit codes `75` (`EX_TEMPFAIL`) or `111`:

```bash
retry -d 3 -w 75,111 -- /usr/local/bin/sync-job
```

Stop as soon as a command returns exit code `0` or any code between `2` and `4`:

```bash
retry -d 1 -u 0,2-4 -- ./probe-service
```

## Development

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

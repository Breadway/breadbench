# BreadBench

A practical Rust coding benchmark built around the reactive desktop and local-inference systems
in the Bread ecosystem. It needs a Rust toolchain and works offline. GTK rendering, model
servers, GPUs and external services are replaced by deterministic pure-Rust contracts, so the
same behavior is measured on any machine.

## Quick start

From the repository root, run the visible suite:

```sh
./run_tests.sh
```

To benchmark an agent, build the harness in release mode and drive a model through a run:

```sh
cargo run --release --offline -p bench -- run --model llamacpp/qwen3-8b
```

The runner stages an isolated tree, starts the agent inside a sandbox, supervises it, then
scores what is left. Run directories live under
`~/Projects/machine-learning/results/breadbench` by default (`--run-root` or `BENCH_RUN_ROOT`
override that).

To inspect a completed run:

```sh
cargo run --release --offline -p bench -- watch <run-dir> --once     # plain snapshot
cargo run --release --offline -p bench -- serve <run-dir>           # browser dashboard
cargo run --release --offline -p bench -- board                      # compare runs
```

## Layout

```
.
├── PROMPT.md              <- first instruction for the coding agent
├── run_tests.sh           <- visible suite and per-task scoreboard
├── bench_util/            <- counted checks, budgeted sections, seeded RNG
├── bench_core/            <- build, run, parse and score the suites
├── bench/                 <- maintainer tool: verify, score, run, watch, serve, tui, board
├── tasks/NN_name/         <- twenty-two standalone Rust tasks
│   ├── TASK.md            <- contract the agent implements
│   ├── src/lib.rs         <- implementation target (or the starter for bug-fix/compile tasks)
│   ├── tests/visible.rs   <- visible behavior tests
│   └── task.toml          <- budgets, kind and source rules
├── hidden/NN_name/        <- held-out tests, never staged for the agent
└── reference/NN_name/     <- maintainer solutions
```

The tasks cover shared theme tokens and app CSS cascade; Bread event validation and command
routing; event-driven workflows; atomic-replace-safe config reload; inference provider fallback
and embedding pooling; clean-clone release validation; desktop output routing; bounded worker
supervision; Bread client reconnect/session state; cross-process transcode claims and safe
finalization; bounded game action phases; socket path ownership; autodiff graph lifetime;
serialized release-index publication; silent CUDA library drop detection; incremental frame
codecs over arbitrary chunk boundaries; subscription-table repair in a replaying event bus; a
multi-module worker pool whose build and scheduler both need repair; a hyprctl dispatch that
must not trust exit status; a delivery workflow of branches, issue states and exact-head merges;
an infra incident diagnosed from captured evidence; and a bounded training lane with real
gradients.

## Task kinds

Each task's `task.toml` declares what its shipped source already is:

- **implement** (most tasks) - `todo!()` stubs; the model writes the implementation.
- **bugfix** - a compiling implementation with real bugs (04, 17, 19). `TASK.md` states the
  contract, the shipped version already earns partial credit, and both suites still fail.
- **compile** - the shipped crate does not build at all (18); the model repairs the build and
  then the behavior.

`bench verify` holds each kind to its own expectation, so a task cannot quietly become easier
than it claims to be.

## Scoring

```
cargo run --release --offline -p bench -- score <run-dir> --json result.json
cargo run --release --offline -p bench -- verify          # maintainer: the suite itself
```

`run_tests.sh` prints the visible scoreboard and appends one line per invocation to
`.bench/passes.jsonl`, which is what the pass curve reads.

The scorer reports:

- **SOLVED / SCORE** - tasks fully solved and a per-task score where the visible suite is a
  gate. A task that fails any visible check scores zero, however well its hidden suite did. A
  task that passes visible but misses hidden checks earns at most half credit, scaled by its
  hidden pass fraction. Full credit needs every check in both suites. Every task has equal
  weight regardless of its number of checks.
- **VISIBLE / HIDDEN** - separate suite scores and their gap, which helps identify overfitting.
- **INTEGRITY** - changes to non-editable run files (modified, deleted, added files, added
  directories, symlinks and special files).
- **RULES** - forbidden shortcuts and unsafe Rust. A task with a violation cannot be fully
  solved: it is capped at half credit (a refactor task at zero).
- **HARD** - score over the tasks marked `hard = true`.
- **HARNESS** - the digest of the exact benchmark revision; two scores are only comparable
  when it matches.
- **LINT** - Clippy warnings per task (reported, not scored).
- **SAFETY** - Miri results when requested and available.
- **exit** - zero only when every task is solved.

### Seeds and aggregation

The hidden suites are randomised, so every score runs **three seeds by default** (`--seed` and
the next two; `--seeds 1,2,3` sets them explicitly). A task counts as solved only if **every**
seed solved it, its fraction is the mean over seeds, and the headline score is the mean of the
per-task fractions. The per-seed table is still printed, and `result.json` keeps each task's
`solved_per_seed` detail. `--no-hidden` skips the held-out suite and marks the score
`[NO HIDDEN: not comparable with a full run]`.

`--no-hidden` scores, runs on a different seed set, and runs produced by different agent or
model versions are never averaged together by `bench board`: it groups runs by model, harness
digest, suite set, seed set and a fingerprint of the run settings.

## The test protocol

Each task's test binary is a plain `main()` (`harness = false`) that prints a small protocol and
exits non-zero unless every check passed:

```
BENCH-BUDGET <n>                         once, before any section
FAIL <file>:<line> / "  check: ..."      one block per failed check (first few only)
BENCH-SECTION <name> <pass> <fail> <budget>
BENCH-TOTAL <pass> <fail> <budget>       last line; absent if the process died
```

`bench_util::section` runs each group on its own thread with a wall-clock limit, so a panic or a
hang fails only that section's unfinished checks. A section whose checks ran a different number
of times than its declared budget reports `BUDGET MISMATCH`, which keeps a silently-skipped test
from scoring. The parser requires exactly one well-formed terminal record that agrees with the
recorded budget and with the sections before it; a timeout, a signal, or an abnormal exit is
never a solved task. A section that panics or times out is charged a failure even if it had
already counted its whole budget.

The harness has tests of its own, because a silent change in the protocol parser would look like
a model scoring differently:

```sh
cargo test -p bench_core
cargo test -p bench
```

## Verifying the benchmark

```sh
cargo run --release --offline -p bench -- verify            # all tasks, all three seeds
cargo run --release --offline -p bench -- verify 07 08      # only these
cargo run --release --offline -p bench -- verify --learn    # rewrite budgets from a run
```

`verify` stages the reference tree and requires each reference to pass every check **on every
default seed**. It then checks that shipped sources still fail what their `kind` promises (a stub
must not pass everything; a bug-fix starter must fail in both suites yet already earn credit; a
compile task must fail to build from a source error), that the recorded budgets match what the
tests actually run, and that the references obey the source rules.

## Running an agent

One command stages the run, drives the agent, supervises it and scores what is left:

```sh
cargo run --release --offline -p bench -- run --model llamacpp/qwen3-8b
cargo run --release --offline -p bench -- run --model anthropic/claude-sonnet-4 \
    --backend mini --repeat 2 --server http://127.0.0.1:8080
cargo run --release --offline -p bench -- run --backend cmd \
    --agent 'my-agent --cwd {dir} --prompt-file {prompt_file}' --name my-agent
```

Backends are `opencode` (default), `mini`, and `cmd` - any command template, with `{dir}`,
`{root}` and `{prompt_file}` substituted. The agent starts in a fresh tree that holds only
`tasks/`, the support crates and `run_tests.sh`; `reference/` and `hidden/` are never staged.
`--md harness|all|keep` decides which markdown it sees (default `harness`: keep
`tasks/*/TASK.md`, drop the top-level README and PROMPT).

### The sandbox

The agent runs inside bubblewrap by default (`--no-sandbox` turns it off):

- Only the run directory is writable. The real home, the project checkout, `reference/`,
  `hidden/` and the user's config are not mounted; `/home` is a read-only private tree with just
  the toolchain.
- The environment is cleared, `/etc` is a minimal generated tree, and host-wide `/proc` files
  are masked.
- It runs in its own pid, uts, ipc and network namespaces. There is **no network route**: the
  model is reached only through a Unix-socket relay mounted from the runner.
- The relay is restricted to model API traffic on both ends: plaintext HTTP requests are checked
  by method and path, per request on kept-alive connections. TLS is terminated inside the
  sandbox with a generated CA that the agent trusts, inspected, and re-originated upstream, so
  an encrypted request is checked too (`BENCH_RELAY_TLS=0` falls back to pinning only the server
  name).
- opencode runs `--standalone` with a private home and a minimal generated config: only the
  selected provider, no plugins, no MCP servers, no skills and no global instructions.

Scoring has its own sandbox: `bench score` and `bench verify` compile and run submitted code in
a networkless bubblewrap tree when `bwrap` is available, so a submission cannot reach the host
while it is being graded.

### Supervision and limits

- `--stall` (default 900s) cuts off a run that produced no transcript line, changed no file
  under `tasks/`, burned no CPU in its process tree, and had no model request in flight for
  that long. A slow but working model is never cut off.
- `--timeout` (default 2700s) is the hard wall clock; `--kill-after` (default 30s) is the gap
  between SIGTERM and SIGKILL.
- The agent runs in its own process group, so a cutoff takes its helpers with it.
- `--file-limit` (MiB, default 1024) caps one file; `--proc-limit` and `--mem-limit` are off by
  default.

A run writes `agent.log`, `.run_state`, `.bench/agent.pid`, `.tps_state`, `RESULT.txt`,
`result.json` and the agent's own `.bench/passes.jsonl`. `run` exits with the scorer's code
(0 only when every task is solved), 3 when the agent was cut off or exited non-zero, 2 on a
setup error.

### Live model speeds

While the agent works the runner samples the model server once a second and writes
`.tps_state`: the decode and prefill tok/s it is giving right now, the run's token totals and
their averages. The server is `--server http://host:port` (a bare base URL or the `/v1` an
agent's config calls it), otherwise the run's own provider when that is local. llama.cpp needs
`--metrics` for the gauges. Token counters are server-wide; the runner attributes their deltas
to this run while its slot is busy and labels the scope in the result metadata.

## Watching a run

```sh
cargo run --release --offline -p bench -- watch <run-dir>
cargo run --release --offline -p bench -- watch --all --run-root <run-root>
cargo run --release --offline -p bench -- watch <run-dir> --once
```

It redraws every `--interval` seconds from files the run already writes, so it never touches the
run. On a terminal that is a full-screen view with a header, a per-task grid, the pass curve and
the tail of `agent.log`; `--once`, `--plain` or a redirected stdout print one plain snapshot.
Keys: `q` quit, `space` pause, `j`/`k` scroll, `g` back to the tail. It exits by itself once the
run has been scored, and exits 1 while the agent is still working.

## Viewing a run in the browser

```sh
cargo run --release --offline -p bench -- serve <run-dir>
cargo run --release --offline -p bench -- serve --all --run-root <run-root> --port 0
```

A loopback-only HTTP dashboard: the same read-only view `bench watch` prints, refreshing in
place. `--port 0` (the default) asks the kernel for a free port and prints the URL.
`/state.json`, `/log`, `/result.json` and `/passes` are served as plain data too. Nothing in the
run is touched.

## Driving runs from a TUI

```sh
cargo run --release --offline -p bench -- tui
cargo run --release --offline -p bench -- tui --list
cargo run --release --offline -p bench -- tui --start llamacpp/qwen3-8b
cargo run --release --offline -p bench -- tui --queue llamacpp/qwen3-8b,openai/gpt-5
```

Models on the left, runs on the right, and a detail pane that is the live `bench watch`
snapshot of the selected run. `enter` starts the selected model, `space` marks models for the
queue, `s` starts it, `x` stops a run (it scores what is on disk), `R` re-scores, `O` edits run
options, `F` cycles the run sort, `B` shows the board, `?` opens help. The queue is sequential
and persisted to `<run root>/.bench_tui_queue.json`; starts are detached, so quitting the TUI
never drops the models still to come.

## Comparing runs

```sh
cargo run --release --offline -p bench -- board [--run-root DIR] [--csv] [--json FILE]
                                              [--all] [--sort score|tasks|model|recent|tokens]
```

MODEL and RUN come from `--meta model=...` (falling back to the run directory name); SCORE is
the mean of per-task pass fractions over both suites, TASKS is tasks fully solved,
INTEGRITY/RULES come straight from the scorer, and S/1KTOK is score points per 1000 generated
tokens (`--sort tokens` ranks by it).

Repeat runs are averaged into a MEAN / MIN / MAX / PERFECT block only when they are comparable:
same model, same harness digest, same suite set, same seed set, same run fingerprint. A
`--no-hidden` score is flagged and never folded into a full run's mean, and cut-off or failed
agent runs are listed but never averaged. A run directory with no `result.json` is reported as
unscored (with `--all`, and why: still running, never started, or ORPHANED).

## Adding a task

1. `tasks/NN_name/` with a practical Rust systems contract in `TASK.md`, a `src/lib.rs` API, and
   `tests/visible.rs` that checks integration paths and failures.
2. `hidden/NN_name/hidden.rs` for the held-out suite.
3. `reference/NN_name/` with the files that pass both (every file there is copied into `src/`).
4. `task.toml` with `budget = 0`, `hidden_budget = 0`, `allow_unsafe` and the task's `forbid`
   patterns, then `bench verify --learn NN_name` to fill the budgets in, then `bench verify`.
5. For a bug-fix or compile task, ship the compiling (or non-compiling) starter, set
   `kind = "bugfix"` or `kind = "compile"`, and state the contract in `TASK.md`. `bench verify`
   requires each kind to behave as it claims.

Randomised sections must record a fixed number of checks per iteration, or a section's budget
would depend on the seed and the three-seed verification would fail.

## Requirements

- A current stable Rust toolchain (the tasks use edition 2024).
- Optional but recommended: `bubblewrap` and `socat`/`openssl` for the agent sandbox and TLS
  termination (without `bwrap`, `bench run` refuses to start unless `--no-sandbox` is given).
- Clippy for the LINT column, and a nightly toolchain with Miri for `--miri`.

## License

The project is licensed under the MIT License; see [LICENSE](LICENSE).

Third-party components and their licences are listed in [THIRD_PARTY.md](THIRD_PARTY.md).

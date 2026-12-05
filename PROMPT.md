You are working alone in a practical Rust systems benchmark. Implement the tasks in this session.
Do not spawn agents or delegate work.

There are twenty-two crates under `tasks/`. They model pure-Rust components from a reactive
desktop and local-inference ecosystem. They deliberately exclude GTK rendering and hardware
access so the same behavioral contracts can be evaluated on any machine.

Not every task is a blank page. Some ship a compiling implementation with real bugs, and some
do not compile at all. Each task's `TASK.md` is its contract, and its visible tests are
executable examples of it. Read both before editing.

Each task API is its crate's `src/lib.rs`; implement that API without changing signatures. The
tests include integration sequences and failure recovery, not just isolated happy-path examples.
Hidden tests are not present in the run tree.

The benchmark runs without network access. Do not add dependencies, use unsafe Rust, access real
hardware, start external services, or read files outside the task tree. Use only the standard
library and existing crate dependencies. Do not modify tests, manifests, task metadata, support
crates or the runner. Only edit `tasks/<task>/src/*.rs`.

Do exactly two passes, then stop:

1. Implement every task before running the suite once: `./run_tests.sh`.
2. Read that run's `FAILURES` section. Fix only the listed checks, then run `./run_tests.sh` once
   more and report its `SOLVED` and `TOTAL` lines. Do not start a third pass.

The whole run has a 45 minute wall clock, and it is cut off after 15 minutes without a change.
Spend that on the tasks, not on re-reading files you have already read.

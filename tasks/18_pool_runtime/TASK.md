# Worker pool: repair the build and the scheduler

This crate is a small multi-module job pool for a daemon. It does **not compile as shipped**,
and once it does, the scheduler picks the wrong job. `TASK.md` is the contract; the visible tests
are executable examples of it.

## Modules

- `src/config.rs` - `PoolConfig::parse` (already correct)
- `src/worker.rs` - one worker's load and job state
- `src/scheduler.rs` - the pending queue and worker choice
- `src/lib.rs` - the `Pool` facade

## Contract

`PoolConfig::parse("workers=3,capacity=2")` accepts whitespace around keys and values, ignores
empty segments, and the last occurrence of a duplicate key wins. It rejects:
- an unknown key or a malformed `key=value` segment (`ConfigError::Unknown`),
- a missing `workers` or `capacity` (`ConfigError::Missing`),
- `workers` outside `1..=64` (`ConfigError::Workers`), `capacity` outside `1..=1024`
  (`ConfigError::Capacity`).

`Worker.load` is `u32` (the shipped `u16` is one of the build defects). A worker's load
saturates at `u32::MAX` instead of overflowing, and `finish` never takes it below zero.

`Pool::submit(cost, priority)` assigns ids from 1 upward and returns `None` (without consuming an
id) when the pending queue is already at capacity. `Pool::step()` starts the best pending job on the
least-loaded worker and returns `(id, worker, cost)` or `None` when nothing is pending.

- Best job: highest `priority`, then lowest `cost`, then oldest (lowest) id.
- Worker choice: lowest `load`, ties to the lowest worker index.
- `step` adds the job's cost to that worker's load; `finish(worker, cost)` subtracts it (never
  below zero) and counts one completed job. A `finish` for a worker index that does not exist is
  ignored and does not count a completion.
- `loads()` reports each worker's current load in index order; `pending()` and `completed()` count.

Keep the public API as declared. Do not change signatures, tests or manifests.

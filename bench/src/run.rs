//! `bench run`: stage a run directory for one model, drive a headless coding
//! agent over PROMPT.md, supervise it, then score the tree.
//!
//! Supervision mirrors the shell runner it replaces: a wall-clock limit as a
//! backstop and a no-progress limit as the real guard, so a slow-but-working
//! model is never cut off. "Progress" means the transcript grew or a file under
//! `tasks/` changed. The agent is started in its own process group (`setsid`)
//! and the group is signalled on a cutoff, so helper processes it spawned go
//! away too; a small `sh` wrapper stays in this process's group and forwards
//! Ctrl-C to that group, so an interrupt cannot orphan the agent either.
//!
//! The agent runs with `reference/`, `hidden/` and the harness absent — those
//! are never staged (see `project::stage`) — and only `tasks/*/src/` from the
//! run is ever scored.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::project;
use crate::score;

const POLL: Duration = Duration::from_millis(1000);
/// How often the model server is sampled for live speeds. One second: both
/// rates are gauges the server publishes, so this is only how fresh the readout
/// is, not the window a rate is measured over.
const TOKEN_POLL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Backend {
    Opencode,
    Mini,
    Cmd,
}

impl Backend {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "opencode" => Some(Backend::Opencode),
            "mini" => Some(Backend::Mini),
            "cmd" => Some(Backend::Cmd),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Backend::Opencode => "opencode",
            Backend::Mini => "mini",
            Backend::Cmd => "cmd",
        }
    }
}

/// Which markdown the agent gets to see.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Md {
    /// Drop the top-level README.md and PROMPT.md, keep `tasks/*/TASK.md`.
    Harness,
    /// Drop every `.md`, specs included (the agent then works from the shipped sources).
    All,
    Keep,
}

impl Md {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "harness" => Some(Md::Harness),
            "all" => Some(Md::All),
            "keep" => Some(Md::Keep),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Md::Harness => "harness",
            Md::All => "all",
            Md::Keep => "keep",
        }
    }
}

pub struct Opts {
    pub model: String,
    pub backend: Backend,
    /// Command template for `--backend cmd`; `{dir}`, `{root}` and
    /// `{prompt_file}` are substituted.
    pub agent: Option<String>,
    pub run_root: PathBuf,
    pub name: Option<String>,
    pub md: Md,
    /// Hard wall-clock limit in seconds (0 = none).
    pub timeout: u64,
    /// Cut off after this many seconds without any progress (0 = off).
    pub stall: u64,
    /// Seconds between SIGTERM and SIGKILL on a cutoff.
    pub kill_after: u64,
    /// Model server to sample live speeds from (`/metrics`). Default: the run's
    /// own provider, when that is a local server.
    pub server: Option<String>,
    pub force: bool,
    pub dry_run: bool,
    pub repeat: usize,
    pub meta: Vec<(String, String)>,
    pub seed: u64,
    /// Extra seeds to score the finished run at (empty = just `seed`).
    pub seeds: Vec<u64>,
    /// Resource limits handed to the agent's own shell (0 = off).
    pub file_limit: u64,
    pub proc_limit: u64,
    pub mem_limit: u64,
    /// Confine the agent with bubblewrap: only the run directory is writable,
    /// the real home and config are hidden, and opencode runs standalone.
    pub sandbox: bool,
    pub no_hidden: bool,
    pub no_clippy: bool,
    pub quiet: bool,
}

/// One staged run: the fixed facts the state file and the report are built from.
struct Ctx<'a> {
    model: &'a str,
    run_name: &'a str,
    run_dir: &'a Path,
    o: &'a Opts,
    /// The server actually sampled for live speeds, if any: `--server`, or the
    /// run's own provider when that is a local server.
    server: Option<String>,
    started: u64,
}

pub fn run(root: &Path, o: &Opts) -> i32 {
    if o.model.trim().is_empty() && o.agent.is_none() {
        eprintln!("run: a model name or --agent is required");
        return 2;
    }
    let prompt = fs::read_to_string(root.join("PROMPT.md")).unwrap_or_default();
    if prompt.trim().is_empty() {
        eprintln!("run: no PROMPT.md next to the harness ({})", root.display());
        return 2;
    }
    let run_root = if o.dry_run {
        // A dry run creates nothing, not even the run root.
        if o.run_root.is_absolute() {
            o.run_root.clone()
        } else {
            std::env::current_dir().unwrap_or_default().join(&o.run_root)
        }
    } else {
        match fs::create_dir_all(&o.run_root).and_then(|_| fs::canonicalize(&o.run_root)) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("run: cannot use run root {}: {e}", o.run_root.display());
                return 2;
            }
        }
    };
    let base = sanitise(o.name.as_deref().unwrap_or(&o.model));
    if base.is_empty() {
        eprintln!("run: --name and --model are both empty after sanitising");
        return 2;
    }
    // `.` and `..` survive sanitising, and `run_dir.join("..")` is the parent
    // of the run root: with --force that would delete it.
    if base == "." || base == ".." || base.contains('/') {
        eprintln!("run: --name and --model must sanitise to a plain directory name (got {base:?})");
        return 2;
    }
    if run_root == root {
        eprintln!("run: refusing to stage a run inside the project itself");
        return 2;
    }
    if !o.dry_run && root.starts_with(&run_root) {
        eprintln!("warning  : the project sits inside the run root, so `reference/` (the");
        eprintln!("           solutions) is reachable from a run directory. Point --run-root");
        eprintln!("           somewhere outside the project.");
    }
    let model = if o.model.trim().is_empty() { base.clone() } else { o.model.clone() };
    let repeats = o.repeat.max(1);

    let mut results: Vec<(String, i32, f64, usize, usize)> = Vec::new();
    for rep in 0..repeats {
        let run_name = if repeats == 1 { base.clone() } else { format!("{base}-r{}", rep + 1) };
        let run_dir = run_root.join(&run_name);
        match one(root, o, &model, &run_name, &run_dir, &prompt) {
            Ok(Some((code, score, solved, tasks))) => results.push((run_name, code, score, solved, tasks)),
            Ok(None) => {} // dry run
            Err(code) => return code,
        }
        if o.dry_run {
            return 0;
        }
    }

    if repeats > 1 {
        println!();
        println!("== {} repeat(s) of {} ==", repeats, model);
        for (name, _, score, solved, tasks) in &results {
            println!("{name:<28} {score:>6.1}  {solved}/{tasks} solved");
        }
        let mean = results.iter().map(|r| r.2).sum::<f64>() / results.len() as f64;
        let lo = results.iter().map(|r| r.2).fold(f64::INFINITY, f64::min);
        let hi = results.iter().map(|r| r.2).fold(f64::NEG_INFINITY, f64::max);
        println!("{:<28} {mean:>6.1}  (min {lo:.1}, max {hi:.1})", "mean");
    }
    // A run that finished is a normal run (0); one that was cut off is not (3).
    results.iter().map(|r| r.1).max().unwrap_or(0)
}

/// One staged run. `Err(code)` is a setup failure that should stop a sweep.
fn one(
    root: &Path,
    o: &Opts,
    model: &str,
    run_name: &str,
    run_dir: &Path,
    prompt: &str,
) -> Result<Option<(i32, f64, usize, usize)>, i32> {
    let prompt_file = run_dir.join(".agent_prompt.txt");
    let agent = match agent_command(o, model, run_dir, root, &prompt_file) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("run: {e}");
            return Err(2);
        }
    };
    // Live speeds come from the model server itself: an explicit `--server`, or
    // the base URL of this model's own provider when that is a local server.
    let server = o.server.clone().or_else(|| local_server(model));
    let mut sampler = server.as_deref().and_then(|s| Sampler::new(s, server_model(model)));
    if o.server.is_some() && sampler.is_none() {
        eprintln!("run: --server must be a plain http:// URL; speeds will not be sampled");
    }

    println!("model    : {model}");
    println!("backend  : {}", o.backend.name());
    println!("run dir  : {}", run_dir.display());
    println!("md policy: {}", o.md.name());
    println!("tokens   : {}", server.as_deref().unwrap_or("not sampled"));
    println!("sandbox  : {}", if o.sandbox { "bwrap (run dir only, isolated opencode home)" } else { "off" });
    println!("limits   : {}", limit_line(o));
    println!("harness  : {}", project::harness_digest(root));
    if o.dry_run {
        println!();
        println!("dry run (nothing created); would execute in {}:", run_dir.display());
        println!("  {agent}");
        println!("then score with: bench score {}", run_dir.display());
        return Ok(None);
    }

    if run_dir.exists() {
        if !o.force {
            eprintln!("run dir already exists: {} (use --force to overwrite)", run_dir.display());
            return Err(2);
        }
        let _ = fs::remove_dir_all(run_dir);
    }
    if let Err(e) = fs::create_dir_all(run_dir) {
        eprintln!("run: cannot create {}: {e}", run_dir.display());
        return Err(2);
    }
    if let Err(e) = project::stage(root, run_dir, project::Src::Stubs, false) {
        eprintln!("run: cannot stage the tree: {e}");
        return Err(2);
    }
    for f in ["PROMPT.md", "README.md"] {
        if root.join(f).is_file() {
            let _ = fs::copy(root.join(f), run_dir.join(f));
        }
    }
    apply_md(run_dir, o.md);
    let _ = fs::create_dir_all(run_dir.join(".bench"));
    if let Err(e) = fs::write(&prompt_file, prompt) {
        eprintln!("run: cannot write {}: {e}", prompt_file.display());
        return Err(2);
    }

    // The sandbox wraps the agent (all of its descendants), not the runner: the
    // runner still has to read the project, stage the tree and score it. The
    // model is reachable only through a Unix socket relay, so the sandboxed
    // agent has no network route to anything else. This has to happen after
    // staging, which may wipe an existing run directory.
    let relay = if o.sandbox {
        match provider_base(model, o.server.as_deref())
            .map(|b| NetRelay::start(run_dir, &b))
            .transpose()
        {
            Ok(r) => r.flatten(),
            Err(e) => {
                eprintln!("run: cannot set up the model relay: {e} (use --no-sandbox to run unsandboxed)");
                return Err(2);
            }
        }
    } else {
        None
    };
    let agent = if o.sandbox {
        match sandbox_setup(run_dir, model, relay.as_ref()) {
            Ok(home) => sandbox_command(&agent, run_dir, &home, relay.as_ref(), model),
            Err(e) => {
                eprintln!("run: cannot set up the sandbox: {e} (use --no-sandbox to run unsandboxed)");
                return Err(2);
            }
        }
    } else {
        agent
    };

    // ------------------------------------------------------------- the agent
    let ctx = Ctx { model, run_name, run_dir, o, server: server.clone(), started: now() };
    let log_path = run_dir.join("agent.log");
    let steps_path = run_dir.join(".bench").join("steps.jsonl");
    // opencode speaks JSONL: keep that as the source of truth and render a
    // human log from it. Other backends write their output as it is.
    let structured = o.backend == Backend::Opencode;
    let (log_out, log_err) = if structured {
        match (File::create(&steps_path), File::create(&log_path)) {
            (Ok(out), Ok(err)) => (out, err),
            (Err(e), _) | (_, Err(e)) => {
                eprintln!("run: cannot create the agent log: {e}");
                return Err(2);
            }
        }
    } else {
        match File::create(&log_path).and_then(|f| f.try_clone().map(|c| (f, c))) {
            Ok(pair) => pair,
            Err(e) => {
                eprintln!("run: cannot create {}: {e}", log_path.display());
                return Err(2);
            }
        }
    };
    let pid_file = run_dir.join(".bench").join("agent.pid");
    let script = wrapper(&agent, &pid_file, &limit_script(o));
    println!();
    println!(
        "== running agent (wall clock: {}, no-progress: {}, kill-after: {}s) ==",
        if o.timeout > 0 { format!("{}s", o.timeout) } else { "none".into() },
        if o.stall > 0 { format!("{}s", o.stall) } else { "off".into() },
        o.kill_after
    );
    let mut child: Child = match Command::new("sh")
        .arg("-c")
        .arg(&script)
        .current_dir(run_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_out))
        .stderr(Stdio::from(log_err))
        // Its own process group: the agent and everything it starts can be
        // signalled as one, without trusting a pid file the agent can write.
        .process_group(0)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("run: cannot start the agent: {e}");
            return Err(2);
        }
    };
    let mut tail = File::open(if structured { &steps_path } else { &log_path }).ok();
    let mut tail_at = 0u64;
    let mut partial = String::new();
    let mut display = if structured {
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .ok()
    } else {
        None
    };
    let _ = ctx.state("running", None, 0, None);

    let start = Instant::now();
    let mut last_sig = signature(run_dir, 0);
    let mut last_change = Instant::now();
    let mut last_scrape = Instant::now();
    let mut last_cpu = 0u64;
    let mut status = "complete";
    loop {
        if child.try_wait().ok().flatten().is_some() {
            break;
        }
        stream(&mut tail, &mut tail_at, &mut partial, display.as_mut());
        let log_len = fs::metadata(&log_path).map(|m| m.len()).unwrap_or(0);
        let sig = signature(run_dir, log_len);
        if sig != last_sig {
            last_sig = sig;
            last_change = Instant::now();
        }
        // A model that is reading, thinking or running a tool may write
        // nothing for a while. CPU burned by the agent's process tree is
        // progress, so a working agent is not cut off for being quiet.
        let cpu = tree_cpu(read_pid(&pid_file).unwrap_or(child.id()));
        if cpu > last_cpu {
            last_cpu = cpu;
            last_change = Instant::now();
        }
        let _ = ctx.state("running", None, start.elapsed().as_secs(), None);
        if o.timeout > 0 && start.elapsed() >= Duration::from_secs(o.timeout) {
            status = "timeout";
            break;
        }
        if o.stall > 0 && last_change.elapsed() >= Duration::from_secs(o.stall) {
            status = "stalled";
            break;
        }
        // Sample last, and only when the limits allow another second: a slow
        // server read must not delay the cutoff decision.
        if let Some(sm) = sampler.as_mut()
            && last_scrape.elapsed() >= TOKEN_POLL
        {
            last_scrape = Instant::now();
            if let Some(s) = sm.sample() {
                if s.busy {
                    last_change = Instant::now();
                }
                write_tps(run_dir, &s, start.elapsed().as_secs(), server.as_deref().unwrap_or(""));
            }
        }
        std::thread::sleep(POLL);
    }

    if status != "complete" {
        let why = if status == "timeout" {
            format!("wall-clock limit {}s reached", o.timeout)
        } else {
            format!("no transcript or source change for {}s", o.stall)
        };
        println!();
        println!(">> cutting off agent ({why}) after {}s", start.elapsed().as_secs());
        println!(">> terminating its process group");
        let pid = child.id();
        kill_group(pid, "TERM");
        let deadline = Instant::now() + Duration::from_secs(o.kill_after);
        let mut reaped = None;
        while Instant::now() < deadline {
            match child.try_wait() {
                Ok(Some(s)) => {
                    reaped = Some(s);
                    break;
                }
                _ => std::thread::sleep(Duration::from_millis(200)),
            }
        }
        if reaped.is_none() {
            println!(">> still alive after {}s; sending SIGKILL", o.kill_after);
            kill_group(pid, "KILL");
        }
    }
    let agent_rc = match child.wait() {
        Ok(s) => s.code().map(|c| c as i64).unwrap_or(-1),
        Err(_) => -1,
    };
    stream(&mut tail, &mut tail_at, &mut partial, display.as_mut());
    flush_partial(&mut partial, display.as_mut());
    let elapsed = start.elapsed().as_secs();
    if agent_rc != 0 && status == "complete" {
        status = "agent-error";
    }
    // One last reading, so the report and the metadata carry the run's speeds.
    let last_speed = sampler.as_mut().and_then(|sm| sm.sample());
    if let Some(s) = &last_speed {
        write_tps(run_dir, s, elapsed, server.as_deref().unwrap_or(""));
    }
    let speed = speed_line(server.as_deref(), last_speed.as_ref(), elapsed);

    // ---------------------------------------------------------------- scoring
    println!();
    println!("== scoring ==");
    println!(">> live progress from another shell: bench watch {}", run_dir.display());
    let _ = ctx.state("scoring", Some(agent_rc), elapsed, None);
    let mut meta = o.meta.clone();
    let av = agent_version();
    meta.push(("agent_version".into(), av.clone()));
    meta.push((
        "fingerprint".into(),
        fingerprint(
            model,
            o.backend.name(),
            &av,
            server.as_deref().unwrap_or(""),
            o.md.name(),
            o.sandbox,
            o.timeout,
            o.stall,
            o.agent.as_deref(),
        ),
    ));
    for (k, v) in [
        ("model", ctx.model.to_string()),
        ("backend", o.backend.name().to_string()),
        ("name", run_name.to_string()),
        ("status", status.to_string()),
        ("agent_rc", agent_rc.to_string()),
        ("elapsed", elapsed.to_string()),
        ("started", ctx.started.to_string()),
        ("speed", speed.clone()),
        ("sandbox", if o.sandbox { "bwrap".to_string() } else { "off".to_string() }),
        ("sandbox_net", if o.sandbox { "isolated".to_string() } else { "host".to_string() }),
    ] {
        meta.push((k.to_string(), v));
    }
    if let Some(s) = &last_speed {
        meta.push(("prompt_tokens".into(), s.prompt.to_string()));
        meta.push(("gen_tokens".into(), s.made.to_string()));
        meta.push(("decode_tps".into(), format!("{:.2}", s.avg)));
        meta.push(("prefill_tps".into(), format!("{:.2}", s.pre_avg)));
        // The server's counters are server-wide: another client on the same
        // endpoint is included in these totals.
        meta.push(("metrics_scope".into(), "server-wide counters".into()));
        if elapsed > 0 {
            meta.push(("tokens_per_s".into(), format!("{:.2}", (s.prompt + s.made) as f64 / elapsed as f64)));
        }
    }
    let result_json = run_dir.join("result.json");
    let (code, report) = score::evaluate(
        root,
        &score::Opts {
            run_dir: run_dir.to_path_buf(),
            json: Some(result_json.clone()),
            meta,
            quiet: o.quiet,
            seed: o.seed,
            seeds: o.seeds.clone(),
            miri: false,
            clippy: !o.no_clippy,
            hidden: !o.no_hidden,
        },
    );
    let doc = fs::read_to_string(&result_json).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
    let headline = doc.as_ref().map(|v| v["headline"].clone()).unwrap_or_default();
    let score = headline["score"].as_f64().unwrap_or(0.0);
    let solved = headline["solved"].as_u64().unwrap_or(0) as usize;
    let tasks = headline["tasks"].as_u64().unwrap_or(0) as usize;
    let integrity = match doc.as_ref().and_then(|v| v["integrity"]["clean"].as_bool()) {
        Some(true) => "clean".to_string(),
        Some(false) => "TAMPERED (the score came from the pristine tests anyway)".to_string(),
        None => "unknown".to_string(),
    };
    let rules = match doc.as_ref().and_then(|v| v["rules"]["clean"].as_bool()) {
        Some(true) => "clean".to_string(),
        Some(false) => "VIOLATION".to_string(),
        None => "unknown".to_string(),
    };
    let leak = leak_check(&log_path, root);
    let mut header = String::new();
    header.push_str(&format!("# model     : {model}\n"));
    header.push_str(&format!("# backend   : {}\n", o.backend.name()));
    header.push_str(&format!("# name      : {run_name}\n"));
    header.push_str(&format!("# status    : {status}\n"));
    header.push_str(&format!("# agent-rc  : {agent_rc}\n"));
    header.push_str(&format!("# elapsed   : {elapsed}s\n"));
    header.push_str(&format!("# speed     : {speed}\n"));
    header.push_str(&format!("# md policy : {}\n", o.md.name()));
    header.push_str(&format!("# leak-check: {leak}\n"));
    header.push_str(&format!("# integrity : {integrity}\n"));
    header.push_str(&format!("# rules     : {rules}\n"));
    header.push_str(&format!("# scored-at : {}\n", iso8601(now())));
    header.push('\n');
    let _ = safe_write(&run_dir.join("RESULT.txt"), format!("{header}{report}\n").as_bytes());
    print!("{}", terminal_report(&report));
    let _ = ctx.state(status, Some(agent_rc), elapsed, Some(score));

    println!();
    println!("model    : {model}");
    println!("backend  : {}", o.backend.name());
    println!("run dir  : {}", run_dir.display());
    println!("agent log: {}", log_path.display());
    println!("results  : {}", run_dir.join("RESULT.txt").display());
    println!("elapsed  : {elapsed}s");
    println!("speed    : {speed}");
    println!("leak     : {leak}");
    println!("integrity: {integrity}");
    println!("rules    : {rules}");
    if leak.starts_with("SUSPECT") {
        println!("WARNING  : the transcript names the benchmark project - the agent may have");
        println!("           read reference/. Point --run-root outside the project next time.");
    }
    let exit = if status == "complete" {
        println!("STATUS   : complete");
        code
    } else {
        println!("STATUS   : INCOMPLETE - {status}; scored the partial tree");
        3
    };
    Ok(Some((exit, score, solved, tasks)))
}

impl Ctx<'_> {
    /// Publish a small state file so `bench watch` can report on a run that is
    /// still in flight. Written atomically; the monitor treats it as advisory.
    fn state(&self, status: &str, rc: Option<i64>, elapsed: u64, score: Option<f64>) -> std::io::Result<()> {
        let mut s = String::new();
        s.push_str(&format!("model={}\n", self.model));
        s.push_str(&format!("backend={}\n", self.o.backend.name()));
        s.push_str(&format!("name={}\n", self.run_name));
        s.push_str(&format!("server={}\n", self.server.as_deref().unwrap_or("")));
        s.push_str("setsid=yes\n");
        // The agent's pid, once the wrapper has published it.
        let pid = read_pid(&self.run_dir.join(".bench").join("agent.pid")).unwrap_or(0);
        s.push_str(&format!("pid={pid}\n"));
        s.push_str(&format!("started={}\n", self.started));
        s.push_str(&format!("timeout={}\n", self.o.timeout));
        s.push_str(&format!("stall={}\n", self.o.stall));
        s.push_str(&format!("elapsed={elapsed}\n"));
        s.push_str(&format!("status={status}\n"));
        if let Some(rc) = rc {
            s.push_str(&format!("rc={rc}\n"));
        }
        if let Some(sc) = score {
            s.push_str(&format!("score={sc:.1}\n"));
        }
        s.push_str(&format!("updated={}\n", now()));
        safe_write(&self.run_dir.join(".run_state"), s.as_bytes())
    }

}

// --------------------------------------------------------------- the agent

fn agent_command(o: &Opts, model: &str, run_dir: &Path, root: &Path, prompt_file: &Path) -> Result<String, String> {
    let dir = shq(&run_dir.to_string_lossy());
    let model = shq(model);
    let prompt = shq(&prompt_file.to_string_lossy());
    match o.backend {
        // OpenCode 2.0 takes the project from $PWD. `opencode run` no longer
        // has --dir, and a Rust `current_dir` does not update $PWD, so the
        // shell has to cd. Otherwise the agent edits whichever directory
        // launched bench, and this run directory never changes.
        Backend::Opencode => Ok(format!(
            "cd {dir} && opencode --standalone run --format json --model {model} --auto \"$(cat {prompt})\""
        )),
        // -l 0 turns off mini's $3 cost cap, which a local model trips or
        // never accounts for. --exit-immediately keeps a finished run from
        // waiting on a keypress when there is no terminal.
        Backend::Mini => Ok(format!(
            "mini -t \"$(cat {prompt})\" -m {model} -y -l 0 --exit-immediately"
        )),
        Backend::Cmd => {
            let Some(t) = &o.agent else {
                return Err("--backend cmd needs --agent 'CMD'".into());
            };
            // The command already runs with the run directory as its cwd;
            // {dir}, {root} and {prompt_file} are there for the rest.
            Ok(t.replace("{dir}", &dir)
                .replace("{root}", &shq(&root.to_string_lossy()))
                .replace("{prompt_file}", &prompt))
        }
    }
}

/// The `sh` script that owns the agent's lifetime: start it in its own process
/// group, record the pid for the supervisor, forward an interrupt to the group,
/// and exit with the agent's status.
///
/// The command goes through `sh -c` *once*, so a `cmd` template with several
/// statements stays one job: `setsid a; b &` would background only `b`, which
/// is not the pid the supervisor needs to signal.
fn wrapper(agent: &str, pid_file: &Path, limits: &str) -> String {
    let pid = shq(&pid_file.to_string_lossy());
    let launch = format!("sh -c {}", shq(&format!("{limits}{agent}")));
    format!(
        "set -u\n{launch} &\nagent=$!\nprintf '%s\\n' \"$$\" > {pid}\n\
         trap 'kill -s TERM -- \"-$agent\" 2>/dev/null || kill -s TERM \"$agent\" 2>/dev/null; wait \"$agent\" 2>/dev/null; exit 130' INT TERM HUP\n\
         wait \"$agent\"\nexit $?\n"
    )
}

/// `ulimit` statements for the agent's own shell, so a runaway agent cannot
/// fill the disk or exhaust the process table. Best effort on purpose: a
/// container may refuse a limit, and that must not fail the run.
fn limit_script(o: &Opts) -> String {
    let mut s = String::new();
    if o.proc_limit > 0 {
        s.push_str(&format!("ulimit -u {} 2>/dev/null; ", o.proc_limit));
    }
    if o.file_limit > 0 {
        // `-f` counts 512-byte blocks.
        s.push_str(&format!("ulimit -f {} 2>/dev/null; ", o.file_limit.saturating_mul(2048)));
    }
    if o.mem_limit > 0 {
        s.push_str(&format!("ulimit -v {} 2>/dev/null; ", o.mem_limit.saturating_mul(1024)));
    }
    s
}

fn limit_line(o: &Opts) -> String {
    let mib = |v: u64| if v > 0 { format!("{v} MiB") } else { "off".to_string() };
    format!(
        "file {}, processes {}, memory {}",
        mib(o.file_limit),
        if o.proc_limit > 0 { o.proc_limit.to_string() } else { "off".to_string() },
        mib(o.mem_limit)
    )
}

fn kill_group(pid: u32, sig: &str) {
    let script = format!("kill -s {sig} -- -{pid} 2>/dev/null || kill -s {sig} {pid} 2>/dev/null");
    let _ = Command::new("sh").arg("-c").arg(script).status();
}

fn read_pid(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// Copy whatever the agent has appended to its log to ours. In structured
/// mode the file is opencode's JSONL: complete lines are rendered into the
/// human log and to our stdout, and a half-written line waits for the rest.
fn stream(file: &mut Option<File>, at: &mut u64, partial: &mut String, mut display: Option<&mut File>) {
    let Some(f) = file.as_mut() else { return };
    let len = match f.metadata() {
        Ok(m) => m.len(),
        Err(_) => return,
    };
    if len < *at {
        *at = 0; // the log was replaced
        partial.clear();
    }
    if len == *at {
        return;
    }
    if f.seek(SeekFrom::Start(*at)).is_err() {
        return;
    }
    let mut buf = vec![0u8; (len - *at).min(1 << 20) as usize];
    if let Ok(n) = f.read(&mut buf) {
        *at += n as u64;
        let text = String::from_utf8_lossy(&buf[..n]);
        if display.is_none() {
            let mut out = std::io::stdout();
            let _ = out.write_all(&buf[..n]);
            let _ = out.flush();
            return;
        }
        partial.push_str(&text);
        while let Some(i) = partial.find('\n') {
            let line: String = partial.drain(..=i).collect();
            let line = line.trim_end();
            if line.is_empty() {
                continue;
            }
            let rendered = render_event(line);
            if rendered.is_empty() {
                continue;
            }
            if let Some(d) = display.as_mut() {
                let _ = d.write_all(rendered.as_bytes());
                let _ = d.flush();
            }
            let mut out = std::io::stdout();
            let _ = out.write_all(rendered.as_bytes());
            let _ = out.flush();
        }
    }
}

fn flush_partial(partial: &mut String, mut display: Option<&mut File>) {
    let line = partial.trim_end();
    if line.is_empty() {
        partial.clear();
        return;
    }
    let rendered = render_event(line);
    if let Some(d) = display.as_mut() {
        let _ = d.write_all(rendered.as_bytes());
    }
    let mut out = std::io::stdout();
    let _ = out.write_all(rendered.as_bytes());
    partial.clear();
}

/// One opencode JSONL event as the human log line(s) it stands for.
fn render_event(line: &str) -> String {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
        return format!("{line}\n");
    };
    let part = &v["part"];
    match v["type"].as_str().unwrap_or("") {
        "text" => {
            let t = part["text"].as_str().unwrap_or("").trim_end();
            if t.is_empty() {
                String::new()
            } else {
                format!("{t}\n")
            }
        }
        "tool_use" => {
            let tool = part["tool"].as_str().unwrap_or("tool");
            let st = &part["state"];
            let input = if tool == "shell" {
                st["input"]["command"].as_str().unwrap_or("").to_string()
            } else {
                st["title"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| st["input"].to_string())
            };
            let mut s = format!("$ {input}\n");
            for l in st["output"].as_str().unwrap_or("").lines() {
                s.push_str(l);
                s.push('\n');
            }
            s
        }
        "step_finish" => {
            let t = &part["tokens"];
            format!(
                "-- step {} ({} in / {} out tokens)\n",
                part["reason"].as_str().unwrap_or("?"),
                t["input"].as_u64().unwrap_or(0),
                t["output"].as_u64().unwrap_or(0)
            )
        }
        _ => String::new(),
    }
}

// -------------------------------------------------------------- supervision

/// A cheap fingerprint of everything a working agent touches: the transcript
/// and the metadata of the tree it edits. Any change means it is still working.
fn signature(dir: &Path, log_len: u64) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut mix = |bytes: &[u8]| {
        for b in bytes {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100_0000_01b3);
        }
    };
    mix(&log_len.to_le_bytes());
    let mut stack = vec![dir.join("tasks")];
    let mut entries: Vec<(String, u64, u64)> = Vec::new();
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if matches!(name.as_str(), "target" | ".git" | ".bench") {
                continue;
            }
            let p = e.path();
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
                stack.push(p);
            } else {
                let t = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(0);
                entries.push((p.to_string_lossy().into_owned(), t, meta.len()));
            }
        }
    }
    entries.sort();
    for (p, t, len) in entries {
        mix(p.as_bytes());
        mix(&t.to_le_bytes());
        mix(&len.to_le_bytes());
    }
    h
}

// ------------------------------------------------------------------ tokens

/// The live speeds a model server is giving, as `bench watch` and the TUI show
/// them: the two rates, the run's totals, and the averages they build up.
///
/// This is the same readout `scripts/tps_sample.sh` builds for the shell
/// benchmark - a decode speed and a prefill speed - taken from the counters the
/// server publishes about *itself* instead of from deltas between two samples,
/// so a value here is what it was doing at that instant.
#[derive(Clone, Copy, Default)]
struct Speed {
    /// Cumulative prompt (prefill) tokens the server has processed.
    prompt: u64,
    /// Cumulative tokens it has generated.
    made: u64,
    /// Decode tok/s right now (0 when it is not decoding).
    decode: f64,
    /// The last prefill tok/s it reported, kept while it decodes: prefill is a
    /// burst at the start of a request, and a reader wants the burst, not the
    /// zero that follows it.
    prefill: f64,
    /// Average decode tok/s over the seconds it has spent decoding.
    avg: f64,
    /// Average prefill tok/s over the seconds it has spent prefilling.
    pre_avg: f64,
    /// The fastest decode speed seen so far.
    peak: f64,
    /// A request is in flight.
    busy: bool,
    /// `decoding`, `prefilling`, `idle`, or empty when the slot was not read.
    phase: &'static str,
    /// Tokens generated so far in the current reply, from the slot.
    turn_decoded: u64,
    /// Prompt tokens processed and the prompt size, from the slot.
    turn_done: u64,
    turn_total: u64,
    /// Live tok/s of `phase`, measured between two slot reads. 0 when unknown.
    rate: f64,
}

/// Samples one model server's Prometheus endpoint while the agent works, and
/// hands each reading to `.tps_state`.
///
/// Both speeds come from gauges the server keeps itself
/// (`llamacpp:predicted_tokens_seconds` and `llamacpp:prompt_tokens_seconds`),
/// and the averages from its own seconds counters, so nothing here has to guess
/// at a rate from the gap between two polls. llama.cpp needs `--metrics` for
/// them; vLLM serves counters by default. Plain `http://` only, and best
/// effort: a server that does not answer keeps the last numbers rather than
/// failing the run.
struct Sampler {
    host: String,
    port: u16,
    path: String,
    /// Carried between samples, because one response only ever holds the last
    /// value: the last prefill speed, and the best decode speed seen.
    prefill: f64,
    peak: f64,
    /// The id the server knows, for `/slots?model=`.
    model: String,
    /// Server counter baselines, for attributing deltas to this run.
    last_prompt: Option<u64>,
    last_made: Option<u64>,
    last_task: Option<i64>,
    /// Deltas seen while this run's slot was busy (or a turn just ended).
    prompt_total: u64,
    made_total: u64,
}

impl Sampler {
    /// `None` when `server` is not a plain `http://` URL.
    fn new(server: &str, model: &str) -> Option<Sampler> {
        let (host, port, mut path) = parse_http(server)?;
        // A router (llama.cpp's `--models-preset`, vLLM with several models)
        // serves everything behind one port and has to be told which model to
        // report on; the id it knows is the part after the provider.
        if !path.contains('?') && !model.is_empty() {
            path = format!("{path}?model={}", url_encode(model));
        }
        Some(Sampler { host, port, path, prefill: 0.0, peak: 0.0, model: model.to_string(), last_prompt: None, last_made: None, last_task: None, prompt_total: 0, made_total: 0 })
    }

    fn sample(&mut self) -> Option<Speed> {
        let body = http_get(&self.host, self.port, &self.path, Duration::from_secs(2))?;
        let c = read_metrics(&body);
        if !c.seen {
            return None;
        }
        if c.prefill > 0.0 {
            self.prefill = c.prefill;
        }
        if c.decode > self.peak {
            self.peak = c.decode;
        }
        // The rate gauges stay at 0 for a whole reply and only flicker after it
        // ends. The slot says which phase this is, and the gap between two
        // reads of it is the live speed.
        let turn = observe_turn(&format!("http://{}:{}", self.host, self.port), &self.model);
        let turn_task = turn.as_ref().map(|t| t.task);
        let busy_now = turn.as_ref().map(|t| t.phase != "idle").unwrap_or(c.busy);
        // The server counters are server-wide. A delta belongs to this run
        // only while its own slot is busy, or on the sample where its turn
        // ended (the slot's task id changed).
        if let (Some(lp), Some(lm)) = (self.last_prompt, self.last_made) {
            let ended = matches!((self.last_task, turn_task), (Some(a), Some(b)) if a != b);
            if busy_now || ended {
                self.prompt_total = self.prompt_total.saturating_add(c.prompt.saturating_sub(lp));
                self.made_total = self.made_total.saturating_add(c.made.saturating_sub(lm));
            }
        }
        self.last_prompt = Some(c.prompt);
        self.last_made = Some(c.made);
        self.last_task = turn_task;
        // With slot information the deltas are attributed; without it the
        // cumulative server counters are the only thing available.
        let (prompt, made) = if turn.is_some() {
            (self.prompt_total, self.made_total)
        } else {
            (c.prompt, c.made)
        };
        let (phase, rate, decode, prefill, busy) = match &turn {
            Some(t) if t.phase == "decoding" => {
                ("decoding", t.rate, if t.rate > 0.0 { t.rate } else { 0.0 }, self.prefill, true)
            }
            Some(t) if t.phase == "prefilling" => {
                if t.rate > 0.0 {
                    self.prefill = t.rate;
                }
                ("prefilling", t.rate, 0.0, self.prefill, true)
            }
            Some(t) => (t.phase, 0.0, 0.0, self.prefill, false),
            None => ("", 0.0, c.decode, self.prefill, c.busy),
        };
        if decode > self.peak {
            self.peak = decode;
        }
        Some(Speed {
            prompt,
            made,
            decode,
            prefill,
            avg: if c.gen_s > 0.0 { c.made as f64 / c.gen_s } else { 0.0 },
            pre_avg: if c.prompt_s > 0.0 { c.prompt as f64 / c.prompt_s } else { 0.0 },
            peak: self.peak,
            busy,
            phase,
            turn_decoded: turn.as_ref().map(|t| t.decoded).unwrap_or(0),
            turn_done: turn.as_ref().map(|t| t.processed).unwrap_or(0),
            turn_total: turn.as_ref().map(|t| t.prompt).unwrap_or(0),
            rate,
        })
    }
}

/// What one slot read says the server is doing right now.
pub(crate) struct LiveTurn {
    /// The server's id for the request this slot is serving.
    pub task: i64,
    pub phase: &'static str,
    pub rate: f64,
    pub processed: u64,
    pub prompt: u64,
    pub decoded: u64,
}

struct SlotMem {
    at: Instant,
    task: i64,
    processed: u64,
    decoded: u64,
}

static SLOT_MEM: Mutex<BTreeMap<String, SlotMem>> = Mutex::new(BTreeMap::new());

/// Read `/slots` and turn the change since the previous read into a phase and
/// a tok/s. `None` when the server does not answer.
pub(crate) fn observe_turn(server: &str, model: &str) -> Option<LiveTurn> {
    let (host, port) = http_origin(server)?;
    let id = server_model(model);
    let path = if id.is_empty() {
        "/slots".to_string()
    } else {
        format!("/slots?model={}", url_encode(id))
    };
    let body = http_get(&host, port, &path, Duration::from_millis(800))?;
    let raw = parse_slot(&body)?;
    let key = format!("{host}:{port}/{id}");
    let mut mem = SLOT_MEM.lock().unwrap_or_else(|e| e.into_inner());
    let prev = mem.get(&key).map(|m| (m.at, m.task, m.processed, m.decoded));
    let now = Instant::now();
    mem.insert(key, SlotMem { at: now, task: raw.0, processed: raw.3, decoded: raw.4 });
    drop(mem);
    let dt = prev.and_then(|(at, task, processed, decoded)| {
        let dt = now.saturating_duration_since(at).as_secs_f64();
        (task == raw.0 && (0.2..15.0).contains(&dt)).then_some((dt, processed, decoded))
    });
    Some(live_from(raw.0, raw.1, raw.2, raw.3, raw.4, dt))
}

/// `(task, processing, prompt, processed, decoded)`.
fn parse_slot(body: &str) -> Option<(i64, bool, u64, u64, u64)> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let slot = v.as_array()?.first()?;
    let num = |k: &str| slot.get(k).and_then(|n| n.as_u64()).unwrap_or(0);
    let task = slot.get("id_task").and_then(|n| n.as_i64()).unwrap_or(-1);
    let processing = slot.get("is_processing").and_then(|b| b.as_bool()).unwrap_or(false);
    let decoded = slot
        .get("next_token")
        .and_then(|a| a.as_array())
        .and_then(|a| a.first())
        .and_then(|t| t.get("n_decoded"))
        .and_then(|n| n.as_u64())
        .unwrap_or(0);
    Some((task, processing, num("n_prompt_tokens"), num("n_prompt_tokens_processed"), decoded))
}

/// `prev` is `(seconds since the last read, processed then, decoded then)` for
/// the same task. A reply in progress has `n_decoded > 0`; until then the slot
/// is still prefilling.
fn live_from(task: i64, processing: bool, prompt: u64, processed: u64, decoded: u64, prev: Option<(f64, u64, u64)>) -> LiveTurn {
    let phase = if !processing {
        "idle"
    } else if decoded > 0 {
        "decoding"
    } else {
        "prefilling"
    };
    let rate = match (phase, prev) {
        ("decoding", Some((dt, _, was))) if decoded > was => (decoded - was) as f64 / dt,
        ("prefilling", Some((dt, was, _))) if processed > was => (processed - was) as f64 / dt,
        _ => 0.0,
    };
    LiveTurn { task, phase, rate, processed, prompt, decoded }
}

fn http_origin(server: &str) -> Option<(String, u16)> {
    let rest = server.strip_prefix("http://")?;
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return None;
    }
    match authority.rsplit_once(':') {
        Some((h, p)) => Some((h.to_string(), p.parse().ok()?)),
        None => Some((authority.to_string(), 80)),
    }
}

/// What one Prometheus page said, for the one model the run drives.
#[derive(Default)]
struct Counters {
    prompt: u64,
    made: u64,
    /// Seconds the server has spent prefilling / decoding, for the averages.
    prompt_s: f64,
    gen_s: f64,
    /// The two live gauges, in tok/s.
    prefill: f64,
    decode: f64,
    busy: bool,
    /// At least one counter this understands was there, so the page is a
    /// counters document rather than an error an idle router returned.
    seen: bool,
}

/// Every metric name it looks for is matched on a substring: llama.cpp prefixes
/// them with `llamacpp:` and vLLM with `vllm:`, and both spell the same idea a
/// little differently (`tokens_predicted_total` vs `generation_tokens_total`).
fn read_metrics(body: &str) -> Counters {
    let mut c = Counters::default();
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut it = line.split_whitespace();
        let (Some(name), Some(value)) = (it.next(), it.next()) else { continue };
        let Ok(v) = value.parse::<f64>() else { continue };
        if name.contains("prompt_tokens_total") {
            c.prompt += if v > 0.0 { v as u64 } else { 0 };
        } else if name.contains("tokens_predicted_total")
            || name.contains("generation_tokens_total")
            || name.contains("completion_tokens_total")
        {
            c.made += if v > 0.0 { v as u64 } else { 0 };
        } else if name.contains("prompt_seconds_total") {
            c.prompt_s = v;
        } else if name.contains("tokens_predicted_seconds_total") {
            c.gen_s = v;
        } else if name.contains("prompt_tokens_seconds") || name.contains("avg_prompt_throughput_toks_per_s") {
            c.prefill = v;
        } else if name.contains("predicted_tokens_seconds") || name.contains("avg_generation_throughput_toks_per_s") {
            c.decode = v;
        } else if name.contains("requests_processing") || name.contains("requests_running") {
            c.busy = v > 0.0;
        } else {
            continue;
        }
        c.seen = true;
    }
    c
}

/// Split `http://host[:port][/path][?query]` into the host, the port and the
/// path of the server's counters page.
///
/// `/v1` is dropped and an explicit `/metrics` is not doubled up, so `--server`
/// takes anything from `http://127.0.0.1:8080` to `http://127.0.0.1:8080/v1` -
/// including the base URL an agent's own config calls the server.
fn parse_http(url: &str) -> Option<(String, u16, String)> {
    let rest = url.strip_prefix("http://")?;
    let (authority, tail) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse().ok()?),
        None => (authority.to_string(), 80),
    };
    if host.is_empty() {
        return None;
    }
    let (path, query) = match tail.split_once('?') {
        Some((p, q)) => (p, format!("?{q}")),
        None => (tail, String::new()),
    };
    let base = path.trim_end_matches('/');
    let base = base.strip_suffix("/metrics").unwrap_or(base).trim_end_matches('/');
    let base = base.strip_suffix("/v1").unwrap_or(base);
    Some((host, port, format!("{base}/metrics{query}")))
}

/// The model server a run's own provider points at, when there is one and it is
/// local. Only loopback is used without being asked: a run against a hosted
/// provider must not start polling somebody's public API once a second.
fn local_server(model: &str) -> Option<String> {
    let provider = model.split_once('/')?.0;
    let base = project::provider_bases().remove(provider)?;
    let (host, _, _) = parse_http(&base)?;
    (host == "localhost" || host == "::1" || host.starts_with("127.")).then_some(base)
}

/// The id the server knows: `opencode models` prints `provider/model`, and the
/// server is only ever told the part after the provider.
fn server_model(model: &str) -> &str {
    model.split_once('/').map(|(_, m)| m).unwrap_or(model)
}

/// Percent-encode what a query string would swallow. Model ids are letters,
/// digits and `._:-` in practice, so this is belt and braces.
fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"._-:".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Publish the live speeds for `bench watch` and the TUI. Written atomically,
/// and read-only for them.
fn write_tps(dir: &Path, s: &Speed, elapsed: u64, server: &str) {
    let line = format!(
        "src=metrics\nscope=server\nbusy={}\nphase={}\nprompt={}\ngen={}\ndec={:.2}\npre={:.2}\navg={:.2}\npeak={:.2}\nrate={:.2}\nturn_decoded={}\nturn_done={}\nturn_total={}\nelapsed={elapsed}\nserver={server}\n",
        u8::from(s.busy),
        s.phase,
        s.prompt,
        s.made,
        s.decode,
        s.prefill,
        s.avg,
        s.peak,
        s.rate,
        s.turn_decoded,
        s.turn_done,
        s.turn_total
    );
    let _ = safe_write(&dir.join(".tps_state"), line.as_bytes());
}

fn http_get(host: &str, port: u16, path: &str, timeout: Duration) -> Option<String> {
    let addr = (host, port).to_socket_addrs().ok()?.next()?;
    let mut s = TcpStream::connect_timeout(&addr, timeout).ok()?;
    s.set_read_timeout(Some(timeout)).ok()?;
    s.set_write_timeout(Some(timeout)).ok()?;
    write!(s, "GET {path} HTTP/1.1\r\nHost: {host}\r\nAccept: text/plain\r\nConnection: close\r\n\r\n").ok()?;
    let mut buf = Vec::new();
    let _ = s.take(1 << 22).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf).into_owned();
    Some(http_body(&text))
}

/// Headers and body. llama.cpp sends `/slots` with chunked encoding, and the
/// chunk sizes are not part of the JSON.
fn http_body(raw: &str) -> String {
    let Some(i) = raw.find("\r\n\r\n") else {
        return raw.to_string();
    };
    let headers = &raw[..i];
    let body = &raw[i + 4..];
    if headers.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        dechunk(body.as_bytes())
    } else {
        body.to_string()
    }
}

/// Chunked transfer decoding on bytes: a chunk boundary is not a UTF-8
/// boundary, so this must never slice a `str`.
fn dechunk(mut body: &[u8]) -> String {
    let mut out: Vec<u8> = Vec::new();
    while let Some(i) = body.windows(2).position(|w| w == b"\r\n") {
        let size_line = String::from_utf8_lossy(&body[..i]);
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let Ok(size) = usize::from_str_radix(size_hex, 16) else {
            break;
        };
        if size == 0 {
            break;
        }
        let rest = &body[i + 2..];
        if rest.len() < size {
            out.extend_from_slice(rest);
            break;
        }
        out.extend_from_slice(&rest[..size]);
        body = &rest[size..];
        if body.starts_with(b"\r\n") {
            body = &body[2..];
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The `speed` line of the run's report: what the server did over the whole
/// run, as opposed to the live speeds `.tps_state` carries.
fn speed_line(server: Option<&str>, speed: Option<&Speed>, elapsed: u64) -> String {
    let Some(server) = server else { return "not sampled".into() };
    let Some(s) = speed else { return format!("unavailable (no counters at {server})") };
    format!(
        "{} prompt, {} generated (decode avg {:.1} tok/s, prefill avg {:.1} tok/s over {elapsed}s)",
        s.prompt, s.made, s.avg, s.pre_avg
    )
}

// ------------------------------------------------------------------- misc

/// The report without the per-section FAIL dump: that goes to RESULT.txt, while
/// the terminal keeps the table, the totals and the integrity lines.
fn terminal_report(text: &str) -> String {
    let Some(start) = text.find("\nFAILURES\n") else { return text.to_string() };
    let Some(end) = text[start..].find("\nINTEGRITY: ").map(|i| start + i) else { return text.to_string() };
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..start]);
    out.push_str(&text[end..]);
    out
}

fn apply_md(dir: &Path, md: Md) {
    match md {
        Md::Keep => {}
        Md::Harness => {
            let _ = fs::remove_file(dir.join("README.md"));
            let _ = fs::remove_file(dir.join("PROMPT.md"));
        }
        Md::All => {
            let mut stack = vec![dir.to_path_buf()];
            while let Some(d) = stack.pop() {
                let Ok(rd) = fs::read_dir(&d) else { continue };
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if matches!(name.as_str(), "target" | ".git" | ".bench") {
                        continue;
                    }
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if name.ends_with(".md") {
                        let _ = fs::remove_file(p);
                    }
                }
            }
        }
    }
}

/// A weak, transcript-only hint. The real protection is that `reference/` and
/// `hidden/` are never staged into the run directory at all.
fn leak_check(log: &Path, root: &Path) -> String {
    let Ok(text) = fs::read_to_string(log) else { return "clean".into() };
    let project = text.matches(&root.to_string_lossy().to_string()).count();
    let reference = text.matches("reference/").count();
    if project == 0 && reference == 0 {
        "clean".into()
    } else {
        format!("SUSPECT ({project} mention(s) of the project path, {reference} of reference/)")
    }
}

fn which_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var("PATH").ok()?;
    path.split(':')
        .map(|d| Path::new(d).join(name))
        .find(|p| p.is_file())
}

// ------------------------------------------------------------------ sandbox

/// A TCP endpoint a model server or provider is reached at.
fn origin_of(url: &str) -> Option<(String, u16, String)> {
    let (scheme, rest) = if let Some(r) = url.strip_prefix("https://") {
        ("https", r)
    } else if let Some(r) = url.strip_prefix("http://") {
        ("http", r)
    } else {
        return None;
    };
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return None;
    }
    match authority.rsplit_once(':') {
        Some((h, p)) => Some((h.to_string(), p.parse().ok()?, scheme.to_string())),
        None => Some((authority.to_string(), if scheme == "https" { 443 } else { 80 }, scheme.to_string())),
    }
}

/// The port the sandbox-side relay listens on. It only has to be free inside
/// the sandbox's own network namespace.
const PROXY_PORT: u16 = 45999;
/// The plaintext filter behind the TLS terminator.
const FILTER_PORT: u16 = 46000;

/// TLS termination can be turned off for a client that does not trust the
/// sandbox CA: the raw relay then only pins the server name.
fn tls_termination() -> bool {
    std::env::var("BENCH_RELAY_TLS").map(|v| v != "0").unwrap_or(true)
}

/// The model provider's base URL for this model, when one is known.
fn provider_base(model: &str, server: Option<&str>) -> Option<String> {
    if let Some(s) = server {
        return Some(s.to_string());
    }
    let provider = model.split_once('/')?.0;
    crate::project::provider_bases().remove(provider)
}

/// Host-side half of the model relay: a Unix socket that forwards to the real
/// model endpoint. The sandbox has no route anywhere, and the only thing
/// mounted into it is this socket.
struct NetRelay {
    children: Vec<Child>,
    sock: PathBuf,
    host: String,
    scheme: String,
    path: String,
    /// The sandbox terminates TLS and talks plaintext HTTP to the filter.
    tls: bool,
}

impl NetRelay {
    fn start(run_dir: &Path, base: &str) -> Result<Option<NetRelay>, String> {
        let Some((host, port, scheme)) = origin_of(base) else {
            return Ok(None);
        };
        let sock = run_dir.join(".bench").join("model.sock");
        let _ = fs::remove_file(&sock);
        let exe = std::env::current_exe().map_err(|e| format!("cannot find the bench binary: {e}"))?;
        let tls = scheme == "https" && tls_termination();
        let mut children = Vec::new();
        let mut connect = format!("tcp:{host}:{port}");
        if tls {
            // Upstream half: the filter speaks plaintext to a local terminator
            // that re-originates TLS to the real provider.
            let up = free_port()?;
            children.push(
                Command::new("socat")
                    .args([
                        format!("TCP-LISTEN:{up},fork,reuseaddr"),
                        format!("OPENSSL-CONNECT:{host}:{port}"),
                    ])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .process_group(0)
                    .spawn()
                    .map_err(|e| format!("cannot start the upstream TLS terminator: {e}"))?,
            );
            connect = format!("tcp:127.0.0.1:{up}");
        }
        children.push(
            {
                let mut cmd = Command::new(&exe);
                cmd.args([
                    "relay",
                    "--listen",
                    &format!("unix:{}", sock.display()),
                    "--connect",
                    &connect,
                    "--model-api",
                    "--allow-host",
                    &host,
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null());
                // Denials and errors are the one thing worth keeping: a 403
                // the agent sees must be explainable afterwards.
                match fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(run_dir.join(".bench").join("relay.log"))
                {
                    Ok(f) => cmd.stderr(Stdio::from(f)),
                    Err(_) => cmd.stderr(Stdio::null()),
                };
                cmd.process_group(0)
                    .spawn()
                    .map_err(|e| format!("cannot start the model relay: {e}"))?
            },
        );
        for _ in 0..100 {
            if sock.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if !sock.exists() {
            return Err("the model relay did not create its socket".into());
        }
        let path = base
            .split_once("://")
            .and_then(|(_, rest)| rest.find('/').map(|i| rest[i..].trim_end_matches('/').to_string()))
            .unwrap_or_default();
        Ok(Some(NetRelay { children, sock, host, scheme, path, tls }))
    }

    /// What the sandboxed agent should call instead of the real endpoint.
    fn client_base(&self) -> String {
        format!("{}://{}:{}{}", self.scheme, self.host, PROXY_PORT, self.path)
    }
}

impl Drop for NetRelay {
    fn drop(&mut self) {
        for child in &mut self.children {
            kill_group(child.id(), "TERM");
            let _ = child.wait();
        }
    }
}

/// An ephemeral loopback port for the upstream terminator.
fn free_port() -> Result<u16, String> {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .map_err(|e| format!("cannot find a free port: {e}"))
}

/// A local CA and a leaf for `host`, written next to the relay socket, plus a
/// CA bundle combining the system roots with the sandbox CA. The leaf key is
/// readable by the agent (it lives in the run tree), which is acceptable: the
/// CA is trusted only inside this sandbox.
fn tls_material(dir: &Path, host: &str) -> Result<(), String> {
    let run = |args: &[&str]| -> Result<(), String> {
        let out = Command::new("openssl")
            .args(args)
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("cannot run openssl: {e}"))?;
        if out.success() {
            Ok(())
        } else {
            Err(format!("openssl {} failed", args.first().copied().unwrap_or("")))
        }
    };
    let ca_key = "sandbox-ca.key";
    let ca_pem = "sandbox-ca.pem";
    let leaf_key = "sandbox-leaf.key";
    let leaf_csr = "sandbox-leaf.csr";
    let leaf_pem = "sandbox-leaf.pem";
    let ext = dir.join("sandbox-leaf.ext");
    fs::write(&ext, format!("subjectAltName=DNS:{host}\n")).map_err(|e| e.to_string())?;
    run(&["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", ca_key, "-out", ca_pem, "-days", "2", "-subj", "/CN=bench-sandbox-ca"])?;
    run(&["req", "-newkey", "rsa:2048", "-nodes", "-keyout", leaf_key, "-out", leaf_csr, "-subj", &format!("/CN={host}")])?;
    run(&["x509", "-req", "-in", leaf_csr, "-CA", ca_pem, "-CAkey", ca_key, "-CAcreateserial", "-out", leaf_pem, "-days", "2", "-extfile", &ext.to_string_lossy()])?;
    // The client bundle: the system roots plus the sandbox CA.
    let mut bundle = fs::read("/etc/ssl/certs/ca-certificates.crt").unwrap_or_default();
    bundle.extend_from_slice(fs::read(dir.join(ca_pem)).unwrap_or_default().as_slice());
    fs::write(dir.join("sandbox-ca-bundle.pem"), bundle).map_err(|e| e.to_string())?;
    Ok(())
}

// ------------------------------------------------------------- model relay
//
// The sandbox has no route off the machine, so the model is reached through a
// Unix socket the runner mounts in. This relay is both halves of that socket,
// and on the sandbox side it only admits model API requests: an agent cannot
// use it as a general tunnel to the model host.

enum Conn {
    Tcp(TcpStream),
    Unix(std::os::unix::net::UnixStream),
}

impl Read for Conn {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Conn::Tcp(s) => s.read(b),
            Conn::Unix(s) => s.read(b),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        match self {
            Conn::Tcp(s) => s.write(b),
            Conn::Unix(s) => s.write(b),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Conn::Tcp(s) => s.flush(),
            Conn::Unix(s) => s.flush(),
        }
    }
}

impl Conn {
    fn dup(&self) -> std::io::Result<Conn> {
        match self {
            Conn::Tcp(s) => Ok(Conn::Tcp(s.try_clone()?)),
            Conn::Unix(s) => Ok(Conn::Unix(s.try_clone()?)),
        }
    }
}

fn connect_spec(spec: &str) -> std::io::Result<Conn> {
    if let Some(addr) = spec.strip_prefix("tcp:") {
        Ok(Conn::Tcp(TcpStream::connect(addr)?))
    } else if let Some(path) = spec.strip_prefix("unix:") {
        Ok(Conn::Unix(std::os::unix::net::UnixStream::connect(path)?))
    } else {
        Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "connect must be tcp:HOST:PORT or unix:PATH"))
    }
}

pub fn relay(listen: &str, connect: &str, allow_host: Option<&str>, model_api: bool) -> i32 {
    let serve = |client: Conn| {
        let connect = connect.to_string();
        let host = allow_host.map(str::to_string);
        std::thread::spawn(move || worker(client, &connect, host.as_deref(), model_api));
    };
    if let Some(addr) = listen.strip_prefix("tcp:") {
        let Ok(l) = std::net::TcpListener::bind(addr) else {
            eprintln!("relay: cannot bind {addr}");
            return 2;
        };
        for c in l.incoming().flatten() {
            serve(Conn::Tcp(c));
        }
    } else if let Some(path) = listen.strip_prefix("unix:") {
        let _ = fs::remove_file(path);
        let Ok(l) = std::os::unix::net::UnixListener::bind(path) else {
            eprintln!("relay: cannot bind {path}");
            return 2;
        };
        for c in l.incoming().flatten() {
            serve(Conn::Unix(c));
        }
    } else {
        eprintln!("relay: --listen must be tcp:ADDR or unix:PATH");
        return 2;
    }
    0
}

fn worker(mut client: Conn, connect: &str, allow_host: Option<&str>, model_api: bool) {
    let Ok(mut server) = connect_spec(connect) else { return };
    // Read the request head (or the first TLS record) before deciding.
    let mut head: Vec<u8> = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let need = if head.first() == Some(&0x16) && head.len() >= 5 {
            let n = u16::from_be_bytes([head[3], head[4]]) as usize;
            5 + n
        } else {
            usize::MAX
        };
        if head.len() >= need || head.windows(4).any(|w| w == b"\r\n\r\n") || head.len() > 64 * 1024 {
            break;
        }
        match client.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => head.extend_from_slice(&buf[..n]),
        }
    }
    if model_api && !allowed(&head, allow_host) {
        eprintln!("relay: denied {}", request_line(&head));
        deny(&mut client);
        return;
    }
    let tls = head.first() == Some(&0x16);
    let (Ok(mut cr), Ok(mut sr)) = (client.dup(), server.dup()) else { return };
    // Responses are opaque and go the other way untouched.
    let t = std::thread::spawn(move || {
        let mut c = client;
        let _ = std::io::copy(&mut sr, &mut c);
    });
    if tls || !model_api {
        // A TLS payload cannot be inspected without terminating it; the host
        // pin above is the strongest guarantee possible there.
        if server.write_all(&head).is_ok() {
            let _ = std::io::copy(&mut cr, &mut server);
        }
    } else {
        // Plaintext: every request on a kept-alive connection is checked, and
        // its body is framed by Content-Length rather than blind-copied.
        let mut pending = head;
        loop {
            // A read can return the head and part of the body together: split
            // them so the body is forwarded exactly once.
            let Some(end) = pending.windows(4).position(|w| w == b"\r\n\r\n") else {
                eprintln!("relay: denied a malformed request");
                deny(&mut cr);
                break;
            };
            let head_bytes = pending[..end + 4].to_vec();
            let extra = pending[end + 4..].to_vec();
            if !allowed(&head_bytes, allow_host) {
                eprintln!("relay: denied {}", request_line(&head_bytes));
                deny(&mut cr);
                break;
            }
            // Browser-only headers are not part of a model API request, and a
            // local server with a CORS allow-list refuses an unexpected Origin.
            if server.write_all(&clean_head(&head_bytes)).is_err() {
                break;
            }
            let mut left = content_length(&head_bytes).unwrap_or(0);
            let take = (extra.len() as u64).min(left) as usize;
            if take > 0 {
                if server.write_all(&extra[..take]).is_err() {
                    break;
                }
                left -= take as u64;
            }
            if left > 0 && !forward_body(&mut cr, &mut server, left) {
                break;
            }
            if header_has(&head_bytes, "transfer-encoding:") {
                // Chunked requests cannot be framed without parsing the
                // chunks, so the connection ends after this one.
                break;
            }
            pending.clear();
            if read_head(&mut cr, &mut pending).is_none() {
                break;
            }
        }
    }
    let _ = t.join();
}

/// The request head without browser-only headers (`Origin`, `Sec-Fetch-*`),
/// which a model API neither needs nor always tolerates.
fn clean_head(head: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(head);
    let mut out = String::new();
    for (i, line) in text.split("\r\n").enumerate() {
        if i == 0 {
            out.push_str(line);
            out.push_str("\r\n");
            continue;
        }
        if line.is_empty() {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("origin:") || lower.starts_with("sec-fetch-") {
            continue;
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    out.into_bytes()
}

fn deny(c: &mut Conn) {
    let _ = c.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
}

/// The first line of a request, for the relay log.
fn request_line(head: &[u8]) -> String {
    String::from_utf8_lossy(head)
        .lines()
        .next()
        .unwrap_or("")
        .to_string()
}

/// Read one HTTP request head, or the first TLS record; `None` at EOF.
fn read_head(r: &mut Conn, out: &mut Vec<u8>) -> Option<()> {
    let mut buf = [0u8; 8192];
    loop {
        let need = if out.first() == Some(&0x16) && out.len() >= 5 {
            let n = u16::from_be_bytes([out[3], out[4]]) as usize;
            5 + n
        } else {
            usize::MAX
        };
        if out.len() >= need || out.windows(4).any(|w| w == b"\r\n\r\n") || out.len() > 64 * 1024 {
            return Some(());
        }
        match r.read(&mut buf) {
            Ok(0) | Err(_) => return None,
            Ok(n) => out.extend_from_slice(&buf[..n]),
        }
    }
}

fn header_text(head: &[u8], name: &str) -> Option<String> {
    let text = String::from_utf8_lossy(head);
    for line in text.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().to_ascii_lowercase() == name
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

fn header_has(head: &[u8], name: &str) -> bool {
    header_text(head, name.trim_end_matches(':')).is_some()
}

fn content_length(head: &[u8]) -> Option<u64> {
    header_text(head, "content-length")?.parse().ok()
}

/// Copy exactly `n` body bytes; false on EOF or a write error.
fn forward_body(r: &mut Conn, w: &mut Conn, n: u64) -> bool {
    let mut left = n;
    let mut buf = [0u8; 8192];
    while left > 0 {
        let want = left.min(buf.len() as u64) as usize;
        match r.read(&mut buf[..want]) {
            Ok(0) | Err(_) => return false,
            Ok(k) => {
                if w.write_all(&buf[..k]).is_err() {
                    return false;
                }
                left -= k as u64;
            }
        }
    }
    true
}

/// Only model API traffic: a plaintext request must be a model endpoint and a
/// TLS one must name the pinned host (its payload is opaque, so the host is the
/// strongest guarantee possible without terminating TLS).
fn allowed(head: &[u8], allow_host: Option<&str>) -> bool {
    if head.first() == Some(&0x16) {
        return matches!((tls_sni(head), allow_host), (Some(s), Some(h)) if s == h);
    }
    let text = String::from_utf8_lossy(head);
    let line = text.lines().next().unwrap_or("");
    let mut it = line.split_whitespace();
    let (Some(m), Some(path)) = (it.next(), it.next()) else { return false };
    let path = path.split('?').next().unwrap_or("");
    match m {
        "GET" | "HEAD" => {
            matches!(
                path,
                "/models"
                    | "/v1/models"
                    | "/health"
                    | "/props"
                    | "/api/tags"
                    | "/api/ps"
                    | "/api/show"
                    | "/slots"
                    | "/metrics"
            ) || path.starts_with("/v1/models/")
        }
        "POST" => [
            "/chat/completions",
            "/completions",
            "/embeddings",
            "/responses",
            "/messages",
            "/rerank",
            "/tokenize",
            "/detokenize",
        ]
        .iter()
        .any(|s| path.ends_with(s)),
        _ => false,
    }
}

/// The server name from a TLS ClientHello, if it is complete enough to parse.
fn tls_sni(b: &[u8]) -> Option<String> {
    if b.len() < 5 + 4 + 2 + 32 + 1 {
        return None;
    }
    let mut i = 5 + 4 + 2 + 32;
    let sid = *b.get(i)? as usize;
    i += 1 + sid;
    let cs = u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]) as usize;
    i += 2 + cs;
    let comp = *b.get(i)? as usize;
    i += 1 + comp;
    let ext_len = u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]) as usize;
    i += 2;
    let end = (i + ext_len).min(b.len());
    while i + 4 <= end {
        let ty = u16::from_be_bytes([b[i], b[i + 1]]);
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        i += 4;
        if ty == 0 && i + 5 <= b.len() {
            let name_type = b[i + 2];
            let n = u16::from_be_bytes([b[i + 3], b[i + 4]]) as usize;
            let start = i + 5;
            if name_type == 0 && start + n <= b.len() {
                return String::from_utf8(b[start..start + n].to_vec()).ok();
            }
        }
        i += len;
    }
    None
}

/// The agent's private HOME and opencode config, inside the run directory.
/// `.bench` is already excluded from staging and integrity, so this is runtime
/// state that can never look like agent work.
fn sandbox_setup(run_dir: &Path, model: &str, relay: Option<&NetRelay>) -> Result<PathBuf, String> {
    if which_path("bwrap").is_none() {
        return Err("bwrap (bubblewrap) is not installed".into());
    }
    let home = run_dir.join(".bench").join("agent-home");
    for d in [
        ".config/opencode",
        ".local/share/opencode",
        ".cache/opencode",
        ".local/state/opencode",
    ] {
        fs::create_dir_all(home.join(d)).map_err(|e| format!("cannot create the agent home: {e}"))?;
    }
    let cfg = isolated_config(model, relay);
    // The sandbox-side TLS terminator needs a leaf the agent's client trusts.
    if let Some(r) = relay
        && r.tls
    {
        tls_material(&run_dir.join(".bench"), &r.host)?;
    }
    let text = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
    fs::write(home.join(".config/opencode/opencode.json"), text + "\n")
        .map_err(|e| format!("cannot write the isolated opencode config: {e}"))?;
    for cand in [
        ".config/opencode/auth.json",
        ".local/share/opencode/auth.json",
    ] {
        let from = Path::new(&std::env::var("HOME").unwrap_or_default()).join(cand);
        let Ok(text) = fs::read_to_string(&from) else { continue };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
        let provider = model.split('/').next().unwrap_or(model);
        if let Some(entry) = v.get(provider) {
            let one = serde_json::json!({ provider: entry });
            let _ = fs::write(
                home.join(".config/opencode/auth.json"),
                serde_json::to_string(&one).unwrap_or_default(),
            );
        }
        break;
    }
    Ok(home)
}

/// The user's opencode config, parsed leniently (the first file that exists).
fn user_config() -> Option<serde_json::Value> {
    let home = std::env::var("HOME").ok()?;
    for cand in [
        ".config/opencode/opencode.json",
        ".config/opencode/opencode.jsonc",
        ".config/opencode/config.json",
    ] {
        let Ok(text) = fs::read_to_string(Path::new(&home).join(cand)) else { continue };
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&crate::project::strip_jsonc(&text)) {
            return Some(v);
        }
    }
    None
}

/// A minimal config: only the provider this run drives. No plugins, no MCP
/// servers, no skills, no commands and no global instructions.
fn isolated_config(model: &str, relay: Option<&NetRelay>) -> serde_json::Value {
    let provider = model.split('/').next().unwrap_or(model);
    let mut doc = serde_json::json!({
        "$schema": "https://opencode.ai/config.json",
        "permission": {"edit": "allow", "bash": "allow"},
    });
    if let Some(user) = user_config()
        && let Some(entry) = user["providers"]
            .as_object()
            .or_else(|| user["provider"].as_object())
            .and_then(|p| p.get(provider))
    {
        doc["providers"] = serde_json::json!({ provider: entry });
    }
    if let Some(r) = relay {
        // Point the provider at the relay: inside the sandbox there is no route
        // to the real endpoint, and the relay is the only way out. Both spellings
        // of the provider block are covered because configs use either.
        if !doc["providers"][provider].is_object() {
            doc["providers"][provider] = serde_json::json!({"options": {}});
        }
        let base = serde_json::json!(r.client_base());
        doc["providers"][provider]["options"]["baseURL"] = base.clone();
        doc["providers"][provider]["settings"]["baseURL"] = base;
    }
    doc
}

/// Environment variables a provider entry references as `{env:NAME}`; those
/// are the only ones passed into the sandbox besides the toolchain ones.
fn env_refs(cfg: &serde_json::Value) -> Vec<String> {
    let text = cfg.to_string();
    let mut out = Vec::new();
    let mut rest = text.as_str();
    while let Some(i) = rest.find("{env:") {
        let tail = &rest[i + 5..];
        let Some(end) = tail.find('}') else { break };
        let name = &tail[..end];
        if !name.is_empty() && !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
        rest = &tail[end..];
    }
    // Providers also list their key variables in an `env` array.
    for p in cfg["providers"]
        .as_object()
        .or_else(|| cfg["provider"].as_object())
        .into_iter()
        .flatten()
        .map(|(_, v)| v)
    {
        for name in p["env"].as_array().into_iter().flatten().filter_map(|v| v.as_str()) {
            if !out.iter().any(|n| n == name) {
                out.push(name.to_string());
            }
        }
    }
    out
}

/// `agent` wrapped in bubblewrap: a private /home, a read-only system and
/// toolchain, and the run directory as the only writable tree. The agent (and
/// every process it starts) cannot see the real home, the project checkout,
/// the reference solutions or another run's files.
fn sandbox_command(agent: &str, run_dir: &Path, home: &Path, relay: Option<&NetRelay>, model: &str) -> String {
    let real_home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
    // A private network namespace: loopback only, and the model is reached
    // through the relay socket that is bind-mounted from the runner.
    let mut agent = agent.to_string();
    if let Some(r) = relay {
        // The relay binary lives inside the run dir: binding it at its real path
        // would recreate the project's directory chain in the sandbox home.
        let relay_exe = run_dir.join(".bench").join("bench");
        if let Ok(me) = std::env::current_exe() {
            let _ = fs::copy(&me, &relay_exe);
        }
        let filter = format!(
            "{exe} relay --listen tcp:127.0.0.1:{FILTER_PORT} --connect unix:{sock} --model-api --allow-host {host}",
            exe = shq(&relay_exe.to_string_lossy()),
            sock = shq(&r.sock.to_string_lossy()),
            host = shq(&r.host),
        );
        if r.tls {
            let dir = run_dir.join(".bench");
            agent = format!(
                "socat OPENSSL-LISTEN:{PROXY_PORT},reuseaddr,fork,cert={leaf},key={key},verify=0 TCP:127.0.0.1:{FILTER_PORT} & tls=$!; \
                 {filter} & relay=$!; trap 'kill $tls $relay 2>/dev/null' EXIT; {agent}",
                leaf = shq(&dir.join("sandbox-leaf.pem").to_string_lossy()),
                key = shq(&dir.join("sandbox-leaf.key").to_string_lossy()),
            );
        } else {
            agent = format!(
                "{exe} relay --listen tcp:127.0.0.1:{PROXY_PORT} --connect unix:{sock} --model-api --allow-host {host} & relay=$!; \
                 trap 'kill $relay 2>/dev/null' EXIT; {agent}",
                exe = shq(&relay_exe.to_string_lossy()),
                sock = shq(&r.sock.to_string_lossy()),
                host = shq(&r.host),
            );
        }
    }
    // Inside the private namespace the provider's host name has to resolve to
    // loopback, or a TLS client would never find its relay.
    let hosts_text = {
        let mut t = String::from("127.0.0.1 localhost\n::1 localhost\n");
        if let Some(r) = relay {
            t.push_str(&format!("127.0.0.1 {}\n", r.host));
        }
        t
    };
    let mut a: Vec<String> = vec![
        "bwrap".into(),
        "--die-with-parent".into(),
        "--new-session".into(),
        "--clearenv".into(),
        "--unshare-net".into(),
        "--unshare-pid".into(),
        "--unshare-uts".into(),
        "--unshare-ipc".into(),
    ];
    // /usr is the toolchain and the binaries. /etc is rebuilt minimal, so the
    // host's users, OS identity and config are not readable from the sandbox.
    if Path::new("/usr").exists() {
        a.extend(["--ro-bind".into(), "/usr".into(), "/usr".into()]);
    }
    let etc = run_dir.join(".bench").join("etc");
    let _ = fs::create_dir_all(&etc);
    let _ = fs::write(etc.join("passwd"), "breadway:x:1000:1000::/home/breadway:/bin/sh\nroot:x:0:0::/root:/bin/sh\n");
    let _ = fs::write(etc.join("group"), "breadway:x:1000:\nnogroup:x:65534:\nroot:x:0:\n");
    let _ = fs::write(etc.join("hosts"), hosts_text);
    let _ = fs::write(etc.join("nsswitch.conf"), "passwd: files\ngroup: files\nhosts: files\n");
    let _ = fs::write(etc.join("resolv.conf"), "");
    // Mount points for the host files bound in below: a read-only /etc cannot
    // have them created at mount time.
    let _ = fs::create_dir_all(etc.join("ssl"));
    let _ = fs::write(etc.join("ld.so.cache"), "");
    let _ = fs::write(etc.join("localtime"), "");
    a.extend(["--ro-bind".into(), etc.to_string_lossy().into_owned(), "/etc".into()]);
    for p in ["/etc/ssl", "/etc/ld.so.cache", "/etc/localtime"] {
        let path = Path::new(p);
        if path.exists()
            && let Some(name) = path.file_name()
        {
            a.extend([
                "--ro-bind".into(),
                p.into(),
                format!("/etc/{}", name.to_string_lossy()),
            ]);
        }
    }
    for p in ["/bin", "/lib", "/lib64", "/lib32", "/sbin"] {
        let path = Path::new(p);
        if let Ok(target) = fs::read_link(path) {
            a.extend(["--symlink".into(), target.to_string_lossy().into_owned(), p.into()]);
        } else if path.exists() {
            a.extend(["--ro-bind".into(), p.into(), p.into()]);
        }
    }
    a.extend(["--dev".into(), "/dev".into(), "--proc".into(), "/proc".into()]);
    // Host-wide /proc files are not namespaced; mask them with an empty file.
    let empty = run_dir.join(".bench").join("empty");
    let _ = fs::write(&empty, "");
    for f in ["cpuinfo", "meminfo", "partitions", "modules", "loadavg", "uptime", "version", "kallsyms"] {
        if Path::new(&format!("/proc/{f}")).exists() {
            a.extend([
                "--ro-bind".into(),
                empty.to_string_lossy().into_owned(),
                format!("/proc/{f}"),
            ]);
        }
    }
    a.extend(["--tmpfs".into(), "/tmp".into()]);
    // Hide the real home, then expose only what the build and the harness need.
    a.extend(["--tmpfs".into(), "/home".into(), "--dir".into(), real_home.clone()]);
    for sub in [".cargo", ".rustup", ".opencode"] {
        let src = Path::new(&real_home).join(sub);
        if src.exists() {
            let dst = src.to_string_lossy().into_owned();
            a.extend(["--ro-bind".into(), dst.clone(), dst]);
        }
    }
    // The private home is a scratch tmpfs: nothing may be written there either.
    let rd = run_dir.to_string_lossy().into_owned();
    // The run directory is bound before /home is remounted read-only: the
    // mount point may be under the hidden home, and bwrap creates its parents
    // in the writable tmpfs. A nested bind is not affected by the remount.
    a.extend(["--bind".into(), rd.clone(), rd.clone()]);
    a.extend(["--remount-ro".into(), "/home".into()]);
    let path = format!("{real_home}/.cargo/bin:{real_home}/.opencode/bin:/usr/local/bin:/usr/bin:/bin");
    let env = [
        ("HOME", home.to_string_lossy().into_owned()),
        ("RUSTUP_HOME", format!("{real_home}/.rustup")),
        ("CARGO_HOME", format!("{real_home}/.cargo")),
        ("PATH", path),
        ("TERM", "xterm".into()),
        ("TMPDIR", "/tmp".into()),
        ("CARGO_NET_OFFLINE", "true".into()),
    ];
    for (k, v) in env {
        a.extend(["--setenv".into(), k.into(), v]);
    }
    if let Some(r) = relay
        && r.tls
    {
        // The client has to trust the sandbox CA for the terminated connection.
        let bundle = run_dir
            .join(".bench")
            .join("sandbox-ca-bundle.pem")
            .to_string_lossy()
            .into_owned();
        a.extend(["--setenv".into(), "SSL_CERT_FILE".into(), bundle.clone()]);
        a.extend(["--setenv".into(), "NODE_EXTRA_CA_CERTS".into(), bundle.clone()]);
        let system = "/etc/ssl/certs/ca-certificates.crt";
        if Path::new(system).exists() {
            a.extend(["--ro-bind".into(), bundle, system.into()]);
        }
    }
    for name in env_refs(&isolated_config(model, relay)) {
        if let Ok(v) = std::env::var(&name) {
            a.extend(["--setenv".into(), name, v]);
        }
    }
    a.extend(["--chdir".into(), rd, "--".into(), "/bin/sh".into(), "-c".into(), agent.into()]);
    // bwrap itself must not carry the runner's environment: /proc/1/environ
    // would otherwise expose it. The child gets only the --setenv values.
    let cmd = a.iter().map(|s| shq(s)).collect::<Vec<_>>().join(" ");
    format!("env -i PATH=/usr/bin:/bin {cmd}")
}

/// CPU time (user + system, in clock ticks) for `root` and all its descendants,
/// so a quiet agent running a long tool is not mistaken for a stalled one.
fn tree_cpu(root: u32) -> u64 {
    let Ok(rd) = fs::read_dir("/proc") else { return 0 };
    let mut procs: Vec<(u32, u32, u64)> = Vec::new();
    for e in rd.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        let Ok(s) = fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
        let Some(close) = s.rfind(')') else { continue };
        let rest: Vec<&str> = s[close + 1..].split_whitespace().collect();
        let ppid = rest.get(1).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
        let utime = rest.get(11).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let stime = rest.get(12).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        procs.push((pid, ppid, utime + stime));
    }
    let mut total = 0u64;
    let mut frontier = vec![root];
    let mut seen = std::collections::BTreeSet::new();
    while let Some(p) = frontier.pop() {
        if !seen.insert(p) {
            continue;
        }
        if let Some((_, _, cpu)) = procs.iter().find(|(pid, _, _)| *pid == p) {
            total += cpu;
        }
        for (pid, ppid, _) in &procs {
            if *ppid == p {
                frontier.push(*pid);
            }
        }
    }
    total
}

/// A short identity for the thing that produced a run: a model update, an
/// agent upgrade, a different backend or different run settings must not be
/// averaged together.
fn fingerprint(
    model: &str,
    backend: &str,
    agent: &str,
    server: &str,
    md: &str,
    sandbox: bool,
    timeout: u64,
    stall: u64,
    agent_cmd: Option<&str>,
) -> String {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let key = format!(
        "{model}|{backend}|{agent}|{server}|{md}|{sandbox}|{timeout}|{stall}|{}",
        agent_cmd.unwrap_or("")
    );
    for b in key.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    format!("{h:016x}")
}

fn agent_version() -> String {
    Command::new("opencode")
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "unknown".into())
}

/// A host-side write into a directory the agent can write too: the content
/// goes to a fresh temporary file (create_new never follows a planted symlink)
/// and is renamed over the target, which replaces a symlink instead of
/// following it.
pub(crate) fn safe_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    for n in 0..100 {
        let tmp = dir.join(format!(".{name}.{}.{n}.tmp", std::process::id()));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(mut f) => {
                f.write_all(bytes)?;
                drop(f);
                return std::fs::rename(&tmp, path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("could not create a safe temporary file"))
}

/// `'` quoting, so a path or model with spaces or quotes survives `sh -c`.
fn shq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn sanitise(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect()
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn iso8601(epoch: u64) -> String {
    // No calendar maths worth pulling in: coreutils' date does it exactly.
    Command::new("date")
        .args(["-u", "-d", &format!("@{epoch}"), "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("@{epoch}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_counters_path_takes_every_shape_of_server_url() {
        for (url, want) in [
            ("http://127.0.0.1:8080", "/metrics"),
            ("http://127.0.0.1:8080/", "/metrics"),
            // What an agent's own config calls the server.
            ("http://127.0.0.1:8080/v1", "/metrics"),
            ("http://127.0.0.1:8080/metrics", "/metrics"),
            ("http://127.0.0.1:8080/proxy/metrics", "/proxy/metrics"),
            ("http://127.0.0.1:8080/metrics?model=x", "/metrics?model=x"),
        ] {
            let (host, port, path) = parse_http(url).unwrap_or_else(|| panic!("{url}"));
            assert_eq!((host.as_str(), port, path.as_str()), ("127.0.0.1", 8080, want), "{url}");
        }
        // Anything that is not a plain http:// URL is not sampled.
        assert!(parse_http("https://api.example.com").is_none());
        assert!(parse_http("127.0.0.1:8080").is_none());
        assert!(parse_http("http://").is_none());
    }

    #[test]
    fn a_sampler_tells_a_router_which_model_to_report_on() {
        let s = Sampler::new("http://127.0.0.1:8080/v1", "swift-1.5-27b").expect("http is sampled");
        assert_eq!(s.path, "/metrics?model=swift-1.5-27b");
        // An explicit query is the caller's business, not ours to rewrite.
        let s = Sampler::new("http://127.0.0.1:8080/metrics?model=a%2Fb", "x").expect("http is sampled");
        assert_eq!(s.path, "/metrics?model=a%2Fb");
        assert!(Sampler::new("https://api.example.com/v1", "m").is_none());
        assert_eq!(server_model("llamacpp/swift-1.5-27b"), "swift-1.5-27b");
        assert_eq!(server_model("qwen3-8b"), "qwen3-8b");
        assert_eq!(url_encode("a/b c"), "a%2Fb%20c");
    }

    #[test]
    fn chunked_slots_json_is_reassembled_before_parsing() {
        let raw = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
                   5\r\n[{\"a\"\r\n7\r\n:true}]\r\n0\r\n\r\n";
        assert_eq!(http_body(raw), "[{\"a\":true}]");
    }

    #[test]
    fn a_slot_with_decoded_tokens_is_a_decode_and_a_zero_is_a_prefill() {
        let decoding = live_from(7, true, 32000, 2000, 400, Some((2.0, 2000, 200)));
        assert_eq!(decoding.phase, "decoding");
        assert!((decoding.rate - 100.0).abs() < 0.01, "{}", decoding.rate);
        let prefilling = live_from(8, true, 4000, 2000, 0, Some((1.0, 1000, 0)));
        assert_eq!(prefilling.phase, "prefilling");
        assert!((prefilling.rate - 1000.0).abs() < 0.01, "{}", prefilling.rate);
        let idle = live_from(8, false, 4000, 4000, 80, None);
        assert_eq!(idle.phase, "idle");
        assert_eq!(idle.rate, 0.0);
    }

    #[test]
    fn llama_cpp_counters_become_both_live_speeds_and_the_averages() {
        let body = "# HELP llamacpp:prompt_tokens_total Number of prompt tokens processed\n\
                    # TYPE llamacpp:prompt_tokens_total counter\n\
                    llamacpp:prompt_tokens_total 18432\n\
                    llamacpp:prompt_tokens_cached_total 4096\n\
                    llamacpp:prompt_seconds_total 96.5\n\
                    llamacpp:tokens_predicted_total 12845\n\
                    llamacpp:tokens_predicted_seconds_total 479.3\n\
                    llamacpp:prompt_tokens_seconds 191.0\n\
                    llamacpp:predicted_tokens_seconds 27.4\n\
                    llamacpp:requests_processing 1\n";
        let c = read_metrics(body);
        assert!(c.seen);
        // The cached count is part of the prompt total, not a second one.
        assert_eq!((c.prompt, c.made), (18432, 12845));
        assert_eq!((c.prefill, c.decode), (191.0, 27.4));
        assert_eq!((c.prompt_s, c.gen_s), (96.5, 479.3));
        assert!(c.busy);
        // An idle router's error page is not a counters document.
        assert!(!read_metrics("{\"error\":{\"code\":400}}").seen);
    }

    #[test]
    fn a_sampler_reads_the_two_rates_out_of_a_live_endpoint() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
        let port = listener.local_addr().unwrap().port();
        let body = "llamacpp:prompt_tokens_total 18432\nllamacpp:prompt_seconds_total 96.5\n\
                    llamacpp:tokens_predicted_total 12845\nllamacpp:tokens_predicted_seconds_total 479.3\n\
                    llamacpp:prompt_tokens_seconds 191.0\nllamacpp:predicted_tokens_seconds 27.4\n\
                    llamacpp:requests_processing 1\n";
        let served = body.to_string();
        std::thread::spawn(move || {
            while let Ok((mut s, _)) = listener.accept() {
                // Read the request out completely: closing a socket that still
                // has unread data resets the connection, and the kernel may
                // then throw away the response the client is waiting for.
                let mut req = Vec::new();
                let mut buf = [0u8; 512];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => req.extend_from_slice(&buf[..n]),
                    }
                }
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{served}", served.len());
                let _ = s.shutdown(std::net::Shutdown::Write);
            }
        });
        let mut sampler = Sampler::new(&format!("http://127.0.0.1:{port}"), "swift-1.5-27b").expect("http is sampled");
        assert_eq!(sampler.path, "/metrics?model=swift-1.5-27b");
        let s = sampler.sample().expect("the endpoint answers");
        assert_eq!((s.prompt, s.made), (18432, 12845));
        assert_eq!((s.decode, s.prefill), (27.4, 191.0));
        assert!((s.avg - 26.80).abs() < 0.01, "decode average was {}", s.avg);
        assert!((s.pre_avg - 191.0).abs() < 0.05, "prefill average was {}", s.pre_avg);
        assert!(s.busy);
        // A second reading keeps the prefill the server stopped reporting, and
        // remembers the best decode speed of the run.
        let s = sampler.sample().expect("the endpoint answers again");
        assert_eq!(s.prefill, 191.0);
        assert_eq!(s.peak, 27.4);
    }

    #[test]
    fn the_report_line_names_both_average_speeds() {
        let s = Speed { prompt: 18432, made: 12845, avg: 26.8, pre_avg: 191.0, ..Default::default() };
        assert_eq!(
            speed_line(Some("http://127.0.0.1:8080/metrics"), Some(&s), 900),
            "18432 prompt, 12845 generated (decode avg 26.8 tok/s, prefill avg 191.0 tok/s over 900s)"
        );
        assert_eq!(speed_line(None, None, 0), "not sampled");
        assert_eq!(
            speed_line(Some("http://127.0.0.1:8080"), None, 0),
            "unavailable (no counters at http://127.0.0.1:8080)"
        );
    }
}

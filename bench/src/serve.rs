//! `bench serve`: the run, in a browser.
//!
//! A structured view of the run over HTTP on loopback: live state, per-task
//! progress, the score, the pass history and the agent transcript, refreshed
//! in place. It only reads the files a run already writes, so it cannot
//! disturb the run.
//!
//! ```text
//! bench serve ~/Projects/machine-learning/results/breadbench/<run> --port 0
//! ```
//!
//! `--port 0` (the default) lets the kernel pick a free port and prints the
//! URL; that is deliberate, because a fixed port is a number to maintain.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::watch;

pub struct Opts {
    /// A run directory, or the run root with `--all`.
    pub target: Option<PathBuf>,
    pub run_root: Option<PathBuf>,
    pub all: bool,
    pub port: u16,
    pub tail: usize,
}

pub fn run(o: &Opts) -> i32 {
    let target = match &o.target {
        Some(p) => p.clone(),
        None if o.all => o.run_root.clone().unwrap_or_default(),
        None => {
            eprintln!("serve: give a run directory, or --all with --run-root");
            return 2;
        }
    };
    if !target.is_dir() {
        eprintln!("serve: no such directory: {}", target.display());
        return 2;
    }
    let all = o.all || !target.join("tasks").is_dir();
    let tail = o.tail;
    let listener = match TcpListener::bind(("127.0.0.1", o.port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("serve: cannot bind 127.0.0.1:{}: {e}", o.port);
            return 2;
        }
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(o.port);
    println!("serving {} at http://127.0.0.1:{port}/", target.display());
    println!("(loopback only; Ctrl-C to stop)");
    for stream in listener.incoming().flatten() {
        let target = target.clone();
        std::thread::spawn(move || {
            let _ = handle(stream, &target, all, tail);
        });
    }
    0
}

fn handle(mut s: TcpStream, target: &Path, all: bool, tail: usize) -> std::io::Result<()> {
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 16 * 1024 {
        match s.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => head.extend_from_slice(&buf[..n]),
        }
    }
    let text = String::from_utf8_lossy(&head);
    let path = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .unwrap_or("/")
        .to_string();
    let (code, ctype, body) = route(&path, target, all, tail);
    let resp = format!(
        "HTTP/1.1 {code} {}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        if code == 200 { "OK" } else { "Not Found" },
        body.len()
    );
    s.write_all(resp.as_bytes())?;
    s.write_all(body.as_bytes())?;
    s.flush()
}

fn route(path: &str, target: &Path, all: bool, tail: usize) -> (u16, &'static str, String) {
    let path = path.split('?').next().unwrap_or("/");
    match path {
        "/" => (200, "text/html; charset=utf-8", page(target, all)),
        "/state.json" => (200, "application/json", state_json(target, all, tail)),
        "/log" | "/agent.log" => {
            if all {
                return (
                    404,
                    "text/plain",
                    "the whole run root has no single transcript; pick a run directory".into(),
                );
            }
            let log = target.join("agent.log");
            if log.is_file() {
                (
                    200,
                    "text/plain; charset=utf-8",
                    watch::tail(&log, 2000).join("\n"),
                )
            } else {
                (404, "text/plain", "no agent.log yet".into())
            }
        }
        "/result.json" => file(target.join("result.json"), "application/json"),
        "/passes" => file(
            target.join(".bench").join("passes.jsonl"),
            "application/x-ndjson",
        ),
        "/steps" => file(
            target.join(".bench").join("steps.jsonl"),
            "application/x-ndjson",
        ),
        _ => (404, "text/plain", format!("no such page: {path}")),
    }
}

fn file(p: PathBuf, ctype: &'static str) -> (u16, &'static str, String) {
    match std::fs::read_to_string(&p) {
        Ok(t) => (200, ctype, t),
        Err(_) => (
            404,
            "text/plain",
            format!("{} does not exist yet", p.display()),
        ),
    }
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn str_array(items: &[String]) -> String {
    let parts: Vec<String> = items
        .iter()
        .map(|s| format!("\"{}\"", json_escape(s)))
        .collect();
    format!("[{}]", parts.join(","))
}

fn pass_history(path: &Path) -> Vec<Value> {    let Ok(text) = std::fs::read_to_string(path) else {
        return vec![];
    };
    let mut v: Vec<Value> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    if v.len() > 200 {
        v.drain(..v.len() - 200);
    }
    v
}

fn opt_num(v: Option<u64>) -> String {
    v.map(|n| n.to_string()).unwrap_or_else(|| "null".into())
}

/// One agent step: a model message or a tool call with its output.
struct Step {
    kind: &'static str,
    tool: String,
    input: String,
    output: Vec<String>,
}

/// The opencode transcript is line-oriented: `> ` starts a model turn, `$ `
/// a shell call, `← ` a file operation, and the plain lines between markers
/// are their output. Classifying it turns a wall of text into steps.
fn classify(lines: &[String]) -> Vec<Step> {
    let mut steps: Vec<Step> = Vec::new();
    for raw in lines {
        let line = watch::strip_ansi(raw);
        let line = line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix("> ") {
            steps.push(Step { kind: "model", tool: String::new(), input: rest.to_string(), output: vec![] });
        } else if let Some(rest) = line.strip_prefix("$ ") {
            steps.push(Step { kind: "tool", tool: "bash".into(), input: rest.to_string(), output: vec![] });
        } else if let Some(rest) = line.strip_prefix("← ") {
            steps.push(Step { kind: "tool", tool: "file".into(), input: rest.to_string(), output: vec![] });
        } else if let Some(last) = steps.last_mut() {
            last.output.push(line.to_string());
        } else if !line.trim().is_empty() {
            steps.push(Step { kind: "system", tool: String::new(), input: line.to_string(), output: vec![] });
        }
    }
    steps
}

fn steps_json(steps: &[Step]) -> String {
    steps
        .iter()
        .map(|s| {
            format!(
                "{{\"kind\":\"{}\",\"tool\":\"{}\",\"input\":\"{}\",\"output\":\"{}\",\"lines\":{}}}",
                s.kind,
                json_escape(&s.tool),
                json_escape(&s.input),
                json_escape(&s.output.join("\n")),
                s.output.len()
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// The steps from opencode's own JSONL (`text`, `tool_use`, `step_finish`),
/// when the runner kept it. This is the authoritative turn structure; the
/// transcript classifier is only the fallback for older runs.
fn structured_steps(target: &Path) -> Option<Vec<Step>> {
    let text = std::fs::read_to_string(target.join(".bench").join("steps.jsonl")).ok()?;
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(400);
    let mut steps = Vec::new();
    for line in &lines[start..] {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let part = &v["part"];
        match v["type"].as_str().unwrap_or("") {
            "text" => {
                let t = part["text"].as_str().unwrap_or("");
                if !t.trim().is_empty() {
                    steps.push(Step {
                        kind: "model",
                        tool: String::new(),
                        input: t.to_string(),
                        output: vec![],
                    });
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
                let output: Vec<String> = st["output"]
                    .as_str()
                    .unwrap_or("")
                    .lines()
                    .map(str::to_string)
                    .collect();
                steps.push(Step { kind: "tool", tool: tool.to_string(), input, output });
            }
            "step_finish" => {
                let t = &part["tokens"];
                steps.push(Step {
                    kind: "system",
                    tool: String::new(),
                    input: format!(
                        "step {} · {} in / {} out tokens",
                        part["reason"].as_str().unwrap_or("?"),
                        t["input"].as_u64().unwrap_or(0),
                        t["output"].as_u64().unwrap_or(0)
                    ),
                    output: vec![],
                });
            }
            _ => {}
        }
    }
    Some(steps)
}

/// The dashboard's data: run state, per-task progress, score and history.
fn state_json(target: &Path, all: bool, tail: usize) -> String {
    let state = watch::kv(&target.join(".run_state"));
    let kv: String = state
        .iter()
        .map(|(k, v)| format!("\"{}\":\"{}\"", json_escape(k), json_escape(v)))
        .collect::<Vec<_>>()
        .join(",");
    if all {
        let (lines, done, live) = watch::dashboard(target, None);
        return format!(
            "{{\"kind\":\"root\",\"target\":\"{}\",\"done\":{done},\"live\":{live},\"state\":{{{kv}}},\"tasks\":[],\"passes\":[],\"log\":[],\"lines\":{}}}",
            json_escape(&target.to_string_lossy()),
            str_array(&lines)
        );
    }
    let result = watch::json(&target.join("result.json"));
    let passes = pass_history(&target.join(".bench").join("passes.jsonl"));
    let last = passes.last();
    let specs = bench_core::discover(target);
    let mut tasks: Vec<String> = Vec::new();
    for s in &specs {
        let (mut vpass, mut hpass) = (None::<u64>, None::<u64>);
        let (mut vbudget, mut hbudget) = (s.budget as u64, s.hidden_budget as u64);
        let mut status = String::new();
        let mut solved = false;
        if let Some(l) = last
            && let Some(n) = l["per_task"].get(&s.name).and_then(Value::as_u64)
        {
            vpass = Some(n);
        }
        if let Some(r) = &result
            && let Some(t) = r["tasks"]
                .as_array()
                .and_then(|a| a.iter().find(|t| t["task"].as_str() == Some(&s.name)))
        {
            vpass = t["visible"]["pass"].as_u64().or(vpass);
            vbudget = t["visible"]["budget"]
                .as_u64()
                .filter(|b| *b > 0)
                .unwrap_or(vbudget);
            hpass = t["hidden"]["pass"].as_u64();
            hbudget = t["hidden"]["budget"].as_u64().unwrap_or(0);
            solved = t["solved"] == true;
            let vst = t["visible"]["status"].as_str().unwrap_or("?");
            let hst = t["hidden"]["status"].as_str().unwrap_or("?");
            status = if solved {
                "solved".to_string()
            } else if vst == "OK" && hst != "OK" {
                format!("hidden {}", hst.to_ascii_lowercase())
            } else {
                vst.to_ascii_lowercase()
            };
        }
        if status.is_empty() {
            status = match (vpass, vbudget) {
                (Some(p), b) if b > 0 && p >= b => "ok".into(),
                (Some(0), _) => "fail".into(),
                (Some(_), _) => "partial".into(),
                _ => "pending".into(),
            };
        }
        tasks.push(format!(
            "{{\"name\":\"{}\",\"visible\":{{\"pass\":{},\"budget\":{}}},\"hidden\":{{\"pass\":{},\"budget\":{}}},\"status\":\"{}\",\"solved\":{}}}",
            json_escape(&s.name),
            opt_num(vpass),
            vbudget,
            opt_num(hpass),
            hbudget,
            json_escape(&status),
            solved
        ));
    }
    let score = result
        .as_ref()
        .map(|r| {
            let h = &r["headline"];
            format!(
                "{{\"score\":{},\"solved\":{},\"tasks\":{},\"visible\":{},\"hidden\":{},\"gap\":{}}}",
                h["score"].as_f64().unwrap_or(0.0),
                h["solved"].as_u64().unwrap_or(0),
                h["tasks"].as_u64().unwrap_or(0),
                h["visible_score"].as_f64().unwrap_or(0.0),
                h["hidden_score"].as_f64().unwrap_or(0.0),
                h["gap"].as_f64().unwrap_or(0.0)
            )
        })
        .unwrap_or_else(|| "null".into());
    let passes_json: Vec<String> = passes
        .iter()
        .map(|p| {
            format!(
                "{{\"t\":{},\"pass\":{},\"of\":{},\"score\":{},\"solved\":{},\"tasks\":{}}}",
                p["t"].as_u64().unwrap_or(0),
                p["pass"].as_u64().unwrap_or(0),
                p["of"].as_u64().unwrap_or(0),
                p["score"].as_f64().unwrap_or(0.0),
                p["solved"].as_u64().unwrap_or(0),
                p["tasks"].as_u64().unwrap_or(0)
            )
        })
        .collect();
    let (lines, done, live) = watch::snapshot(target, tail, None, 0, 0);
    let log = watch::tail(&target.join("agent.log"), tail);
    let steps = match structured_steps(target) {
        Some(s) => steps_json(&s),
        None => steps_json(&classify(&log)),
    };
    format!(
        "{{\"kind\":\"run\",\"run\":\"{}\",\"target\":\"{}\",\"done\":{done},\"live\":{live},\"state\":{{{kv}}},\"score\":{score},\"tasks\":[{}],\"passes\":[{}],\"steps\":[{steps}],\"log\":{},\"lines\":{}}}",
        json_escape(&watch::name_of(target)),
        json_escape(&target.to_string_lossy()),
        tasks.join(","),
        passes_json.join(","),
        str_array(&log),
        str_array(&lines)
    )
}

const PAGE: &str = r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>__TITLE__</title>
<style>
:root {
  color-scheme: dark;
  --bg: #0b0e12; --panel: #12161c; --panel2: #0f1318; --line: #1f2630;
  --fg: #e6eaf0; --dim: #8b96a5; --faint: #5b6675;
  --good: #4ade80; --bad: #f87171; --warn: #fbbf24; --info: #6ea8fe; --queued: #c084fc;
}
* { box-sizing: border-box; }
html, body { height: 100%; }
body {
  margin: 0; background: var(--bg); color: var(--fg);
  font: 14px/1.5 ui-sans-serif, system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
}
code, pre, .mono { font-family: ui-monospace, "JetBrains Mono", "SF Mono", Menlo, Consolas, monospace; }
header {
  display: flex; align-items: center; gap: 20px; flex-wrap: wrap;
  padding: 16px 24px; border-bottom: 1px solid var(--line); background: var(--panel2);
}
.brand { font-weight: 700; letter-spacing: .2px; font-size: 16px; }
.brand .sub { color: var(--faint); font-weight: 500; margin-left: 8px; font-size: 12px; text-transform: uppercase; letter-spacing: .12em; }
.chips { display: flex; gap: 10px; flex-wrap: wrap; align-items: center; }
.chip {
  display: inline-flex; align-items: center; gap: 7px;
  padding: 5px 11px; border: 1px solid var(--line); border-radius: 999px;
  background: var(--panel); color: var(--dim); font-size: 12.5px; white-space: nowrap;
}
.chip b { color: var(--fg); font-weight: 600; }
.dot { width: 8px; height: 8px; border-radius: 50%; background: var(--faint); }
.dot.live { background: var(--good); box-shadow: 0 0 8px color-mix(in srgb, var(--good) 60%, transparent); }
.dot.done { background: var(--info); }
.dot.bad { background: var(--bad); }
.score { margin-left: auto; display: flex; align-items: baseline; gap: 10px; }
.score .num { font-size: 30px; font-weight: 750; letter-spacing: -.5px; }
.score .of { color: var(--faint); font-size: 12.5px; }
main {
  display: grid; grid-template-columns: minmax(0, 3fr) minmax(0, 2fr);
  gap: 18px; padding: 18px 24px; height: calc(100vh - 70px);
}
.panel {
  background: var(--panel); border: 1px solid var(--line); border-radius: 12px;
  min-height: 0; display: flex; flex-direction: column; overflow: hidden;
}
.panel h2 {
  margin: 0; padding: 12px 16px; font-size: 11px; font-weight: 650; letter-spacing: .14em;
  text-transform: uppercase; color: var(--faint); border-bottom: 1px solid var(--line);
  display: flex; gap: 10px; align-items: baseline;
}
.panel h2 .meta { margin-left: auto; text-transform: none; letter-spacing: 0; font-weight: 500; color: var(--faint); }
.tasks { padding: 6px 10px; overflow: auto; }
.task {
  display: grid; grid-template-columns: 168px minmax(120px, 1fr) minmax(120px, 1fr) 96px;
  gap: 12px; align-items: center; padding: 7px 6px; border-radius: 8px;
}
.task + .task { border-top: 1px solid color-mix(in srgb, var(--line) 55%, transparent); }
.task:hover { background: var(--panel2); }
.task .name { font-family: ui-monospace, Menlo, monospace; font-size: 12.5px; color: var(--fg); overflow: hidden; text-overflow: ellipsis; }
.task .st { font-size: 11.5px; color: var(--dim); text-align: right; text-transform: lowercase; }
.bar { display: flex; align-items: center; gap: 8px; }
.bar .track { flex: 1; height: 7px; background: #1a212b; border-radius: 999px; overflow: hidden; }
.bar .fill { height: 100%; width: 0; border-radius: 999px; background: var(--info); transition: width .4s ease; }
.bar .fill.good { background: var(--good); }
.bar .fill.bad { background: var(--bad); }
.bar .fill.warn { background: var(--warn); }
.bar .fill.dim { background: #3a4553; }
.bar .label { font-family: ui-monospace, Menlo, monospace; font-size: 11px; color: var(--faint); min-width: 64px; text-align: right; }
.st.good, .task.solved .st { color: var(--good); }
.st.bad { color: var(--bad); }
.st.warn { color: var(--warn); }
.history { padding: 10px 16px; border-top: 1px solid var(--line); }
.history h3 { margin: 0 0 8px; font-size: 10.5px; letter-spacing: .14em; text-transform: uppercase; color: var(--faint); font-weight: 650; }
.spark { display: flex; align-items: flex-end; gap: 2px; height: 44px; }
.spark .col { flex: 1; min-width: 2px; background: color-mix(in srgb, var(--info) 55%, transparent); border-radius: 2px 2px 0 0; }
.spark .col.last { background: var(--info); }
.steps { overflow: auto; padding: 10px 14px; flex: 1; min-height: 0; }
.step { border: 1px solid var(--line); border-radius: 9px; margin-bottom: 8px; background: var(--panel2); overflow: hidden; }
.step .head { display: flex; gap: 9px; align-items: baseline; padding: 7px 11px; font-size: 12px; }
.step .head .tool { font-size: 10px; letter-spacing: .1em; text-transform: uppercase; color: var(--info); flex: none; }
.step .head .cmd { font-family: ui-monospace, Menlo, monospace; color: var(--fg); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.step pre { margin: 0; padding: 9px 11px; font-size: 11.5px; line-height: 1.5; color: #a7b1bf; white-space: pre-wrap; word-break: break-word; max-height: 280px; overflow: auto; }
.step.model { border-left: 3px solid var(--queued); }
.step.model .head { color: var(--queued); font-size: 10px; letter-spacing: .1em; text-transform: uppercase; padding-bottom: 0; }
.step.model pre.text { color: var(--fg); }
.step.system pre { color: var(--faint); }
.step details summary { cursor: pointer; padding: 7px 11px; color: var(--faint); font-size: 11.5px; }
.step details[open] summary { border-bottom: 1px solid var(--line); }
.log { min-height: 0; }
.log pre {
  margin: 0; padding: 14px 16px; overflow: auto; flex: 1; font-size: 12px; line-height: 1.55;
  color: #a7b1bf; white-space: pre-wrap; word-break: break-word;
}
.log pre::-webkit-scrollbar, .tasks::-webkit-scrollbar { width: 10px; }
.log pre::-webkit-scrollbar-thumb, .tasks::-webkit-scrollbar-thumb { background: #232c38; border-radius: 999px; }
details { padding: 0 16px 12px; color: var(--faint); font-size: 12px; }
details pre { max-height: 220px; overflow: auto; color: #8b96a5; }
footer { padding: 0 24px 14px; color: var(--faint); font-size: 11.5px; }
@media (max-width: 980px) {
  main { grid-template-columns: 1fr; height: auto; }
  .log pre { max-height: 320px; }
  .task { grid-template-columns: 132px 1fr 1fr 76px; }
}
</style></head>
<body>
<header>
  <div class="brand">BreadBench<span class="sub">live run</span></div>
  <div class="chips" id="chips"></div>
  <div class="score"><span class="num" id="score">-</span><span class="of" id="scoreOf"></span></div>
</header>
<main>
  <section class="panel">
    <h2>Tasks <span class="meta" id="taskmeta"></span></h2>
    <div class="tasks" id="tasks"></div>
    <div class="history"><h3>Score history</h3><div class="spark" id="spark"></div></div>
  </section>
  <section class="panel log">
    <h2>Agent steps <span class="meta" id="logmeta"></span></h2>
    <div class="steps" id="steps"></div>
    <details><summary>raw transcript</summary><pre id="log"></pre></details>
    <details><summary>raw snapshot</summary><pre id="raw"></pre></details>
  </section>
</main>
<footer id="foot"></footer>
<script>
const $ = id => document.getElementById(id);
const el = (tag, cls, text) => { const e = document.createElement(tag); if (cls) e.className = cls; if (text !== undefined) e.textContent = text; return e; };
const KIND = s => {
  s = (s || '').toLowerCase();
  if (s === 'solved' || s === 'ok') return 'good';
  if (s.startsWith('hidden')) return 'warn';
  if (s === 'partial') return 'warn';
  if (s === 'pending' || s === '-') return 'dim';
  return 'bad';
};
function chip(label, value, cls) {
  const c = el('span', 'chip');
  if (cls) { const d = el('span', 'dot ' + cls); c.appendChild(d); }
  if (label) c.appendChild(el('span', '', label));
  if (value !== undefined && value !== null && value !== '') c.appendChild(el('b', '', String(value)));
  return c;
}
function stepCard(s) {
  if (s.kind === 'model') {
    const b = el('div', 'step model');
    b.appendChild(el('div', 'head', 'model'));
    b.appendChild(el('pre', 'text', s.input + (s.output ? '\n' + s.output : '')));
    return b;
  }
  if (s.kind === 'system') {
    const b = el('div', 'step system');
    b.appendChild(el('pre', 'text', s.input));
    return b;
  }
  const b = el('div', 'step tool');
  const head = el('div', 'head');
  head.appendChild(el('span', 'tool', s.tool === 'bash' ? 'shell' : 'file'));
  head.appendChild(el('span', 'cmd', s.input));
  b.appendChild(head);
  if (s.output) {
    const lines = s.output.split('\n');
    if (lines.length > 12) {
      const det = el('details');
      det.appendChild(el('summary', '', lines.length + ' lines of output'));
      det.appendChild(el('pre', 'out', s.output));
      b.appendChild(det);
    } else {
      b.appendChild(el('pre', 'out', s.output));
    }
  }
  return b;
}
function bar(pass, budget, kind) {  const wrap = el('div', 'bar');
  const track = el('div', 'track');
  const fill = el('div', 'fill ' + (KIND(kind) === 'good' ? 'good' : KIND(kind) === 'bad' ? 'bad' : KIND(kind) === 'warn' ? 'warn' : 'dim'));
  const pct = (budget > 0 && pass != null) ? Math.min(100, pass * 100 / budget) : 0;
  fill.style.width = pct + '%';
  track.appendChild(fill);
  wrap.appendChild(track);
  wrap.appendChild(el('span', 'label', (pass == null ? '?' : pass) + '/' + budget));
  return wrap;
}
function renderRun(d) {
  const st = d.state || {};
  const chips = $('chips');
  chips.textContent = '';
  const status = st.status || (d.done ? 'finished' : 'live');
  chips.appendChild(chip(status, null, d.done ? 'done' : (d.live ? 'live' : (status === 'running' || status === 'scoring' ? 'live' : ''))));
  if (st.model) chips.appendChild(chip('model', st.model));
  if (st.backend) chips.appendChild(chip('backend', st.backend));
  if (st.elapsed) chips.appendChild(chip('elapsed', st.elapsed + 's'));
  if (st.timeout && st.timeout !== '0') chips.appendChild(chip('wall', st.timeout + 's'));
  else chips.appendChild(chip('wall', 'none'));
  if (st.stall) chips.appendChild(chip('stall', st.stall + 's'));
  chips.appendChild(chip('server', st.server || '-'));

  const tasks = $('tasks');
  tasks.textContent = '';
  let solved = 0;
  for (const t of d.tasks) {
    const k = KIND(t.status);
    const row = el('div', 'task' + (t.solved ? ' solved' : ''));
    row.appendChild(el('div', 'name', t.name));
    row.appendChild(bar(t.visible.pass, t.visible.budget, t.status));
    row.appendChild(bar(t.hidden.pass, t.hidden.budget, t.status));
    row.appendChild(el('div', 'st ' + k, t.status));
    tasks.appendChild(row);
    if (t.solved) solved++;
  }
  $('taskmeta').textContent = d.tasks.length + ' tasks · ' + solved + ' solved';

  if (d.score) {
    $('score').textContent = d.score.score.toFixed(1);
    $('scoreOf').textContent = d.score.solved + '/' + d.score.tasks + ' solved · visible ' + d.score.visible.toFixed(0) + ' · hidden ' + d.score.hidden.toFixed(0);
  } else {
    $('score').textContent = '-';
    $('scoreOf').textContent = 'not scored yet';
  }

  const spark = $('spark');
  spark.textContent = '';
  const ps = d.passes || [];
  const max = Math.max(1, ...ps.map(p => p.score));
  ps.forEach((p, i) => {
    const c = el('div', 'col' + (i === ps.length - 1 ? ' last' : ''));
    c.style.height = Math.max(2, (p.score / max) * 100) + '%';
    c.title = p.score.toFixed(1) + ' · ' + p.pass + '/' + p.of + ' checks';
    spark.appendChild(c);
  });
  if (!ps.length) spark.appendChild(el('div', '', 'no test runs recorded yet'));

  const steps = $('steps');
  steps.textContent = '';
  for (const s of d.steps || []) steps.appendChild(stepCard(s));
  const log = $('log');
  log.textContent = (d.log || []).join('\n');
  $('logmeta').textContent = (d.steps || []).length + ' steps';
  $('raw').textContent = (d.lines || []).join('\n');
  $('foot').textContent = d.target + ' · refreshing every 1.5s';
}
function renderRoot(d) {
  const chips = $('chips');
  chips.textContent = '';
  chips.appendChild(chip('runs', null, 'done'));
  chips.appendChild(chip('root', d.target));
  $('tasks').textContent = '';
  const pre = el('pre', 'mono');
  pre.textContent = (d.lines || []).join('\n');
  $('tasks').appendChild(pre);
  $('log').textContent = '';
  $('raw').textContent = '';
  $('taskmeta').textContent = '';
  $('logmeta').textContent = '';
  $('score').textContent = '-';
  $('scoreOf').textContent = 'pick a run for details';
  $('foot').textContent = d.target + ' · refreshing every 1.5s';
}
async function tick() {
  try {
    const r = await fetch('/state.json', { cache: 'no-store' });
    const d = await r.json();
    if (d.kind === 'root') renderRoot(d); else renderRun(d);
  } catch (e) {
    $('chips').textContent = 'disconnected';
  }
}
tick(); setInterval(tick, 1500);
</script>
</body></html>
"#;

fn page(target: &Path, all: bool) -> String {
    let title = if all {
        format!("BreadBench · {}", target.display())
    } else {
        format!("BreadBench · {}", watch::name_of(target))
    };
    PAGE.replace("__TITLE__", &html_escape(&title))
}

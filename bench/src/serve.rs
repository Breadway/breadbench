//! `bench serve`: the run, in a browser.
//!
//! The same read-only view `bench watch` prints, served over HTTP on
//! loopback: a dashboard that refreshes itself, the agent transcript, and the
//! raw files a run already writes. Nothing here touches the run.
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
                // Only the tail: the transcript can be megabytes, and the
                // dashboard shows the end of it.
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

fn str_array(items: &[String]) -> String {
    let parts: Vec<String> = items
        .iter()
        .map(|s| format!("\"{}\"", json_escape(s)))
        .collect();
    format!("[{}]", parts.join(","))
}

/// The dashboard's data: the watch snapshot as lines, the transcript tail,
/// and the run's state file. The page renders it; nothing is computed twice.
fn state_json(target: &Path, all: bool, tail: usize) -> String {
    let (lines, done, live) = if all {
        watch::dashboard(target, None)
    } else {
        watch::snapshot(target, tail, None, 0, 0)
    };
    let log: Vec<String> = watch::tail(&target.join("agent.log"), tail);
    let state = watch::kv(&target.join(".run_state"));
    let kv: Vec<String> = state
        .iter()
        .map(|(k, v)| format!("\"{}\":\"{}\"", json_escape(k), json_escape(v)))
        .collect();
    format!(
        "{{\"target\":\"{}\",\"done\":{},\"live\":{},\"lines\":{},\"log\":{},\"state\":{{{}}}}}",
        json_escape(&target.to_string_lossy()),
        done,
        live,
        str_array(&lines),
        str_array(&log),
        kv.join(",")
    )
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

fn page(target: &Path, all: bool) -> String {
    let title = if all {
        format!("bench · every run under {}", target.display())
    } else {
        format!("bench · {}", watch::name_of(target))
    };
    let title = html_escape(&title);
    format!(
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title>
<style>
:root {{ color-scheme: dark; --bg:#101216; --fg:#d7dce3; --dim:#6b7480; --line:#232833; --ok:#57c785; --bad:#e5606a; --warn:#e5b455; --info:#63b3d6; }}
* {{ box-sizing: border-box; }}
body {{ margin:0; background:var(--bg); color:var(--fg); font:14px/1.5 ui-monospace, "JetBrains Mono", "SF Mono", Menlo, monospace; }}
header {{ padding:14px 20px; border-bottom:1px solid var(--line); display:flex; gap:16px; align-items:baseline; flex-wrap:wrap; }}
h1 {{ font-size:15px; margin:0; font-weight:600; color:var(--info); }}
#status {{ color:var(--dim); font-size:12px; }}
main {{ display:grid; grid-template-columns: 3fr 2fr; gap:0; height:calc(100vh - 52px); }}
section {{ overflow:auto; padding:16px 20px; }}
section + section {{ border-left:1px solid var(--line); }}
h2 {{ font-size:11px; letter-spacing:.12em; text-transform:uppercase; color:var(--dim); margin:0 0 8px; }}
pre {{ margin:0; white-space:pre-wrap; word-break:break-word; font:inherit; }}
#view pre {{ color:var(--fg); }}
#log pre {{ color:var(--dim); }}
.dot {{ display:inline-block; width:8px; height:8px; border-radius:50%; background:var(--dim); margin-right:6px; }}
.dot.live {{ background:var(--ok); box-shadow:0 0 6px var(--ok); }}
.dot.done {{ background:var(--info); }}
@media (max-width: 900px) {{ main {{ grid-template-columns: 1fr; height:auto; }} section + section {{ border-left:0; border-top:1px solid var(--line); }} }}
</style></head>
<body>
<header><h1>{title}</h1><span id="status"><span class="dot"></span>connecting…</span></header>
<main>
<section id="view"><h2>run</h2><pre id="lines"></pre></section>
<section id="log"><h2>agent output</h2><pre id="tail"></pre></section>
</main>
<script>
const status = document.getElementById('status');
const lines = document.getElementById('lines');
const tail = document.getElementById('tail');
let stick = true;
tail.parentElement.addEventListener('scroll', () => {{
  const el = tail.parentElement;
  stick = el.scrollTop + el.clientHeight >= el.scrollHeight - 24;
}});
async function tick() {{
  try {{
    const r = await fetch('/state.json', {{ cache: 'no-store' }});
    const d = await r.json();
    lines.textContent = d.lines.join('\n');
    tail.textContent = d.log.join('\n');
    if (stick) tail.parentElement.scrollTop = tail.parentElement.scrollHeight;
    const st = d.state.status || (d.done ? 'finished' : 'live');
    const cls = d.done ? 'done' : (d.live ? 'live' : '');
    status.textContent = '';
    const dot = document.createElement('span');
    dot.className = 'dot ' + cls;
    status.appendChild(dot);
    status.appendChild(document.createTextNode(st +
      (d.state.elapsed ? ' · ' + d.state.elapsed + 's' : '') +
      (d.state.model ? ' · ' + d.state.model : '')));
  }} catch (e) {{
    status.textContent = '';
    const dot = document.createElement('span');
    dot.className = 'dot';
    status.appendChild(dot);
    status.appendChild(document.createTextNode('disconnected'));
  }}
}}
tick(); setInterval(tick, 1500);
</script>
</body></html>
"#
    )
}

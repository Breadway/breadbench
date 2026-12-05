/// The evidence, as captured text.
#[derive(Clone, Copy, Debug, Default)]
pub struct Snapshot<'a> {
    pub caddy: &'a str,
    pub compose: &'a str,
    pub ports: &'a str,
    pub logs: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The edge proxies to a port nothing publishes.
    PortMismatch { proxied: u16, published: u16 },
    /// The service publishes only on loopback, so a remote edge cannot reach it.
    LoopbackOnly(u16),
    /// Published, but nothing is listening.
    NotListening(u16),
    Healthy,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnosis {
    pub cause: Cause,
    pub service: Option<String>,
    pub notes: Vec<String>,
}

/// The upstream of the first uncommented `reverse_proxy`.
fn caddy_upstream(text: &str) -> Option<(String, u16)> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(i) = line.find("reverse_proxy") {
            let rest = line[i + "reverse_proxy".len()..].trim();
            let addr = rest.split_whitespace().next()?;
            let (host, port) = addr.rsplit_once(':')?;
            return Some((host.to_string(), port.parse().ok()?));
        }
    }
    None
}

/// `(service, bind ip, host port)` for every published port.
fn compose_ports(text: &str) -> Vec<(String, String, u16)> {
    let mut out = Vec::new();
    let mut service = String::new();
    let mut in_ports = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if in_ports
            && let Some(item) = trimmed.strip_prefix('-')
        {
            let spec = item.trim().trim_matches('"').trim_matches('\'');
            // From the right: container, host, then an optional bind address
            // (which may itself contain colons, e.g. an IPv6 loopback).
            let mut it = spec.rsplitn(3, ':');
            let container = it.next();
            let second = it.next();
            let first = it.next();
            let parsed = match (first, second, container) {
                (Some(ip), Some(host), Some(_)) => Some((ip.to_string(), host.parse::<u16>())),
                (None, Some(host), Some(_)) => Some(("0.0.0.0".to_string(), host.parse::<u16>())),
                (None, None, Some(only)) => Some(("0.0.0.0".to_string(), only.parse::<u16>())),
                _ => None,
            };
            if let Some((ip, Ok(port))) = parsed {
                out.push((service.clone(), ip, port));
            }
            continue;
        }
        in_ports = false;
        if trimmed == "ports:" {
            in_ports = true;
        } else if indent == 2
            && let Some(name) = trimmed.strip_suffix(':')
        {
            service = name.to_string();
        }
    }
    out
}

/// Markdown rows `| <port> | <service> | ... |`.
fn inventory(text: &str) -> Vec<(u16, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        if cells.len() >= 3
            && let Ok(port) = cells[1].parse::<u16>()
        {
            out.push((port, cells[2].to_string()));
        }
    }
    out
}

fn refused_port(logs: &str) -> Option<u16> {
    for line in logs.lines() {
        if !line.to_ascii_lowercase().contains("connection refused") {
            continue;
        }
        // The last `:<digits>` on the line: the port can be followed by more
        // text ("127.0.0.1:7201: connect: Connection refused").
        let mut last = None;
        for (i, b) in line.bytes().enumerate() {
            if b != b':' {
                continue;
            }
            let digits: String = line[i + 1..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(port) = digits.parse::<u16>() {
                last = Some(port);
            }
        }
        if last.is_some() {
            return last;
        }
    }
    None
}

pub fn diagnose(snapshot: &Snapshot<'_>) -> Diagnosis {
    let mut notes = Vec::new();
    let Some((_host, proxied)) = caddy_upstream(snapshot.caddy) else {
        notes.push("no reverse_proxy directive in the edge config".into());
        return Diagnosis { cause: Cause::Unknown, service: None, notes };
    };
    notes.push(format!("the edge proxies to 127.0.0.1:{proxied}"));
    let published = compose_ports(snapshot.compose);
    let inventory = inventory(snapshot.ports);
    let service = inventory
        .iter()
        .find(|(p, _)| *p == proxied)
        .map(|(_, n)| n.clone())
        .or_else(|| {
            published
                .iter()
                .find(|(_, _, p)| *p == proxied)
                .map(|(n, _, _)| n.clone())
        });
    match published.iter().find(|(_, _, p)| *p == proxied) {
        None => {
            let smallest = published.iter().map(|(_, _, p)| *p).min().unwrap_or(0);
            notes.push(format!(
                "compose publishes no host port {proxied} (smallest published: {smallest})"
            ));
            Diagnosis {
                cause: Cause::PortMismatch { proxied, published: smallest },
                service,
                notes,
            }
        }
        Some((_, ip, _)) => {
            notes.push(format!("compose publishes {proxied} on {ip}"));
            if ip == "127.0.0.1" || ip == "::1" {
                notes.push(format!("{proxied} is loopback-only, so a remote edge cannot reach it"));
                return Diagnosis { cause: Cause::LoopbackOnly(proxied), service, notes };
            }
            match refused_port(snapshot.logs) {
                Some(port) if port == proxied => {
                    notes.push(format!("the log shows a refused connection to {port}"));
                    Diagnosis { cause: Cause::NotListening(proxied), service, notes }
                }
                _ => Diagnosis { cause: Cause::Healthy, service, notes },
            }
        }
    }
}

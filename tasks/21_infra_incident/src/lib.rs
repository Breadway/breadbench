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
    PortMismatch {
        proxied: u16,
        published: u16,
    },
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

pub fn diagnose(_snapshot: &Snapshot<'_>) -> Diagnosis {
    todo!()
}

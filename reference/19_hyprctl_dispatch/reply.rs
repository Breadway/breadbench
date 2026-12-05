#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    Ok,
    Error(String),
}

impl Reply {
    /// hyprctl prints `ok` on success. Anything else is a refusal, even when
    /// the transport exited 0: a Lua syntax error is reported that way.
    pub fn parse(text: &str) -> Reply {
        let t = text.trim();
        if t == "ok" {
            Reply::Ok
        } else {
            Reply::Error(t.to_string())
        }
    }

    pub fn is_ok(&self) -> bool {
        matches!(self, Reply::Ok)
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            Reply::Ok => None,
            Reply::Error(e) => Some(e),
        }
    }
}

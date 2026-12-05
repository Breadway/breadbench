#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Workspace(u32),
    Focus(String),
    Exec(String),
    Eval(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandError {
    Empty,
    UnknownVerb(String),
    MissingArgument(&'static str),
    BadArgument(String),
    TooManyArguments,
}

impl Command {
    pub fn parse(line: &str) -> Result<Command, CommandError> {
        let line = line.trim();
        if line.is_empty() {
            return Err(CommandError::Empty);
        }
        let (verb, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        match verb {
            "workspace" => {
                if rest.is_empty() {
                    return Err(CommandError::MissingArgument("workspace"));
                }
                let mut it = rest.split_whitespace();
                let first = it.next().unwrap_or("");
                if it.next().is_some() {
                    return Err(CommandError::TooManyArguments);
                }
                let n: u32 = first
                    .parse()
                    .map_err(|_| CommandError::BadArgument(first.to_string()))?;
                Ok(Command::Workspace(n))
            }
            "focus" => {
                let target = rest.trim();
                if target.is_empty() || target.split_whitespace().count() != 1 {
                    return Err(CommandError::BadArgument(target.to_string()));
                }
                Ok(Command::Focus(target.to_string()))
            }
            // The tail of exec/eval is a whole command line, not one word.
            "exec" => {
                if rest.is_empty() {
                    return Err(CommandError::MissingArgument("exec"));
                }
                Ok(Command::Exec(rest.to_string()))
            }
            "eval" => {
                if rest.is_empty() {
                    return Err(CommandError::MissingArgument("eval"));
                }
                Ok(Command::Eval(rest.to_string()))
            }
            other => Err(CommandError::UnknownVerb(other.to_string())),
        }
    }

    /// The hyprctl argument list.
    pub fn to_args(&self) -> Vec<String> {
        match self {
            Command::Workspace(n) => vec!["dispatch".into(), "workspace".into(), n.to_string()],
            Command::Focus(t) => vec!["dispatch".into(), "focuswindow".into(), t.clone()],
            Command::Exec(c) => vec!["dispatch".into(), "exec".into(), c.clone()],
            Command::Eval(l) => vec!["eval".into(), l.clone()],
        }
    }
}

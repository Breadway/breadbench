use crate::command::{Command, CommandError};
use crate::reply::Reply;

/// One hyprctl request: the exit status and whatever it printed.
pub trait Transport {
    fn run(&mut self, args: &[String]) -> (i32, String);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DispatchError {
    Rejected(CommandError),
    Transport(i32),
    Refused(String),
}

pub struct Dispatcher<T: Transport> {
    transport: T,
    history: Vec<Reply>,
}

impl<T: Transport> Dispatcher<T> {
    pub fn new(transport: T) -> Self {
        Dispatcher {
            transport,
            history: Vec::new(),
        }
    }

    pub fn dispatch_line(&mut self, line: &str) -> Result<Reply, DispatchError> {
        let command = Command::parse(line).map_err(DispatchError::Rejected)?;
        self.dispatch(command)
    }

    pub fn dispatch(&mut self, command: Command) -> Result<Reply, DispatchError> {
        let (code, out) = self.transport.run(&command.to_args());
        let reply = Reply::parse(&out);
        self.history.push(reply.clone());
        if code != 0 {
            return Err(DispatchError::Transport(code));
        }
        match reply {
            Reply::Ok => Ok(Reply::Ok),
            // Exit 0 is not success: Hyprland reports a Lua syntax error or an
            // unknown dispatcher on stdout and still exits 0.
            Reply::Error(e) => Err(DispatchError::Refused(e)),
        }
    }

    pub fn history(&self) -> &[Reply] {
        &self.history
    }

    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }
}

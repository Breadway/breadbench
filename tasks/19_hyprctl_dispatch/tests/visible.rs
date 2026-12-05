use bench_util::{check, check_eq, section};
use t19_hyprctl_dispatch::*;

struct Fake {
    replies: Vec<(i32, String)>,
    calls: Vec<Vec<String>>,
}

impl Fake {
    fn new(replies: &[(i32, &str)]) -> Fake {
        Fake {
            replies: replies.iter().map(|(c, s)| (*c, s.to_string())).collect(),
            calls: Vec::new(),
        }
    }
}

impl Transport for Fake {
    fn run(&mut self, args: &[String]) -> (i32, String) {
        self.calls.push(args.to_vec());
        if self.replies.is_empty() {
            return (0, "ok".into());
        }
        self.replies.remove(0)
    }
}

fn main() {
    bench_util::budget(22);
    section("reply parsing", 7, 10, || {
        check_eq!(Reply::parse("ok"), Reply::Ok);
        check_eq!(Reply::parse("  ok\n"), Reply::Ok);
        check_eq!(Reply::parse(""), Reply::Error(String::new()));
        check_eq!(
            Reply::parse("unknown request"),
            Reply::Error("unknown request".into())
        );
        check!(Reply::parse("ok").is_ok());
        check_eq!(Reply::parse("error: lua").error(), Some("error: lua"));
        check_eq!(Reply::parse("ok").error(), None);
    });
    section("commands", 8, 10, || {
        check_eq!(Command::parse("workspace 2"), Ok(Command::Workspace(2)));
        check_eq!(
            Command::parse("focus firefox"),
            Ok(Command::Focus("firefox".into()))
        );
        check_eq!(
            Command::parse("exec kitty --title x"),
            Ok(Command::Exec("kitty --title x".into()))
        );
        check_eq!(
            Command::parse("eval hl.dsp.focus({})"),
            Ok(Command::Eval("hl.dsp.focus({})".into()))
        );
        check_eq!(
            Command::parse("workspace 2 3"),
            Err(CommandError::TooManyArguments)
        );
        check_eq!(Command::parse("  "), Err(CommandError::Empty));
        check_eq!(
            Command::parse("bogus x"),
            Err(CommandError::UnknownVerb("bogus".into()))
        );
        check_eq!(
            Command::parse("workspace x"),
            Err(CommandError::BadArgument("x".into()))
        );
    });
    section("dispatch", 7, 10, || {
        let mut d = Dispatcher::new(Fake::new(&[
            (0, "ok"),
            (0, "error: lua syntax"),
            (1, "boom"),
        ]));
        check_eq!(d.dispatch_line("workspace 2"), Ok(Reply::Ok));
        check_eq!(
            d.dispatch_line("workspace 3"),
            Err(DispatchError::Refused("error: lua syntax".into()))
        );
        check_eq!(
            d.dispatch_line("workspace 4"),
            Err(DispatchError::Transport(1))
        );
        check_eq!(d.history().len(), 3);
        check_eq!(d.history()[1], Reply::Error("error: lua syntax".into()));
        check_eq!(
            d.dispatch_line("bogus"),
            Err(DispatchError::Rejected(CommandError::UnknownVerb(
                "bogus".into()
            )))
        );
        check_eq!(
            d.history().len(),
            3,
            "a rejected command never reaches the transport"
        );
    });
    bench_util::finish();
}

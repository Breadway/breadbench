use bench_util::{check, check_eq, section, Rng};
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
    bench_util::budget(1073);

    section("a refusal with exit 0 is never success", 24, 10, || {
        let texts = [
            "error: lua syntax error",
            "unknown dispatcher",
            "not found",
            "",
            "   ",
            "ok\nbut not really",
            "error: line one\nline two",
            "OK",
        ];
        for text in texts {
            let trimmed = text.trim();
            let mut d = Dispatcher::new(Fake::new(&[(0, text)]));
            let got = d.dispatch_line("workspace 1");
            if trimmed == "ok" {
                check_eq!(got, Ok(Reply::Ok), "{text:?}");
            } else {
                check_eq!(
                    got,
                    Err(DispatchError::Refused(trimmed.to_string())),
                    "{text:?}"
                );
            }
            check_eq!(d.history().len(), 1, "every attempt is recorded");
            check_eq!(d.history()[0], Reply::parse(text));
        }
    });

    section("transport errors win over the reply text", 24, 10, || {
        for code in [1i32, 2, 127, -1] {
            for text in ["ok", "boom", ""] {
                let mut d = Dispatcher::new(Fake::new(&[(code, text)]));
                check_eq!(
                    d.dispatch_line("workspace 1"),
                    Err(DispatchError::Transport(code))
                );
                check_eq!(d.history().to_vec(), vec![Reply::parse(text)]);
            }
        }
    });

    section("the command grammar", 13, 10, || {
        check_eq!(Command::parse("workspace 0"), Ok(Command::Workspace(0)));
        check_eq!(
            Command::parse("workspace 4294967295"),
            Ok(Command::Workspace(u32::MAX))
        );
        check_eq!(
            Command::parse("workspace 4294967296"),
            Err(CommandError::BadArgument("4294967296".into()))
        );
        check_eq!(
            Command::parse("workspace -1"),
            Err(CommandError::BadArgument("-1".into()))
        );
        check_eq!(
            Command::parse("workspace"),
            Err(CommandError::MissingArgument("workspace"))
        );
        check_eq!(
            Command::parse("focus"),
            Err(CommandError::BadArgument(String::new()))
        );
        check_eq!(
            Command::parse("focus two words"),
            Err(CommandError::BadArgument("two words".into()))
        );
        // The exec/eval tail is the whole rest of the line.
        check_eq!(
            Command::parse("exec  kitty  --title x  "),
            Ok(Command::Exec("kitty  --title x".into())),
            "interior spacing of a shell tail is preserved"
        );
        check_eq!(
            Command::parse("eval if x then hl.dsp.focus({ workspace = 2 }) end"),
            Ok(Command::Eval(
                "if x then hl.dsp.focus({ workspace = 2 }) end".into()
            ))
        );
        check_eq!(
            Command::parse("exec"),
            Err(CommandError::MissingArgument("exec"))
        );
        check_eq!(
            Command::parse("eval  "),
            Err(CommandError::MissingArgument("eval"))
        );
        check_eq!(
            Command::parse("Workspace 2"),
            Err(CommandError::UnknownVerb("Workspace".into()))
        );
        // Leading and trailing whitespace of the line is ignored.
        check_eq!(
            Command::parse("  workspace   7  "),
            Ok(Command::Workspace(7))
        );
    });

    section("the argument list per command", 9, 10, || {
        check_eq!(
            Command::Workspace(3).to_args(),
            vec!["dispatch", "workspace", "3"]
        );
        check_eq!(
            Command::Focus("kitty".into()).to_args(),
            vec!["dispatch", "focuswindow", "kitty"]
        );
        check_eq!(
            Command::Exec("a b".into()).to_args(),
            vec!["dispatch", "exec", "a b"]
        );
        check_eq!(Command::Eval("x".into()).to_args(), vec!["eval", "x"]);
        // What dispatch sends is exactly to_args.
        let mut d = Dispatcher::new(Fake::new(&[(0, "ok"); 4]));
        let _ = d.dispatch_line("workspace 5");
        let _ = d.dispatch_line("focus kitty");
        let _ = d.dispatch_line("exec a b");
        let _ = d.dispatch_line("eval x");
        let calls = &d.transport_mut().calls;
        check_eq!(calls.len(), 4);
        check_eq!(
            calls[0],
            vec![
                "dispatch".to_string(),
                "workspace".to_string(),
                "5".to_string()
            ]
        );
        check_eq!(
            calls[1],
            vec![
                "dispatch".to_string(),
                "focuswindow".to_string(),
                "kitty".to_string()
            ]
        );
        check_eq!(
            calls[2],
            vec![
                "dispatch".to_string(),
                "exec".to_string(),
                "a b".to_string()
            ]
        );
        check_eq!(calls[3], vec!["eval".to_string(), "x".to_string()]);
    });

    section("random lines never panic and stay consistent", 1000,
        20,
        || {
            let mut rng = Rng::for_tag("t19");
            let alphabet = "abc 012=#+/.-_(){}'\"";
            for _ in 0..500 {
                let n = rng.below(24) as usize;
                let line = rng.ascii_string(alphabet, n);
                // A parsed command always has an argument list; a rejected one
                // never reaches the transport.
                match Command::parse(&line) {
                    Ok(c) => check!(!c.to_args().is_empty()),
                    Err(_) => {
                        let mut d = Dispatcher::new(Fake::new(&[(0, "ok")]));
                        check!(matches!(
                            d.dispatch_line(&line),
                            Err(DispatchError::Rejected(_))
                        ));
                        check!(d.transport_mut().calls.is_empty());
                    }
                }
            }
        },
    );

    section("history is ordered and complete", 3, 10, || {
        let mut d = Dispatcher::new(Fake::new(&[
            (0, "ok"),
            (0, "error: a"),
            (3, "error: b"),
            (0, "ok"),
        ]));
        let _ = d.dispatch_line("workspace 1");
        let _ = d.dispatch_line("workspace 2");
        let _ = d.dispatch_line("workspace 3");
        let _ = d.dispatch_line("workspace 4");
        check_eq!(
            d.history().to_vec(),
            vec![
                Reply::Ok,
                Reply::Error("error: a".into()),
                Reply::Error("error: b".into()),
                Reply::Ok,
            ]
        );
        check!(d.history()[1].error().is_some());
        check!(d.history()[0].is_ok());
    });
    bench_util::finish();
}

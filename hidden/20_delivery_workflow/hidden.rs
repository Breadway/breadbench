use bench_util::{check, check_eq, section, Rng};
use t20_delivery_workflow::*;

fn branch(name: &str) -> Branch {
    Branch::parse(name).unwrap()
}

fn in_review(pr: u64) -> Issue {
    let mut i = Issue::new(7);
    i.start(branch("fix/thing")).unwrap();
    i.open_pr(pr).unwrap();
    i
}

fn pr(number: u64, head: &str, checks: &[(&str, CheckState)], review: Option<Review>) -> Pr {
    Pr {
        number,
        head: head.into(),
        checks: checks.iter().map(|(n, s)| (n.to_string(), *s)).collect(),
        review,
    }
}

fn approved(head: &str) -> Option<Review> {
    Some(Review {
        head: head.into(),
        verdict: Verdict::Approved,
    })
}

fn main() {
    bench_util::budget(2476);

    section("authored text rules", 13, 10, || {
        for ok in [
            "fix: a thing - done",
            "a: b, c. d",
            "no attribution here",
            "",
            "line one\nline two",
        ] {
            check_eq!(authored_text_ok(ok), Ok(()), "{ok:?}");
        }
        check_eq!(authored_text_ok("a \u{2014} b"), Err(TextError::EmDash));
        for bad in [
            "Co-Authored-By: Someone <s@example.com>",
            "co-authored-by: lower",
            "Generated with Claude Code",
            "generated-by: tool",
            "claude-session: abc",
            "bot <noreply@anthropic.com>",
        ] {
            check!(
                matches!(authored_text_ok(bad), Err(TextError::AiAttribution(_))),
                "{bad:?}"
            );
        }
        // The rule is per line: one bad line spoils the text.
        check!(authored_text_ok("good line\nCo-Authored-By: x\ngood line").is_err());
    });

    section("branch policy", 20, 10, || {
        for good in ["feature/x", "fix/x", "feature/a-b_c.1", "fix/0"] {
            check_eq!(
                Branch::parse(good).map(|b| b.as_str().to_string()),
                Ok(good.to_string())
            );
        }
        for bad in ["main", "master", "dev", "develop"] {
            check_eq!(
                Branch::parse(bad),
                Err(BranchError::Protected(bad.to_string()))
            );
        }
        check_eq!(
            Branch::parse("breadboard/x"),
            Err(BranchError::Protected("breadboard/x".into()))
        );
        for no_prefix in ["x", "topic/x", "Feature/x", "featurex/y"] {
            check_eq!(
                Branch::parse(no_prefix),
                Err(BranchError::NoPrefix),
                "{no_prefix}"
            );
        }
        for bad_slug in ["feature/", "feature/Bad", "feature/a b", "feature/a/b"] {
            check!(matches!(
                Branch::parse(bad_slug),
                Err(BranchError::BadSlug(_))
            ));
        }
        check_eq!(Branch::parse(""), Err(BranchError::Empty));
        check_eq!(Branch::parse("\t"), Err(BranchError::Empty));
        // Leading and trailing space is trimmed.
        check_eq!(
            Branch::parse(" fix/x ").map(|b| b.as_str().to_string()),
            Ok("fix/x".into())
        );
    });

    section("the issue status matrix", 36, 10, || {
        let states = [Status::Todo, Status::Doing, Status::Review, Status::Done];
        for from in states {
            for to in [Status::Doing, Status::Review, Status::Done] {
                let allowed = matches!(
                    (from, to),
                    (Status::Todo, Status::Doing)
                        | (Status::Doing, Status::Review)
                        | (Status::Review, Status::Doing)
                        | (Status::Review, Status::Done)
                );
                // Drive an issue into `from` through the real API, then call
                // the operation that would land in `to`.
                let mut i = Issue::new(1);
                if from != Status::Todo {
                    i.start(branch("fix/x")).unwrap();
                }
                if from == Status::Review || from == Status::Done {
                    i.open_pr(3).unwrap();
                }
                if from == Status::Done {
                    i.complete(3).unwrap();
                }
                check_eq!(i.status, from);
                let got = match to {
                    Status::Doing if from == Status::Review => i.request_changes(),
                    Status::Doing => i.start(branch("fix/y")),
                    Status::Review => i.open_pr(4),
                    Status::Done => i.complete(i.pr.unwrap_or(99)),
                    Status::Todo => unreachable!(),
                };
                if allowed {
                    check_eq!(got, Ok(()), "{from:?} -> {to:?}");
                    check_eq!(i.status, to);
                } else {
                    check!(got.is_err(), "{from:?} -> {to:?} must fail");
                    check_eq!(i.status, from, "a failed transition changes nothing");
                }
            }
        }
    });

    section("merge guards", 7, 10, || {
        let issue = in_review(12);
        let green = pr(
            12,
            "h",
            &[("a", CheckState::Green), ("b", CheckState::Green)],
            approved("h"),
        );
        check_eq!(green.merge(&issue, "h", true), Ok(()));

        // Every not-green check is listed, sorted.
        let mixed = pr(
            12,
            "h",
            &[
                ("z", CheckState::Red),
                ("a", CheckState::Pending),
                ("m", CheckState::Green),
            ],
            approved("h"),
        );
        check_eq!(
            mixed.merge(&issue, "h", true),
            Err(MergeError::ChecksNotGreen(vec!["a".into(), "z".into()]))
        );
        // No checks at all is vacuously green.
        let empty = pr(12, "h", &[], approved("h"));
        check_eq!(empty.merge(&issue, "h", true), Ok(()));

        check_eq!(
            green.merge(&in_review(11), "h", true),
            Err(MergeError::PrNotLinked {
                issue_pr: Some(11),
                pr: 12
            })
        );
        let changes = pr(
            12,
            "h",
            &[("a", CheckState::Green)],
            Some(Review {
                head: "h".into(),
                verdict: Verdict::ChangesRequested,
            }),
        );
        check_eq!(
            changes.merge(&issue, "h", true),
            Err(MergeError::ChangesRequested)
        );
        check_eq!(
            green.merge(&issue, "other", false),
            Err(MergeError::WrongHead {
                at: "other".into(),
                head: "h".into()
            })
        );
        // The issue must be in review, and its PR must be the one merging.
        let mut doing = Issue::new(2);
        doing.start(branch("fix/q")).unwrap();
        check_eq!(
            green.merge(&doing, "h", true),
            Err(MergeError::IssueNotInReview)
        );
    });

    section("random delivery states keep the invariants", 2400, 20, || {
        let mut rng = Rng::for_tag("t20");
        for _ in 0..300 {
            let mut i = Issue::new(rng.below(100));
            let mut pr_ok = false;
            for _ in 0..8 {
                match rng.below(4) {
                    0 => {
                        let name = if rng.chance(1, 2) { "fix/x" } else { "main" };
                        if let Ok(b) = Branch::parse(name) {
                            let _ = i.start(b);
                        }
                    }
                    1 => {
                        let n = rng.below(5);
                        if i.open_pr(n).is_ok() {
                            pr_ok = true;
                        }
                    }
                    2 => {
                        let _ = i.request_changes();
                    }
                    _ => {
                        let n = rng.below(5);
                        let _ = i.complete(n);
                    }
                }
                // Status is consistent with what the state machine allows.
                if i.status == Status::Doing {
                    check!(i.branch.is_some());
                }
                if i.status == Status::Review || i.status == Status::Done {
                    check!(i.branch.is_some() && i.pr.is_some());
                }
                if i.status == Status::Todo {
                    check!(i.branch.is_none() && i.pr.is_none());
                }
            }
            let _ = pr_ok;
        }
    });
    bench_util::finish();
}

use bench_util::{check, check_eq, section};
use std::collections::BTreeMap;
use t20_delivery_workflow::*;

fn branch(name: &str) -> Branch {
    Branch::parse(name).unwrap()
}

fn in_review() -> Issue {
    let mut i = Issue::new(7);
    i.start(branch("fix/thing")).unwrap();
    i.open_pr(12).unwrap();
    i
}

fn pr(head: &str, state: CheckState, review: Option<Review>) -> Pr {
    Pr {
        number: 12,
        head: head.into(),
        checks: BTreeMap::from([("ci".to_string(), state)]),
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
    bench_util::budget(32);
    section("authored text", 5, 10, || {
        check_eq!(authored_text_ok("fix: a thing - done"), Ok(()));
        check_eq!(
            authored_text_ok("fix: a thing \u{2014} done"),
            Err(TextError::EmDash)
        );
        check!(matches!(
            authored_text_ok("Co-Authored-By: X <x@y>"),
            Err(TextError::AiAttribution(_))
        ));
        check!(matches!(
            authored_text_ok("Generated with Claude"),
            Err(TextError::AiAttribution(_))
        ));
        check_eq!(authored_text_ok(""), Ok(()));
    });
    section("branches", 9, 10, || {
        check_eq!(
            Branch::parse("feature/x").map(|b| b.as_str().to_string()),
            Ok("feature/x".into())
        );
        check_eq!(
            Branch::parse("fix/a-b_1.2").map(|b| b.as_str().to_string()),
            Ok("fix/a-b_1.2".into())
        );
        check_eq!(
            Branch::parse("main"),
            Err(BranchError::Protected("main".into()))
        );
        check_eq!(Branch::parse("topic/x"), Err(BranchError::NoPrefix));
        check_eq!(
            Branch::parse("feature/"),
            Err(BranchError::BadSlug("".into()))
        );
        check_eq!(
            Branch::parse("feature/Bad"),
            Err(BranchError::BadSlug("Bad".into()))
        );
        check_eq!(Branch::parse("  "), Err(BranchError::Empty));
        check!(Branch::is_protected("breadboard/x"));
        check!(!Branch::is_protected("fix/x"));
    });
    section("issue states", 10, 10, || {
        let mut i = Issue::new(1);
        check_eq!(i.status, Status::Todo);
        check_eq!(i.open_pr(2), Err(TransitionError::NoBranch));
        check_eq!(i.start(branch("fix/x")), Ok(()));
        check_eq!(i.status, Status::Doing);
        check_eq!(
            i.start(branch("fix/y")),
            Err(TransitionError::NotAllowed {
                from: Status::Doing,
                to: Status::Doing
            })
        );
        check_eq!(i.open_pr(2), Ok(()));
        check_eq!(i.status, Status::Review);
        check_eq!(i.complete(3), Err(TransitionError::PrNotLinked(2)));
        check_eq!(i.request_changes(), Ok(()));
        check_eq!(i.status, Status::Doing);
    });
    section("merge rules", 8, 10, || {
        let i = in_review();
        let good = pr("abc", CheckState::Green, approved("abc"));
        check_eq!(good.merge(&i, "abc", true), Ok(()));
        check_eq!(good.merge(&i, "abc", false), Err(MergeError::NotAuthorized));
        check_eq!(
            good.merge(&i, "def", true),
            Err(MergeError::WrongHead {
                at: "def".into(),
                head: "abc".into()
            })
        );
        let red = pr("abc", CheckState::Red, approved("abc"));
        check_eq!(
            red.merge(&i, "abc", true),
            Err(MergeError::ChecksNotGreen(vec!["ci".into()]))
        );
        let stale = pr("abc", CheckState::Green, approved("old"));
        check_eq!(
            stale.merge(&i, "abc", true),
            Err(MergeError::StaleReview {
                reviewed: "old".into(),
                head: "abc".into()
            })
        );
        let none = pr("abc", CheckState::Green, None);
        check_eq!(none.merge(&i, "abc", true), Err(MergeError::NoApproval));
        let mut todo = Issue::new(9);
        check_eq!(
            good.merge(&todo, "abc", true),
            Err(MergeError::IssueNotInReview)
        );
        todo.start(branch("fix/z")).unwrap();
        check_eq!(
            good.merge(&todo, "abc", true),
            Err(MergeError::IssueNotInReview)
        );
    });
    bench_util::finish();
}

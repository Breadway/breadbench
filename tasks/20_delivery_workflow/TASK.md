# Delivery workflow guards

Implement the pure-Rust rules a Breadboard delivery follows, in four modules. The visible tests
declare the API; this is the contract.

`src/text.rs` - authored project text (commit messages, PR and issue bodies):
- an em dash (U+2014) is rejected (`TextError::EmDash`); a hyphen or colon is fine.
- a line that is AI attribution is rejected (`TextError::AiAttribution`): a `Co-Authored-By:`
  trailer, a `Generated with ...` line, a `Generated-by:` line, a mention of
  `claude-session`, or an `@anthropic.com` address. Case does not matter.

`src/branch.rs` - `Branch::parse`:
- only `feature/<slug>` and `fix/<slug>`; a slug is non-empty and made of lowercase ASCII
  letters, digits, `-`, `_` and `.`.
- `main`, `master`, `dev` and `develop` are protected (`BranchError::Protected`), and so is
  `breadboard/<anything>`.
- a missing prefix is `NoPrefix`, an empty name is `Empty`, a bad slug is `BadSlug`.

`src/issue.rs` - a Breadboard issue's status machine:
- `Todo -> Doing` only through `start(branch)`, which records the branch.
- `Doing -> Review` only through `open_pr(pr)`, which records the PR.
- `Review -> Doing` through `request_changes()`.
- `Review -> Done` only through `complete(pr)`, and only for the linked PR.
- anything else is `TransitionError::NotAllowed { from, to }`; a missing branch or PR is its
  own error.

`src/pr.rs` - `Pr::merge(issue, at_head, authorized)` succeeds only when:
- the issue is in `Review` and the PR is the one linked to it,
- `at_head` is exactly the PR's head,
- every check is `Green`,
- there is a review of the exact head whose verdict is `Approved`,
- the caller is authorized.
Every failure is a distinct `MergeError`; `ChecksNotGreen` lists the offending check names
sorted.

Keep the public API as declared. Use safe Rust and the standard library only.

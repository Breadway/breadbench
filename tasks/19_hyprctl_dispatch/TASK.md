# hyprctl dispatch silently succeeds (bug fix)

Since the desktop config moved to `hyprland.lua`, some dispatches do nothing at all while the
launcher logs success. The hyprctl transport exits 0 even when Hyprland refuses a request: a
Lua syntax error or an unknown dispatcher comes back on stdout with a zero exit status, so the
exit code alone cannot tell a dispatch from a refusal.

The shipped crate compiles and handles ordinary commands. Fix it so that:

- A reply of exactly `ok` (after trimming) is success. Any other reply is a refusal, and its
  text is the error, even when the transport exited 0.
- A non-zero exit status is a transport error and takes precedence over the reply text.
- Every attempt, successful or not, is recorded in the dispatcher's history as the parsed
  reply.
- `Command::parse` keeps the full payload for `exec` and `eval` (it is a tail, not one word),
  rejects extra arguments to `workspace`, and still accepts the legacy forms
  `workspace <n>`, `focus <window>`, `exec <cmd>`, `eval <lua>`.

Keep the public API as declared in `src/lib.rs`. Do not change the tests or the manifests.

# Infra incident diagnosis from captured evidence

A subdomain returns 502. You are given the captured evidence as text: the edge
(Caddy) config, the service's compose file, the port inventory, and the edge log.
Implement `diagnose` in `src/lib.rs` to name the most likely cause from that
evidence alone. Parse leniently: this is real operator output, with comments,
quotes and inconsistent spacing.

- The edge upstream is the address of the first uncommented `reverse_proxy`
  directive. A line whose first non-space character is `#` is a comment.
- A compose service publishes host ports through `ports:` entries of the form
  `HOST:CONTAINER`, `IP:HOST:CONTAINER`, or a bare `CONTAINER`. A bare value
  means the container port is also the host port, bound to `0.0.0.0`. Entries may
  be quoted.
- The port inventory is markdown rows of the form `| <port> | <service> | ... |`.
- The log is only trusted for a `connection refused` line; the port is the last
  `:<digits>` on that line.

The cause, in this order:

1. `Unknown` when there is no uncommented `reverse_proxy`.
2. `PortMismatch { proxied, published }` when no compose service publishes the
   proxied port. `published` is the smallest published host port (0 if none).
3. `LoopbackOnly(port)` when the service publishing it binds `127.0.0.1` or `::1`.
4. `NotListening(port)` when the log shows a refused connection to that port.
5. `Healthy` otherwise.

`service` is the inventory name for the proxied port, else the compose service
that publishes it, else `None`. `notes` holds one short line per piece of
evidence used, in the order it was considered.

Keep the public API as declared. Use safe Rust and the standard library only.

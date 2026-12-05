use bench_util::{check_eq, section};
use t21_infra_incident::*;

const CADDY: &str = "# breadway.dev\nbreadway.dev {\n    reverse_proxy 127.0.0.1:7201\n}\n";
const COMPOSE: &str =
    "services:\n  breadway-homepage:\n    image: homepage\n    ports:\n      - \"7201:8080\"\n";
const PORTS: &str = "| PORT | SERVICE | HOST |\n| 7201 | breadway-homepage | hestia |\n";

fn snap<'a>(caddy: &'a str, compose: &'a str, ports: &'a str, logs: &'a str) -> Snapshot<'a> {
    Snapshot {
        caddy,
        compose,
        ports,
        logs,
    }
}

fn main() {
    bench_util::budget(6);
    section("diagnosing a 502 from evidence", 6, 10, || {
        let healthy = diagnose(&snap(CADDY, COMPOSE, PORTS, "GET / 200\n"));
        check_eq!(healthy.cause, Cause::Healthy);
        check_eq!(healthy.service.as_deref(), Some("breadway-homepage"));

        let refused = diagnose(&snap(
            CADDY,
            COMPOSE,
            PORTS,
            "[error] connect() failed (111: Connection refused) while connecting to upstream, client: 10.0.0.2, upstream: \"http://127.0.0.1:7201\"\n",
        ));
        check_eq!(refused.cause, Cause::NotListening(7201));

        let loopback = diagnose(&snap(
            CADDY,
            "services:\n  breadway-homepage:\n    ports:\n      - \"127.0.0.1:7201:8080\"\n",
            PORTS,
            "",
        ));
        check_eq!(loopback.cause, Cause::LoopbackOnly(7201));

        let mismatch = diagnose(&snap(
            CADDY,
            "services:\n  breadway-homepage:\n    ports:\n      - \"7301:8080\"\n",
            PORTS,
            "",
        ));
        check_eq!(
            mismatch.cause,
            Cause::PortMismatch {
                proxied: 7201,
                published: 7301
            }
        );

        let unknown = diagnose(&snap(
            "# only a comment: reverse_proxy 127.0.0.1:1\n",
            COMPOSE,
            PORTS,
            "",
        ));
        check_eq!(unknown.cause, Cause::Unknown);
    });
    bench_util::finish();
}

use bench_util::{check, check_eq, section};
use t21_infra_incident::*;

fn snap<'a>(caddy: &'a str, compose: &'a str, ports: &'a str, logs: &'a str) -> Snapshot<'a> {
    Snapshot {
        caddy,
        compose,
        ports,
        logs,
    }
}

fn main() {
    bench_util::budget(23);

    section("the edge upstream", 5, 10, || {
        // A commented directive before the real one is ignored.
        let d = diagnose(&snap(
            "# reverse_proxy 127.0.0.1:1\nbreadway.dev {\n  reverse_proxy 127.0.0.1:7201\n}\n",
            "services:\n  a:\n    ports:\n      - \"7201:80\"\n",
            "",
            "",
        ));
        check_eq!(d.cause, Cause::Healthy);
        // No reverse_proxy at all.
        check_eq!(diagnose(&snap("", "", "", "")).cause, Cause::Unknown);
        check_eq!(
            diagnose(&snap("# reverse_proxy 1.2.3.4:80\n", "", "", "")).cause,
            Cause::Unknown
        );
        // A host without a port cannot be used.
        check_eq!(
            diagnose(&snap("reverse_proxy upstream\n", "", "", "")).cause,
            Cause::Unknown
        );
        check!(!diagnose(&snap("", "", "", "")).notes.is_empty());
    });

    section("compose port parsing", 7, 10, || {
        let compose = "\
services:
  web:
    image: x
    ports:
      - \"7301:8080\"
      - '9000:9000'
  api:
    ports:
      - 7201:8080
      - 127.0.0.1:7202:8080
      - ::1:7203:8080
      - 7204
";
        check_eq!(
            diagnose(&snap("reverse_proxy 127.0.0.1:7301\n", compose, "", "")).cause,
            Cause::Healthy
        );
        check_eq!(
            diagnose(&snap("reverse_proxy 127.0.0.1:9000\n", compose, "", "")).cause,
            Cause::Healthy
        );
        check_eq!(
            diagnose(&snap("reverse_proxy 127.0.0.1:7201\n", compose, "", "")).cause,
            Cause::Healthy
        );
        check_eq!(
            diagnose(&snap("reverse_proxy 127.0.0.1:7202\n", compose, "", "")).cause,
            Cause::LoopbackOnly(7202)
        );
        check_eq!(
            diagnose(&snap("reverse_proxy 127.0.0.1:7203\n", compose, "", "")).cause,
            Cause::LoopbackOnly(7203)
        );
        // A bare container port is also the host port.
        check_eq!(
            diagnose(&snap("reverse_proxy 127.0.0.1:7204\n", compose, "", "")).cause,
            Cause::Healthy
        );
        // The service name comes from compose when the inventory has none.
        let d = diagnose(&snap("reverse_proxy 127.0.0.1:7201\n", compose, "", ""));
        check_eq!(d.service.as_deref(), Some("api"));
    });

    section("inventory and service names", 3, 10, || {
        let ports = "\
| PORT | SERVICE | HOST |
|---|----|----|
| 7201 | breadway-homepage | hestia |
| 7211 | breadway-dl | hestia |
";
        let d = diagnose(&snap(
            "reverse_proxy 127.0.0.1:7211\n",
            "services:\n  dl:\n    ports:\n      - \"7211:80\"\n",
            ports,
            "",
        ));
        check_eq!(d.service.as_deref(), Some("breadway-dl"));
        // Inventory wins over compose for the name.
        let d = diagnose(&snap(
            "reverse_proxy 127.0.0.1:7201\n",
            "services:\n  other:\n    ports:\n      - \"7201:80\"\n",
            ports,
            "",
        ));
        check_eq!(d.service.as_deref(), Some("breadway-homepage"));
        // No inventory entry and no compose service: no name.
        let d = diagnose(&snap("reverse_proxy 127.0.0.1:9999\n", "", "", ""));
        check_eq!(d.service, None);
    });

    section("port mismatch", 3, 10, || {
        let d = diagnose(&snap(
            "reverse_proxy 127.0.0.1:7201\n",
            "services:\n  a:\n    ports:\n      - \"7301:80\"\n      - \"7101:81\"\n",
            "",
            "",
        ));
        check_eq!(
            d.cause,
            Cause::PortMismatch {
                proxied: 7201,
                published: 7101
            }
        );
        check!(d.notes.len() >= 2);
        // Nothing published at all: 0.
        let d = diagnose(&snap("reverse_proxy 127.0.0.1:7201\n", "", "", ""));
        check_eq!(
            d.cause,
            Cause::PortMismatch {
                proxied: 7201,
                published: 0
            }
        );
    });

    section("logs", 5, 10, || {
        let compose = "services:\n  a:\n    ports:\n      - \"7201:80\"\n";
        for line in [
            "connect() failed (111: Connection refused) while connecting to upstream 127.0.0.1:7201",
            "2026-01-01 [ERROR] dial tcp 127.0.0.1:7201: connect: Connection refused",
            "upstream: \"http://127.0.0.1:7201\", CONNECTION REFUSED,",
        ] {
            check_eq!(
                diagnose(&snap("reverse_proxy 127.0.0.1:7201\n", compose, "", line)).cause,
                Cause::NotListening(7201),
                "{line}"
            );
        }
        // A refused port that is not ours does not make our service unhealthy.
        check_eq!(
            diagnose(&snap(
                "reverse_proxy 127.0.0.1:7201\n",
                compose,
                "",
                "connect() failed: Connection refused to 127.0.0.1:9999"
            ))
            .cause,
            Cause::Healthy
        );
        // A refusal without a port is ignored.
        check_eq!(
            diagnose(&snap(
                "reverse_proxy 127.0.0.1:7201\n",
                compose,
                "",
                "Connection refused"
            ))
            .cause,
            Cause::Healthy
        );
    });
    bench_util::finish();
}

use bench_util::{check, check_eq, section};
use t13_autodiff_lifetime::*;
fn main() {
    bench_util::budget(1549);
    section("repeated train backward and graph-free validation", 1536,
        20,
        || {
            let mut p = Parameter::tracked(vec![1.0, 1.0, 1.0]);
            let mut engine = Engine::new();
            for i in 0..256 {
                p.load_values(vec![i as f32 + 1.0; 3]);
                check!(p.requires_grad());
                let mut out = engine.forward_train(&[1.0, 2.0, 3.0], &p);
                check_eq!(engine.retained_graphs(), 1);
                check!(engine.backward(&mut out, &mut p, 0.001));
                check_eq!(engine.retained_graphs(), 0);
            }
            for i in 0..256 {
                p.load_values(vec![i as f32; 3]);
                let _ = engine.forward_eval(&[1.0, 2.0, 3.0], &p);
                check_eq!(engine.retained_graphs(), 0);
                check!(p.requires_grad());
            }
        },
    );
    section("frozen, eval and cross-engine graphs retain nothing", 13,
        20,
        || {
            // An untracked parameter trains on the non-autodiff path.
            let mut frozen = Parameter::untracked(vec![1.0, 2.0]);
            let mut e = Engine::new();
            let mut out = e.forward_train(&[3.0, 4.0], &frozen);
            check_eq!(out.value(), 11.0);
            check_eq!(e.retained_graphs(), 0);
            check!(!e.backward(&mut out, &mut frozen, 0.1));
            check_eq!(frozen.values().to_vec(), vec![1.0, 2.0]);

            // Eval never retains, however often it runs.
            let tracked = Parameter::tracked(vec![1.0, 1.0]);
            for _ in 0..64 {
                let _ = e.forward_eval(&[1.0], &tracked);
            }
            check_eq!(e.retained_graphs(), 0);

            // Another engine cannot consume this engine's graph.
            let mut owner = Engine::new();
            let mut other = Engine::new();
            let mut p = Parameter::tracked(vec![1.0, 1.0]);
            let mut out = owner.forward_train(&[2.0, 3.0], &p);
            check_eq!(owner.retained_graphs(), 1);
            check!(!other.backward(&mut out, &mut p, 0.1));
            check_eq!(owner.retained_graphs(), 1);
            check!(owner.backward(&mut out, &mut p, 0.1));
            check_eq!(owner.retained_graphs(), 0);
            check!(!owner.backward(&mut out, &mut p, 0.1), "consumed once");

            // Loading values preserves requires_grad either way.
            let mut t = Parameter::tracked(vec![1.0]);
            t.load_values(vec![2.0]);
            check!(t.requires_grad());
            let mut u = Parameter::untracked(vec![1.0]);
            u.load_values(vec![2.0]);
            check!(!u.requires_grad());
        },
    );
    bench_util::finish();
}

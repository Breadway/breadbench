use bench_util::{check, check_eq, section};
use t22_training_loop::*;

fn cfg(lr: f32, epochs: usize) -> TrainConfig {
    TrainConfig { lr, epochs }
}

fn main() {
    bench_util::budget(85);

    section("it actually learns", 5, 20, || {
        let d = Dataset::simple();
        let (train, held) = d.split(0.7);
        let mut m = Linear::new(1, 3);
        let r = m.fit(&train, &held, cfg(0.01, 1000));
        check!((m.weights()[0] - 2.0).abs() < 0.2, "w={}", m.weights()[0]);
        check!((m.bias() - 1.0).abs() < 0.2, "b={}", m.bias());
        check!(r.train_loss < 0.05, "{}", r.train_loss);
        check!(r.heldout_loss < 0.2, "{}", r.heldout_loss);
        // A longer run of the same problem is at least as good.
        let mut short = Linear::new(1, 3);
        let rs = short.fit(&train, &held, cfg(0.01, 100));
        check!(
            r.train_loss < rs.train_loss,
            "{} vs {}",
            r.train_loss,
            rs.train_loss
        );
    });

    section("graph lifetime", 50, 20, || {
        let d = Dataset::simple();
        let mut m = Linear::new(1, 1);
        for _ in 0..50 {
            let _ = m.fit(&d, &d, cfg(0.001, 3));
            let _ = m.evaluate(&d);
            check_eq!(m.retained(), 0);
        }
    });

    section("invalid input is rejected, not propagated", 8, 10, || {
        let d = Dataset::simple();
        let mut m = Linear::new(1, 2);
        let w = m.weights().to_vec();
        let b = m.bias();
        let mut bad = Dataset::default();
        bad.points.push(Point {
            x: f32::INFINITY,
            y: 1.0,
        });
        let r = m.fit(&bad, &d, cfg(0.01, 10));
        check_eq!(r.updates, 0);
        check!(r.train_loss.is_infinite() && r.heldout_loss.is_infinite());
        check_eq!(m.weights().to_vec(), w);
        check_eq!(m.bias(), b);
        let r = m.fit(&d, &d, cfg(f32::NAN, 10));
        check_eq!(r.updates, 0);
        check!(r.train_loss.is_infinite());
        check!(m.weights().iter().all(|w| w.is_finite()));
        check!(m.bias().is_finite());
    });

    section("shapes", 6, 10, || {
        let mut m = Linear::new(3, 9);
        check_eq!(m.weights().len(), 3);
        // A short or long input is zipped, never indexed.
        check!(m.predict(&[1.0]).is_finite());
        check!(m.predict(&[1.0, 2.0, 3.0, 4.0]).is_finite());
        let empty = Dataset::default();
        check_eq!(m.evaluate(&empty), 0.0);
        let r = m.fit(&empty, &empty, cfg(0.01, 5));
        check_eq!(r.updates, 0);
        check_eq!(m.retained(), 0);
    });

    section("the split is a partition", 16, 10, || {
        let d = Dataset::simple();
        for f in [-1.0, 0.0, 0.25, 0.5, 0.7, 1.0, 2.0, f32::NAN] {
            let (a, b) = d.split(f);
            check_eq!(
                a.points.len() + b.points.len(),
                d.points.len(),
                "fraction {f}"
            );
            let mut all = a.points.clone();
            all.extend(b.points.clone());
            check_eq!(all, d.points, "the split preserves order");
        }
    });
    bench_util::finish();
}

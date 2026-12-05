use bench_util::{check, check_eq, section};
use t22_training_loop::*;

fn cfg(lr: f32, epochs: usize) -> TrainConfig {
    TrainConfig { lr, epochs }
}

fn main() {
    bench_util::budget(25);
    section("the data and the split", 10, 10, || {
        let d = Dataset::simple();
        check_eq!(d.points.len(), 9);
        check!(d
            .points
            .iter()
            .all(|p| (p.y - (2.0 * p.x + 1.0)).abs() < 1e-6));
        let (train, held) = d.split(0.7);
        check_eq!(train.points.len(), 6);
        check_eq!(held.points.len(), 3);
        // The split does not reorder the points.
        check_eq!(train.points[0], d.points[0]);
        check_eq!(held.points[0], d.points[6]);
        check_eq!(d.split(0.0).0.points.len(), 0);
        check_eq!(d.split(1.0).0.points.len(), 9);
        check_eq!(d.split(2.0).1.points.len(), 0);
        check_eq!(d.split(-1.0).0.points.len(), 0);
    });
    section("one training run", 8, 10, || {
        let d = Dataset::simple();
        let (train, held) = d.split(0.7);
        let mut m = Linear::new(1, 7);
        let before = m.evaluate(&train);
        check_eq!(m.retained(), 0);
        let r = m.fit(&train, &held, cfg(0.01, 100));
        check_eq!(r.epochs, 100);
        check_eq!(r.updates, 100 * train.points.len());
        check!(r.train_loss < before, "{} < {}", r.train_loss, before);
        check!(r.heldout_loss.is_finite());
        check_eq!(m.retained(), 0, "every graph was consumed");
        check_eq!(m.weights().len(), 1);
        // Evaluation never retains anything, however often it runs.
        for _ in 0..100 {
            let _ = m.evaluate(&held);
        }
        check_eq!(m.retained(), 0);
    });
    section("reproducible, and a zero learning rate is a no-op", 7,
        10,
        || {
            let d = Dataset::simple();
            let (train, held) = d.split(0.7);
            let mut a = Linear::new(1, 42);
            let mut b = Linear::new(1, 42);
            let ra = a.fit(&train, &held, cfg(0.02, 50));
            let rb = b.fit(&train, &held, cfg(0.02, 50));
            check_eq!(ra, rb);
            check_eq!(a.weights(), b.weights());
            check_eq!(a.bias(), b.bias());
            // A different seed starts somewhere else.
            let c = Linear::new(1, 43);
            check!(a.weights() != c.weights() || a.bias() != c.bias());
            // lr 0 counts the updates but changes nothing.
            let mut m = Linear::new(1, 5);
            let w = m.weights().to_vec();
            let bias = m.bias();
            let r = m.fit(&train, &held, cfg(0.0, 10));
            check_eq!(r.updates, 10 * train.points.len());
            check_eq!(m.weights().to_vec(), w);
            check_eq!(m.bias(), bias);
        },
    );
    bench_util::finish();
}

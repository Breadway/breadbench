use bench_util::{check, check_eq, section, Rng};
use t18_pool_runtime::*;

fn cfg(workers: usize, capacity: usize) -> PoolConfig {
    PoolConfig { workers, capacity }
}

fn main() {
    bench_util::budget(4632);

    // Every iteration below records exactly one check, so the section's budget
    // is the same on every seed. A conditional `check!` would make the budget
    // depend on the random stream.
    section("config fuzz never panics and stays in range", 2004,
        10,
        || {
            let mut rng = Rng::for_tag("t18-config");
            let alphabet = "workers=capacity,0123456789 abcxyz-=_";
            for _ in 0..2000 {
                let n = rng.below(24) as usize;
                let text = rng.ascii_string(alphabet, n);
                let ok = match PoolConfig::parse(&text) {
                    Ok(c) => (1..=64).contains(&c.workers) && (1..=1024).contains(&c.capacity),
                    Err(_) => true,
                };
                check!(ok, "{text:?} parsed out of range");
            }
            check_eq!(
                PoolConfig::parse("workers=2,workers=5,capacity=3"),
                Ok(cfg(5, 3))
            );
            check_eq!(
                PoolConfig::parse(",,,"),
                Err(ConfigError::Missing("workers"))
            );
            check_eq!(
                PoolConfig::parse("workers=65,capacity=1"),
                Err(ConfigError::Workers(65))
            );
            check_eq!(
                PoolConfig::parse("workers=1,capacity=0"),
                Err(ConfigError::Capacity(0))
            );
        },
    );

    // Four checks per iteration: one contract oracle plus the three state
    // invariants, whatever branch the random stream takes.
    section("random operations match a model of the contract", 1601,
        10,
        || {
            let mut rng = Rng::for_tag("t18-model");
            let workers = 3;
            let capacity = 5;
            let mut p = Pool::new(cfg(workers, capacity));
            let mut pending: Vec<(u64, u32, u8)> = Vec::new();
            let mut loads = vec![0u32; workers];
            let mut next_id = 1u64;
            let mut completed = 0usize;
            let mut started = 0usize;
            for _ in 0..400 {
                let mut ok = true;
                match rng.below(3) {
                    0 => {
                        let cost = rng.below(9) as u32;
                        let prio = rng.below(4) as u8;
                        let got = p.submit(cost, prio);
                        if pending.len() < capacity {
                            ok &= got == Some(next_id);
                            if got.is_some() {
                                pending.push((next_id, cost, prio));
                                next_id += 1;
                            }
                        } else {
                            ok &= got.is_none();
                        }
                    }
                    1 => {
                        let want = pending
                            .iter()
                            .enumerate()
                            .min_by(|(_, a), (_, b)| {
                                b.2.cmp(&a.2).then(a.1.cmp(&b.1)).then(a.0.cmp(&b.0))
                            })
                            .map(|(i, j)| (i, *j));
                        let got = p.step();
                        match want {
                            Some((i, (id, cost, _))) => {
                                let w = (0..workers).min_by_key(|w| loads[*w]).expect("a worker");
                                ok &= got == Some((id, w, cost));
                                loads[w] += cost;
                                pending.remove(i);
                                started += 1;
                            }
                            None => ok &= got.is_none(),
                        }
                    }
                    _ => {
                        let w = rng.below(workers as u64) as usize;
                        let cost = rng.below(12) as u32;
                        p.finish(w, cost);
                        loads[w] = loads[w].saturating_sub(cost);
                        completed += 1;
                    }
                }
                check!(ok, "the pool disagreed with the contract model");
                check_eq!(p.loads(), loads);
                check_eq!(p.pending(), pending.len());
                check_eq!(p.completed(), completed);
            }
            check!(started > 0, "the random run never started a job");
        },
    );

    section("worker boundaries", 5, 10, || {
        let mut w = Worker::new(2);
        w.load = u32::MAX;
        w.take(&Job {
            id: 1,
            cost: 10,
            priority: 0,
        });
        check_eq!(w.load, u32::MAX, "a load saturates");
        w.finish(5);
        check_eq!(w.load, u32::MAX - 5);
        let mut p = Pool::new(cfg(1, 1));
        p.finish(9, 3);
        check_eq!(p.completed(), 0, "an unknown worker is ignored");
        p.finish(0, 3);
        check_eq!(p.completed(), 1);
        check_eq!(p.loads(), vec![0]);
    });

    section("tie breaking is deterministic", 9, 10, || {
        let mut p = Pool::new(cfg(3, 8));
        check_eq!(p.submit(4, 1), Some(1));
        check_eq!(p.submit(4, 1), Some(2));
        check_eq!(p.submit(4, 1), Some(3));
        check_eq!(p.step(), Some((1, 0, 4)));
        check_eq!(p.step(), Some((2, 1, 4)));
        check_eq!(p.step(), Some((3, 2, 4)));
        check_eq!(p.step(), None);
        p.finish(2, 4);
        check_eq!(p.submit(2, 0), Some(4));
        check_eq!(p.step(), Some((4, 2, 2)));
    });

    section("priority beats cost and age", 9, 10, || {
        let mut p = Pool::new(cfg(2, 16));
        check_eq!(p.submit(1, 0), Some(1));
        check_eq!(p.submit(9, 2), Some(2));
        check_eq!(p.submit(3, 2), Some(3));
        check_eq!(p.submit(3, 1), Some(4));
        check_eq!(p.step(), Some((3, 0, 3)), "priority 2, cheaper than 2");
        check_eq!(p.step(), Some((2, 1, 9)), "priority 2, then the rest");
        check_eq!(p.step(), Some((4, 0, 3)), "priority 1 beats priority 0");
        check_eq!(
            p.step(),
            Some((1, 0, 1)),
            "the only job left, least loaded worker"
        );
        check_eq!(p.step(), None);
    });

    section("a rejected submit does not consume an id", 4, 10, || {
        let mut p = Pool::new(cfg(1, 1));
        check_eq!(p.submit(1, 0), Some(1));
        check_eq!(p.submit(1, 0), None);
        check_eq!(p.step(), Some((1, 0, 1)));
        check_eq!(
            p.submit(1, 0),
            Some(2),
            "ids follow the accepted submits only"
        );
    });

    section("loads stay consistent under a long random run", 1000,
        10,
        || {
            let mut rng = Rng::for_tag("t18-stress");
            let workers = 8;
            let mut p = Pool::new(cfg(workers, 64));
            let mut loads = vec![0u32; workers];
            for _ in 0..1000 {
                if rng.chance(3, 5) {
                    let _ = p.submit(rng.below(50) as u32, rng.below(8) as u8);
                } else if let Some((_, w, cost)) = p.step() {
                    loads[w] = loads[w].saturating_add(cost);
                } else {
                    let w = rng.below(workers as u64) as usize;
                    let cost = loads[w];
                    p.finish(w, cost);
                    loads[w] = 0;
                }
                check_eq!(p.loads(), loads);
            }
        },
    );
    bench_util::finish();
}

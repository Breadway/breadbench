use bench_util::{check, check_eq, section};
use t18_pool_runtime::*;

fn cfg(workers: usize, capacity: usize) -> PoolConfig {
    PoolConfig { workers, capacity }
}

fn main() {
    bench_util::budget(20);
    section("config parsing", 7, 5, || {
        check_eq!(PoolConfig::parse("workers=2,capacity=4"), Ok(cfg(2, 4)));
        check_eq!(
            PoolConfig::parse(" workers = 3 , capacity = 2 "),
            Ok(cfg(3, 2))
        );
        check!(PoolConfig::parse("workers=0,capacity=1").is_err());
        check!(PoolConfig::parse("workers=2").is_err());
        check!(PoolConfig::parse("workers=2,capacity=1,nope=3").is_err());
        check!(PoolConfig::parse("workers=2,capacity=1025").is_err());
        check!(PoolConfig::parse("workers=x,capacity=1").is_err());
    });
    section("submit and priority", 7, 5, || {
        let mut p = Pool::new(cfg(2, 2));
        check_eq!(p.submit(5, 0), Some(1));
        check_eq!(p.submit(3, 9), Some(2));
        check_eq!(p.submit(1, 0), None, "the queue is at capacity");
        check_eq!(p.pending(), 2);
        check_eq!(
            p.step(),
            Some((2, 0, 3)),
            "highest priority first, on the least loaded worker"
        );
        check_eq!(p.step(), Some((1, 1, 5)), "the loaded worker is avoided");
        check_eq!(p.loads(), vec![3, 5]);
    });
    section("finish frees load", 6, 5, || {
        let mut p = Pool::new(cfg(1, 4));
        check_eq!(p.submit(7, 1), Some(1));
        check_eq!(p.step(), Some((1, 0, 7)));
        check_eq!(p.loads(), vec![7]);
        p.finish(0, 7);
        check_eq!(p.loads(), vec![0]);
        check_eq!(p.completed(), 1);
        p.finish(0, 99);
        check_eq!(p.loads(), vec![0], "a finish never underflows");
    });
    bench_util::finish();
}

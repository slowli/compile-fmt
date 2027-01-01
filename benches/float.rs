//! Floating-point formatting benchmarks.
//!
//! - `exp_shortest` and `exp_16` groups are roughly on par with `std`.
//! - `exp_100` is 2-5x faster than `std` (at cost of more stack memory consumed).

use std::hint::black_box;

use compile_fmt::{ArgumentWrapper, CompileArgs, exp};
use criterion::{
    BenchmarkGroup, BenchmarkId, Criterion, criterion_group, criterion_main, measurement::WallTime,
};
use rand::{Rng, SeedableRng, rngs::StdRng};

fn bench_precision(group: &mut BenchmarkGroup<'_, WallTime>, value: f64, precision: usize) {
    let id = BenchmarkId::new("std", format!("{value:e}"));
    group.bench_with_input(id, &value, |bencher, &value| {
        bencher.iter(|| format!("{:.precision$e}", black_box(value)));
    });
    let id = BenchmarkId::new("compile", format!("{value:e}"));
    group.bench_with_input(id, &value, |bencher, &value| {
        bencher.iter(|| {
            let arg = ArgumentWrapper::new(black_box(value))
                .with_fmt(exp(Some(precision)))
                .into_argument();
            CompileArgs::<128>::format(&[arg])
        });
    });
}

fn format_exp(criterion: &mut Criterion) {
    const RNG_SEED: u64 = 42;

    let mut rng = StdRng::seed_from_u64(RNG_SEED);
    let values: Vec<_> = (0..10).map(|_| f64::from_bits(rng.next_u64())).collect();

    let mut group = criterion.benchmark_group("exp_shortest");
    for &value in &values {
        let id = BenchmarkId::new("std", format!("{value:e}"));
        group.bench_with_input(id, &value, |bencher, &value| {
            bencher.iter(|| format!("{:e}", black_box(value)));
        });
        let id = BenchmarkId::new("compile", format!("{value:e}"));
        group.bench_with_input(id, &value, |bencher, &value| {
            bencher.iter(|| {
                CompileArgs::<128>::format(
                    &[ArgumentWrapper::new(black_box(value)).into_argument()],
                )
            });
        });
    }
    group.finish();

    let mut group = criterion.benchmark_group("exp_16");
    for &value in &values {
        bench_precision(&mut group, value, 16);
    }
    group.finish();

    let mut group = criterion.benchmark_group("exp_100");
    for &value in &values {
        bench_precision(&mut group, value, 100);
    }
    group.finish();
}

criterion_group!(benches, format_exp);
criterion_main!(benches);

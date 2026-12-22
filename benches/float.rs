use compile_fmt::{ArgumentWrapper, CompileArgs, exp};
use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use std::hint::black_box;

fn exp_shortest(criterion: &mut Criterion) {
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

    let mut group = criterion.benchmark_group("exp_100");
    for &value in &values {
        let id = BenchmarkId::new("std", format!("{value:e}"));
        group.bench_with_input(id, &value, |bencher, &value| {
            bencher.iter(|| format!("{:.100e}", black_box(value)));
        });
        let id = BenchmarkId::new("compile", format!("{value:e}"));
        group.bench_with_input(id, &value, |bencher, &value| {
            bencher.iter(|| {
                let arg = ArgumentWrapper::new(black_box(value))
                    .with_fmt(exp(Some(100)))
                    .into_argument();
                CompileArgs::<128>::format(&[arg])
            });
        });
    }
}

criterion_group!(benches, exp_shortest);
criterion_main!(benches);

//! Machine-speed calibration benchmark (PERFPLAN PERF-078).
//!
//! `scripts/check-perf-regression.sh` compares a tracked bench's median
//! against a *checked-in* median. Absolute times are not portable: a 2-core
//! GitHub runner and a 16-core workstation disagree by more than any
//! regression the gate is meant to catch, so a raw comparison would fail
//! everywhere or nowhere.
//!
//! The guard therefore divides every tracked median by the median of the
//! reference bench in this file, measured on the same machine in the same
//! run. The quotient (a "ratio") is machine-independent enough to check in,
//! and a machine that is uniformly slower cancels out exactly.
//!
//! `calibration_fnv_64k` is the reference: fixed work, no allocation, no I/O,
//! no clock reads, and no dependence on the crate under test, so it tracks
//! CPU speed and frequency scaling rather than codemason's own code. Do not
//! change what it does without re-recording `bench-baselines/perf-baseline.json`
//! (`scripts/check-perf-regression.sh --record`), because every stored ratio is
//! denominated in it.

#![allow(missing_docs)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};

/// The reference bench id, as it appears in the guard's baseline file.
///
/// `scripts/check_perf_regression.py` names it in `REFERENCE_BENCH`; the two
/// must agree or the guard reports that the reference did not run.
// The ids carry no `/`: criterion 0.8.2 substitutes `_` for `/` when it names
// the directory under `target/criterion`, and a slash would make the id in the
// source and the key in the baseline disagree.
const REFERENCE_ID: &str = "calibration_fnv_64k";

/// One FNV-1a 64-bit pass over `bytes`.
///
/// Written here rather than pulled from `rustc-hash` deliberately: the
/// reference must not change when a dependency changes, or a baseline recorded
/// before an upgrade would describe a different computation.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Benchmarks the fixed-work reference loop.
///
/// 64 KiB is large enough to defeat a hot L1 cache and small enough that one
/// iteration is a few microseconds, so criterion can take its samples quickly
/// on a slow CI runner.
fn bench_reference(c: &mut Criterion) {
    let buffer = vec![0xa5_u8; 64 * 1024];
    let bytes = buffer.as_slice();
    c.bench_function(REFERENCE_ID, |b| {
        b.iter(|| black_box(fnv1a(black_box(bytes))));
    });
}

/// Benchmarks a fixed sort of fixed input.
///
/// Not the reference (the guard uses [`REFERENCE_ID`]): a second, differently
/// shaped measurement makes a machine whose memory subsystem rather than its
/// ALU has changed visible in the recorded baseline, so a later surprise can
/// be told apart from a reference bench that was simply re-measured.
fn bench_sort(c: &mut Criterion) {
    let mut source = vec![0_u64; 4096];
    for (i, slot) in source.iter_mut().enumerate() {
        *slot = (i as u64).wrapping_mul(2_654_435_761).rotate_left(7);
    }
    c.bench_function("calibration_sort_4096", |b| {
        b.iter(|| {
            let mut data = black_box(source.clone());
            data.sort_unstable();
            data
        });
    });
}

criterion_group!(benches, bench_reference, bench_sort);
criterion_main!(benches);

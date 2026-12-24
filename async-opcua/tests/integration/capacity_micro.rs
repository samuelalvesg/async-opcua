//! Micro benchmark of the capacity loop alone, on items with the size of the real
//! `CreateMonitoredItem` (only its status field is read and written by the loop).
//! Run with `cargo test --release -p async-opcua --test integration_tests capacity_micro -- --ignored --nocapture`.

use std::{
    hint::black_box,
    mem::size_of,
    time::Instant,
};

use opcua::{server::CreateMonitoredItem, types::StatusCode};

#[repr(align(8))]
struct Mock {
    status: StatusCode,
    _pad: [u8; size_of::<CreateMonitoredItem>() - 8],
}

impl Mock {
    #[inline]
    fn is_pending(&self) -> bool {
        self.status == StatusCode::BadNodeIdUnknown
    }
    #[inline]
    fn set_status(&mut self, s: StatusCode) {
        self.status = s;
    }
}

#[inline(never)]
fn v0(items: &mut [Mock], len: usize, max: usize, _remaining: usize) -> bool {
    black_box(max > 0 && max < len + items.len())
}

#[inline(never)]
fn v1(items: &mut [Mock], _len: usize, _max: usize, mut remaining: usize) {
    for item in items.iter_mut().filter(|i| i.is_pending()) {
        if remaining == 0 {
            item.set_status(StatusCode::BadTooManyMonitoredItems);
        } else {
            remaining -= 1;
        }
    }
}

#[inline(never)]
fn v2(items: &mut [Mock], _len: usize, _max: usize, mut remaining: usize) {
    for item in items {
        if !item.is_pending() {
            continue;
        }
        if remaining == 0 {
            item.set_status(StatusCode::BadTooManyMonitoredItems);
        } else {
            remaining -= 1;
        }
    }
}

#[inline(never)]
fn v3(items: &mut [Mock], len: usize, max: usize, remaining: usize) {
    if len.saturating_add(items.len()) > max {
        v1(items, len, max, remaining);
    }
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

#[test]
#[ignore]
fn capacity_micro() {
    assert_eq!(size_of::<Mock>(), size_of::<CreateMonitoredItem>());
    println!("size_of CreateMonitoredItem = {} bytes", size_of::<CreateMonitoredItem>());
    println!("batch,pending_pct,scenario,variant,ns_call,ns_item");
    let len = 1000usize;
    for &n in &[1usize, 10, 100, 1000, 10_000, 50_000] {
        for &pct in &[0u32, 50, 100] {
            let mut seed = 0x9e3779b97f4a7c15u64;
            let originals: Vec<bool> = (0..n)
                .map(|_| {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    pct == 100 || (pct == 50 && (seed >> 33) & 1 == 1)
                })
                .collect();
            let mut items: Vec<Mock> = originals
                .iter()
                .map(|&p| Mock {
                    status: if p { StatusCode::BadNodeIdUnknown } else { StatusCode::BadAttributeIdInvalid },
                    _pad: [0; size_of::<CreateMonitoredItem>() - 8],
                })
                .collect();
            let reset = |items: &mut [Mock]| {
                for (it, &p) in items.iter_mut().zip(&originals) {
                    it.status = if p { StatusCode::BadNodeIdUnknown } else { StatusCode::BadAttributeIdInvalid };
                }
            };
            let reps = (2_000_000 / n).max(1);
            // (scenario, max)
            for (scen, max) in [("all_fit", len + n), ("half_fit", len + n / 2), ("none_fit", len)] {
                let remaining = max.saturating_sub(len);
                let mut base = Vec::new();
                for _ in 0..21 {
                    let t = Instant::now();
                    for _ in 0..reps {
                        reset(black_box(&mut items));
                    }
                    base.push(t.elapsed().as_nanos() as f64 / reps as f64);
                }
                let base = median(base);
                for (name, f) in [
                    ("V1", v1 as fn(&mut [Mock], usize, usize, usize)),
                    ("V2", v2),
                    ("V3", v3),
                ] {
                    let mut s = Vec::new();
                    for _ in 0..21 {
                        let t = Instant::now();
                        for _ in 0..reps {
                            reset(black_box(&mut items));
                            f(black_box(&mut items), len, max, remaining);
                        }
                        s.push(t.elapsed().as_nanos() as f64 / reps as f64 - base);
                    }
                    let m = median(s).max(0.0);
                    println!("{n},{pct},{scen},{name},{m:.1},{:.3}", m / n as f64);
                }
                let mut s = Vec::new();
                for _ in 0..21 {
                    let t = Instant::now();
                    for _ in 0..reps {
                        black_box(v0(black_box(&mut items), len, max, remaining));
                    }
                    s.push(t.elapsed().as_nanos() as f64 / reps as f64);
                }
                let m = median(s);
                println!("{n},{pct},{scen},V0,{m:.1},{:.3}", m / n as f64);
            }
        }
    }
}

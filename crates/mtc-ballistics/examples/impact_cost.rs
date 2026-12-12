//! Time to find where a shell lands (`impact`, what the live landing prediction runs whenever the
//! readout changes), alone and with an obstacle check on every frame of the flight: a uniform grid
//! of 16 m cells over a 2 880 m map holding 24 000 boxes in clumps, each frame testing the boxes of
//! the 3 x 3 cells around the shell with a slab test.
//!   cargo run --release -p mtc-ballistics --example impact_cost
use std::cell::Cell;
use std::time::Instant;

use mtc_ballistics::{Projectile, impact};
use serde::Deserialize;

#[derive(Deserialize)]
struct Golden {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    projectile: Projectile,
}

const MAP_M: f64 = 2880.0;
const CELL_M: f64 = 16.0;

#[derive(Clone, Copy)]
struct Box3 {
    min: [f64; 3],
    max: [f64; 3],
}

/// A small deterministic generator, so runs compare.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn grid() -> (usize, Vec<Vec<Box3>>) {
    let n = (MAP_M / CELL_M) as usize;
    let mut cells = vec![Vec::new(); n * n];
    let mut rng = Lcg(7);
    // 400 clumps of 60 boxes (woods, villages), each box 1-15 m across and 3-25 m tall.
    for _ in 0..400 {
        let (cx, cz) = (rng.next() * MAP_M, rng.next() * MAP_M);
        for _ in 0..60 {
            let (x, z) = (cx + (rng.next() - 0.5) * 200.0, cz + (rng.next() - 0.5) * 200.0);
            let (w, h) = (1.0 + rng.next() * 14.0, 3.0 + rng.next() * 22.0);
            let b = Box3 { min: [x - w / 2.0, 0.0, z - w / 2.0], max: [x + w / 2.0, h, z + w / 2.0] };
            let (i, j) = ((x / CELL_M).clamp(0.0, (n - 1) as f64) as usize, (z / CELL_M).clamp(0.0, (n - 1) as f64) as usize);
            cells[j * n + i].push(b);
        }
    }
    (n, cells)
}

/// Whether the segment from `a` to `b` passes through `bx` (slab test).
fn hits(a: [f64; 3], b: [f64; 3], bx: &Box3) -> bool {
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for k in 0..3 {
        let d = b[k] - a[k];
        if d.abs() < 1e-12 {
            if a[k] < bx.min[k] || a[k] > bx.max[k] {
                return false;
            }
        } else {
            let (mut u, mut v) = ((bx.min[k] - a[k]) / d, (bx.max[k] - a[k]) / d);
            if u > v {
                std::mem::swap(&mut u, &mut v);
            }
            t0 = t0.max(u);
            t1 = t1.min(v);
            if t0 > t1 {
                return false;
            }
        }
    }
    true
}

fn main() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ballistics/golden.json");
    let golden: Golden = serde_json::from_str(&std::fs::read_to_string(path).expect("golden")).expect("parse");
    let (n, cells) = grid();
    let ground = |x: f64| 20.0 * (x / 300.0).sin();
    let (mut plain, mut checked, mut frames_seen) = (Vec::new(), Vec::new(), Vec::new());
    for case in &golden.cases {
        for elevation in [5.0, 20.0, 45.0, 65.0] {
            const REPEAT: u32 = 20;
            let started = Instant::now();
            for _ in 0..REPEAT {
                std::hint::black_box(impact(&case.projectile, elevation, ground));
            }
            plain.push(started.elapsed().as_secs_f64() * 1000.0 / f64::from(REPEAT));
            // The flight's line across the map: from one corner, diagonally.
            let (dx, dz) = (std::f64::consts::FRAC_1_SQRT_2, std::f64::consts::FRAC_1_SQRT_2);
            let started = Instant::now();
            let mut frames = 0u32;
            for _ in 0..REPEAT {
                let last = Cell::new((0.0f64, 0.0f64));
                let count = Cell::new(0u32);
                let found = Cell::new(false);
                let with_check = |x: f64| {
                    count.set(count.get() + 1);
                    let (x0, _) = last.get();
                    let (a, b) = ([x0 * dx, 1.0, x0 * dz], [x * dx, 1.0, x * dz]);
                    let (ci, cj) = ((b[0] / CELL_M) as isize, (b[2] / CELL_M) as isize);
                    for j in cj - 1..=cj + 1 {
                        for i in ci - 1..=ci + 1 {
                            if i >= 0 && j >= 0 && (i as usize) < n && (j as usize) < n {
                                for bx in &cells[j as usize * n + i as usize] {
                                    if hits(a, b, bx) {
                                        found.set(true);
                                    }
                                }
                            }
                        }
                    }
                    last.set((x, 0.0));
                    ground(x)
                };
                std::hint::black_box(impact(&case.projectile, elevation, with_check));
                std::hint::black_box(found.get());
                frames = count.get();
            }
            checked.push(started.elapsed().as_secs_f64() * 1000.0 / f64::from(REPEAT));
            frames_seen.push(f64::from(frames));
        }
    }
    let stats = |v: &mut Vec<f64>| {
        v.sort_by(f64::total_cmp);
        (v[v.len() / 2], v[v.len() * 95 / 100], v[v.len() - 1])
    };
    let (p50, p95, pmax) = stats(&mut plain);
    let (c50, c95, cmax) = stats(&mut checked);
    let (f50, f95, fmax) = stats(&mut frames_seen);
    let boxes: usize = cells.iter().map(Vec::len).sum();
    println!("{} flights ({} projectiles x 4 elevations), {boxes} boxes in {n}x{n} cells", plain.len(), golden.cases.len());
    println!("impact alone:          median {p50:.3} ms, p95 {p95:.3} ms, max {pmax:.3} ms");
    println!("with obstacle check:   median {c50:.3} ms, p95 {c95:.3} ms, max {cmax:.3} ms");
    println!("ground looks per flight: median {f50:.0}, p95 {f95:.0}, max {fmax:.0}");
}

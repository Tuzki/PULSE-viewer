mod precision;

use anyhow::{ensure, Context, Result};
use lru::LruCache;
use nalgebra::{DMatrix, DVector, DVectorView};
use std::num::NonZeroUsize;

pub(crate) fn norm_one(a: &DMatrix<f64>) -> f64 {
    a.column_iter()
        .map(|col| col.abs().sum())
        .fold(0.0, f64::max)
}

/// Scaling and squaring with the degree-13 diagonal Padé approximant
/// (Higham 2005). The norm is measured on the scaled generator.
pub(crate) fn expm(a: &DMatrix<f64>, dt: f64) -> Result<DMatrix<f64>> {
    const B: [f64; 14] = [
        64764752532480000.,
        32382376266240000.,
        7771770303897600.,
        1187353796428800.,
        129060195264000.,
        10559470521600.,
        670442572800.,
        33522128640.,
        1323241920.,
        40840800.,
        960960.,
        16380.,
        182.,
        1.,
    ];
    let norm = norm_one(a) * dt.abs();
    ensure!(norm.is_finite(), "nonfinite evolution matrix");
    let scale = (norm / 5.371_920_351_148_152).log2().ceil().max(0.) as i32;
    if scale >= 5 {
        return precision::expm(a, dt, scale, &B);
    }
    let a = a * (dt * 2.0f64.powi(-scale));
    let identity = DMatrix::identity(a.nrows(), a.ncols());
    let a2 = &a * &a;
    let a4 = &a2 * &a2;
    let a6 = &a4 * &a2;
    let u = a
        * (&a6 * (&a6 * B[13] + &a4 * B[11] + &a2 * B[9])
            + &a6 * B[7]
            + &a4 * B[5]
            + &a2 * B[3]
            + &identity * B[1]);
    let v = &a6 * (&a6 * B[12] + &a4 * B[10] + &a2 * B[8])
        + a6 * B[6]
        + a4 * B[4]
        + a2 * B[2]
        + &identity * B[0];
    let mut result = &identity + (&v - &u).lu().solve(&u).context("singular Padé system")? * 2.0;
    for _ in 0..scale {
        result = &result * &result;
    }
    ensure!(result.iter().all(|x| x.is_finite()), "evolution overflow");
    Ok(result)
}

pub(crate) struct Replay {
    propagators: LruCache<(usize, u64), DMatrix<f64>>,
    point: DVector<f64>,
    term: DVector<f64>,
    scratch: DVector<f64>,
}

impl Replay {
    pub fn new(n: usize) -> Self {
        // Bound the cached matrices to roughly 16 MiB per worker.
        let capacity = (2_097_152 / n / n).clamp(1, 1024);
        Self {
            propagators: LruCache::new(NonZeroUsize::new(capacity).unwrap()),
            point: DVector::zeros(n),
            term: DVector::zeros(n),
            scratch: DVector::zeros(n),
        }
    }

    pub fn step(&mut self, key: usize, a: &DMatrix<f64>, dt: f64) -> Result<&DMatrix<f64>> {
        let cache_key = (key, dt.to_bits());
        if !self.propagators.contains(&cache_key) {
            self.propagators.put(cache_key, expm(a, dt)?);
        }
        Ok(self.propagators.get(&cache_key).unwrap())
    }

    pub fn evolve(
        &mut self,
        key: usize,
        a: &DMatrix<f64>,
        norm: f64,
        dt: f64,
        seed: &[f64],
    ) -> Result<&[f64]> {
        let seed = DVectorView::from_slice(seed, seed.len());
        // The Taylor action is well conditioned for this small norm, and avoids
        // forming an N×N propagator for one-off (notably CSV) sample times.
        if norm * dt.abs() <= 0.125 {
            self.point.copy_from(&seed);
            self.term.copy_from(&seed);
            for degree in 1..=13 {
                self.scratch
                    .gemv(dt / f64::from(degree), a, &self.term, 0.0);
                self.point += &self.scratch;
                std::mem::swap(&mut self.term, &mut self.scratch);
                if self.term.amax() <= f64::EPSILON * self.point.amax() * 0.125 {
                    break;
                }
            }
        } else {
            let cache_key = (key, dt.to_bits());
            if !self.propagators.contains(&cache_key) {
                self.propagators.put(cache_key, expm(a, dt)?);
            }
            self.point
                .gemv(1.0, self.propagators.get(&cache_key).unwrap(), &seed, 0.0);
        }
        Ok(self.point.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_and_stiff_decay() {
        let rotation = DMatrix::from_row_slice(2, 2, &[0., -2., 2., 0.]);
        let evolved = expm(&rotation, 12.3).unwrap();
        assert!((evolved[(0, 0)] - 24.6f64.cos()).abs() < 1e-13);
        assert!((evolved[(1, 0)] - 24.6f64.sin()).abs() < 1e-13);
        let stiff = DMatrix::from_diagonal(&DVector::from_vec(vec![-1e6, 0.]));
        let evolved = expm(&stiff, 1.).unwrap();
        assert_eq!(evolved[(0, 0)], 0.);
        assert!((evolved[(1, 1)] - 1.).abs() < 1e-12);
    }
}

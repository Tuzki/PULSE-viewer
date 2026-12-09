//! Double-double Padé evaluation for stiff generators. Squaring a propagator
//! many times can amplify binary64 roundoff in slow modes by several orders
//! of magnitude. Carry the low half through the solve and all squarings.

use anyhow::{ensure, Result};
use nalgebra::DMatrix;
use std::ops::{Add, Div, Mul, Neg, Sub};

#[derive(Clone, Copy, Default)]
struct Dd {
    high: f64,
    low: f64,
}

impl Dd {
    fn new(high: f64) -> Self {
        Self { high, low: 0. }
    }

    fn sum(a: f64, b: f64) -> Self {
        let high = a + b;
        let recovered = high - a;
        let low = (a - (high - recovered)) + (b - recovered);
        Self { high, low }
    }
}

impl Add for Dd {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        let sum = Self::sum(self.high, rhs.high);
        Self::sum(sum.high, sum.low + self.low + rhs.low)
    }
}

impl Neg for Dd {
    type Output = Self;
    fn neg(self) -> Self {
        Self {
            high: -self.high,
            low: -self.low,
        }
    }
}

impl Sub for Dd {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        self + -rhs
    }
}

impl Mul for Dd {
    type Output = Self;
    fn mul(self, rhs: Self) -> Self {
        let product = self.high * rhs.high;
        let error =
            self.high.mul_add(rhs.high, -product) + self.high * rhs.low + self.low * rhs.high;
        Self::sum(product, error)
    }
}

impl Div for Dd {
    type Output = Self;
    fn div(self, rhs: Self) -> Self {
        let quotient = self.high / rhs.high;
        let remainder = self - rhs * Dd::new(quotient);
        Self::sum(quotient, (remainder.high + remainder.low) / rhs.high)
    }
}

struct Matrix {
    size: usize,
    values: Vec<Dd>,
}

impl Matrix {
    fn product(&self, other: &Self) -> Self {
        let n = self.size;
        let mut output = vec![Dd::default(); n * n];
        for col in 0..n {
            for k in 0..n {
                let rhs = other.values[col * n + k];
                if rhs.high == 0. {
                    continue;
                }
                for row in 0..n {
                    let at = col * n + row;
                    output[at] = output[at] + self.values[k * n + row] * rhs;
                }
            }
        }
        Self {
            size: n,
            values: output,
        }
    }

    fn combination(terms: [(&Self, f64); 3], diagonal: f64) -> Self {
        let [(a, ca), (b, cb), (c, cc)] = terms.map(|(a, b)| (a, Dd::new(b)));
        let n = a.size;
        let values = a
            .values
            .iter()
            .zip(&b.values)
            .zip(&c.values)
            .enumerate()
            .map(|(i, ((a, b), c))| {
                let value = *a * ca + *b * cb + *c * cc;
                if i % (n + 1) == 0 {
                    value + Dd::new(diagonal)
                } else {
                    value
                }
            })
            .collect();
        Self { size: n, values }
    }

    fn add(&mut self, other: &Self) {
        for (value, &term) in self.values.iter_mut().zip(&other.values) {
            *value = *value + term;
        }
    }

    fn solve(mut self, mut rhs: Self) -> Result<Self> {
        let n = self.size;
        let a = &mut self.values;
        let b = &mut rhs.values;
        for i in 0..n {
            let pivot = (i..n)
                .max_by(|&x, &y| a[i * n + x].high.abs().total_cmp(&a[i * n + y].high.abs()))
                .unwrap();
            ensure!(a[i * n + pivot].high != 0., "singular Padé system");
            if pivot != i {
                for col in 0..n {
                    a.swap(col * n + i, col * n + pivot);
                    b.swap(col * n + i, col * n + pivot);
                }
            }
            for row in i + 1..n {
                let factor = a[i * n + row] / a[i * n + i];
                if factor.high == 0. {
                    continue;
                }
                for col in i + 1..n {
                    a[col * n + row] = a[col * n + row] - factor * a[col * n + i];
                }
                for col in 0..n {
                    b[col * n + row] = b[col * n + row] - factor * b[col * n + i];
                }
            }
        }
        for col in 0..n {
            for i in (0..n).rev() {
                let mut value = b[col * n + i];
                for k in i + 1..n {
                    value = value - a[k * n + i] * b[col * n + k];
                }
                b[col * n + i] = value / a[i * n + i];
            }
        }
        Ok(rhs)
    }
}

pub(super) fn expm(a: &DMatrix<f64>, dt: f64, scale: i32, b: &[f64; 14]) -> Result<DMatrix<f64>> {
    let n = a.nrows();
    let step = Dd::new(dt * 2.0f64.powi(-scale));
    let a = Matrix {
        size: n,
        values: a.iter().map(|&x| Dd::new(x) * step).collect(),
    };
    let a2 = a.product(&a);
    let a4 = a2.product(&a2);
    let a6 = a4.product(&a2);
    let terms = |i| [(&a6, b[i + 4]), (&a4, b[i + 2]), (&a2, b[i])];
    let mut odd = Matrix::combination(terms(3), b[1]);
    odd.add(&a6.product(&Matrix::combination(terms(9), 0.)));
    let u = a.product(&odd);
    let mut v = Matrix::combination(terms(2), b[0]);
    v.add(&a6.product(&Matrix::combination(terms(8), 0.)));
    for (value, &u) in v.values.iter_mut().zip(&u.values) {
        *value = *value - u;
    }
    let mut result = v.solve(u)?;
    for (i, value) in result.values.iter_mut().enumerate() {
        *value = *value * Dd::new(2.);
        if i % (n + 1) == 0 {
            *value = *value + Dd::new(1.);
        }
    }
    for _ in 0..scale {
        result = result.product(&result);
    }
    ensure!(
        result.values.iter().all(|x| x.high.is_finite()),
        "evolution overflow"
    );
    Ok(DMatrix::from_iterator(
        n,
        n,
        result
            .values
            .into_iter()
            .map(|value| value.high + value.low),
    ))
}

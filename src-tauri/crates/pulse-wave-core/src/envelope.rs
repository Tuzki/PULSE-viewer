#[derive(Clone, Copy, Default)]
struct Extrema {
    min: usize,
    max: usize,
}

const BLOCK: usize = 64;

/// Block range-min/max indexes over a column. Each bucket keeps both extremum
/// indices, so the renderer sees their original order and timestamps.
#[derive(Default)]
pub(crate) struct Envelope {
    base: usize,
    tree: Vec<Extrema>,
}

impl Envelope {
    pub fn new(y: &[f64]) -> Self {
        let base = y.len().div_ceil(BLOCK).next_power_of_two();
        let mut tree = vec![Extrema::default(); base * 2];
        for (i, chunk) in y.chunks(BLOCK).enumerate() {
            tree[base + i] = Self::scan(y, i * BLOCK, i * BLOCK + chunk.len());
        }
        for i in (1..base).rev() {
            tree[i] = Self::merge(y, tree[2 * i], tree[2 * i + 1]);
        }
        Self { base, tree }
    }

    fn merge(y: &[f64], a: Extrema, b: Extrema) -> Extrema {
        Extrema {
            min: if y[a.min] < y[b.min] {
                a.min
            } else if y[b.min] < y[a.min] {
                b.min
            } else {
                a.min.min(b.min)
            },
            max: if y[a.max] > y[b.max] {
                a.max
            } else if y[b.max] > y[a.max] {
                b.max
            } else {
                a.max.min(b.max)
            },
        }
    }

    fn scan(y: &[f64], lo: usize, hi: usize) -> Extrema {
        let mut result = Extrema { min: lo, max: lo };
        for i in lo + 1..hi {
            if y[i] < y[result.min] {
                result.min = i;
            }
            if y[i] > y[result.max] {
                result.max = i;
            }
        }
        result
    }

    pub fn range(&self, y: &[f64], lo: usize, hi: usize) -> Option<[usize; 2]> {
        if lo >= hi {
            return None;
        }
        let first = lo.div_ceil(BLOCK);
        let end = hi / BLOCK;
        let result = if first >= end {
            Self::scan(y, lo, hi)
        } else {
            let mut result = Extrema { min: lo, max: lo };
            if lo < first * BLOCK {
                result = Self::scan(y, lo, first * BLOCK);
            }
            if end * BLOCK < hi {
                result = Self::merge(y, result, Self::scan(y, end * BLOCK, hi));
            }
            let (mut a, mut b) = (self.base + first, self.base + end);
            while a < b {
                if a % 2 == 1 {
                    result = Self::merge(y, result, self.tree[a]);
                    a += 1;
                }
                if b % 2 == 1 {
                    b -= 1;
                    result = Self::merge(y, result, self.tree[b]);
                }
                a /= 2;
                b /= 2;
            }
            result
        };
        Some([result.min.min(result.max), result.min.max(result.max)])
    }
}

pub(crate) fn buckets(start: f64, end: f64, width: usize) -> impl Iterator<Item = (f64, f64)> {
    (0..width).map(move |i| {
        let interpolate = |j| start + (end - start) * (j as f64 / width as f64);
        (
            interpolate(i),
            if i + 1 == width {
                end
            } else {
                interpolate(i + 1)
            },
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_index_preserves_spikes_and_ties() {
        let mut y = vec![0.; 510];
        y[311] = 18.;
        y[320] = -19.;
        y[402] = -19.;
        let e = Envelope::new(&y);
        assert_eq!(e.range(&y, 4, 481), Some([311, 320]));
        assert_eq!(e.range(&y, 312, 481), Some([312, 320]));
        assert_eq!(e.range(&y, 0, 44), Some([0, 0]));
        assert_eq!(e.range(&y, 4, 4), None);
    }
}

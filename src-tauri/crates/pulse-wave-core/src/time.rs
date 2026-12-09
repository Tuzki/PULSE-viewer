use ethnum::I256;

/// Signed fixed-point seconds with 128 fractional bits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct T128 {
    pub whole: i64,
    pub tick: u64,
    pub subtick: u64,
}

pub(crate) const TICK_SCALE: f64 = 1.0 / (1u128 << 127) as f64 / 2.0;

impl T128 {
    pub const ZERO: Self = Self {
        whole: 0,
        tick: 0,
        subtick: 0,
    };

    pub(crate) fn ticks(self) -> I256 {
        let fraction = ((self.tick as u128) << 64) | self.subtick as u128;
        I256::from_words(self.whole as i128, fraction as i128)
    }

    pub(crate) fn from_ticks(ticks: I256) -> Option<Self> {
        let (high, low) = ticks.into_words();
        Some(Self {
            whole: high.try_into().ok()?,
            tick: ((low as u128) >> 64) as u64,
            subtick: low as u64,
        })
    }

    pub fn from_seconds(seconds: f64) -> Option<Self> {
        if !seconds.is_finite() || seconds.abs() > (1u64 << 63) as f64 {
            return None;
        }
        let bits = seconds.to_bits();
        let exponent = ((bits >> 52) & 2047) as i32;
        if exponent == 0 {
            return Some(Self::ZERO);
        }
        let mantissa = (bits & ((1u64 << 52) - 1)) | (1u64 << 52);
        let shift = exponent - 1023 - 52 + 128;
        let ticks = if shift >= 0 {
            I256::from(mantissa) << shift as u32
        } else if shift >= -53 {
            let right = (-shift) as u32;
            let quotient = mantissa >> right;
            let remainder = mantissa & ((1u64 << right) - 1);
            let half = 1u64 << (right - 1);
            I256::from(
                quotient + u64::from(remainder > half || remainder == half && quotient & 1 != 0),
            )
        } else {
            I256::ZERO
        };
        Self::from_ticks(if seconds.is_sign_negative() {
            -ticks
        } else {
            ticks
        })
    }

    pub fn seconds(self) -> f64 {
        self.ticks().as_f64() * TICK_SCALE
    }

    pub(crate) fn parse(words: [String; 3]) -> anyhow::Result<Self> {
        Ok(Self {
            whole: words[0].parse()?,
            tick: words[1].parse()?,
            subtick: words[2].parse()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seconds_and_exact_wrap() {
        for value in [-401.123, -0.000_008, 0.0, 0.007, 0.3, 12.5] {
            assert_eq!(T128::from_seconds(value).unwrap().seconds(), value);
        }
        let start = T128 {
            whole: 0,
            tick: 3,
            subtick: u64::MAX,
        };
        let after = T128 {
            whole: 0,
            tick: 4,
            subtick: 1,
        };
        assert_eq!(after.ticks() - start.ticks(), I256::from(2));
        assert_eq!(T128::from_ticks(start.ticks() + 2).unwrap(), after);
    }
}

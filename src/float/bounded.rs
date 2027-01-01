//! Logic concerning ranges of numbers corresponding to IEEE 754 floats.

use super::{
    DecomposedFloat, Rounding, RoundingMode,
    biguint::POW10,
    ceil_log10_estimate, round,
    ryu::{RyuInt, RyuMultiplier},
};

/// Mantissa together with exclusive boundaries on the rounding range of the corresponding floating-point value.
#[derive(Debug, PartialEq)]
pub(super) struct BoundedMantissa {
    // Fields are public for test-only methods in the corresponding module
    pub(super) mantissa: u64,
    /// How was the mantissa rounded to arrive at the `u64` precision?
    pub(super) rounding: Rounding,
    pub(super) lo: u64,
    pub(super) hi: u64,
}

impl BoundedMantissa {
    /// Technically, we don't need `mantissa` at all; we just need to find the maximum integer `k >= 0`
    /// for which there exists integer `m: lo < m * 10**k < hi`. However, most of impls (Rust included)
    /// prefer representations closer to the real value (`m * 10**k ≈ mantissa`).
    pub(super) const fn shorten(self) -> u64 {
        let Self {
            mut lo,
            mut hi,
            mantissa,
            rounding,
        } = self;
        debug_assert!(lo < mantissa && mantissa < hi);

        let mut hi_is_exact = true;
        let mut trimmed_digits = 0;
        loop {
            let next_lo = lo / 10;
            hi_is_exact = hi_is_exact && hi % 10 == 0; // Updated before `hi` is updated!
            let next_hi = hi / 10;

            if next_lo == next_hi || (next_lo + 1 == next_hi && hi_is_exact) {
                let mut rounded = if trimmed_digits == 0 {
                    return mantissa;
                } else {
                    round::<false>(mantissa, rounding, POW10[trimmed_digits])
                };
                if rounded == lo {
                    rounded += 1;
                }
                return rounded;
            }

            (lo, hi) = (next_lo, next_hi);
            trimmed_digits += 1;
        }
        // Because `lo + 1 < hi`, the full digit representation of `(lo + hi)/2` always fits.
    }
}

impl DecomposedFloat {
    /// Returns a bounded mantissa and the final base-10 exponent for the value.
    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // doesn't happen
    pub(super) const fn ryu_bounds(&self) -> (BoundedMantissa, i16) {
        let mut exp = ceil_log10_estimate(self.mantissa, self.exponent);
        let q = exp - RyuInt::ACCURATE_DIGITS as i16;
        let multiplier = RyuMultiplier::new(self.exponent - q, -q);

        // Since `self.mantissa < 2**53`, multiplying it by 4 cannot overflow.
        let lo = if self.is_min_mantissa {
            multiplier.mul(4 * self.mantissa - 1, -2, RoundingMode::Floor)
        } else {
            multiplier.mul(2 * self.mantissa - 1, -1, RoundingMode::Floor)
        };
        let (mut lo, lo_rounding) = lo.unwrap();
        if matches!(lo_rounding, Rounding::Exact) && self.mantissa % 2 == 0 {
            // The low boundary is exact and should be included per IEEE 754. Offset by 1 to arrive
            // at the exclusive boundary.
            lo -= 1;
        }

        let hi = multiplier.mul(2 * self.mantissa + 1, -1, RoundingMode::Ceil);
        // `hi` can overflow `u64`. In this case, we can use `u64::MAX` since `round(value, digits) < hi`
        // would trivially hold for all LHS values.
        let (mut hi, hi_rounding) = match hi {
            Some(value_and_rounding) => value_and_rounding,
            None => (u64::MAX, Rounding::RoundedDown),
        };
        if matches!(hi_rounding, Rounding::Exact) && self.mantissa % 2 == 0 {
            hi += 1; // Exclude the exact upper bound
        }

        let (mantissa, rounding) = multiplier
            .mul(self.mantissa, 0, RoundingMode::Round)
            .unwrap();

        // The shortened mantissa will be computed relative to the `hi` base-10 exponent, which may exceed
        // the base-10 exponent of `mantissa`. E.g., for the `f64` subnormal with mantissa=2:
        //
        //   mantissa =  9881312916824930884,
        //   hi       = 12351641146031163605,
        //
        // so the returned short mantissa (1) has to have +1 exponent.
        if hi < POW10[RyuInt::ACCURATE_DIGITS] {
            // See `Self::to_ryu_parts()` for an explanation why this works
            exp -= 1;
        } else if hi > POW10[RyuInt::ACCURATE_DIGITS + 1] {
            exp += 1;
        }

        let bounded = BoundedMantissa {
            mantissa,
            rounding,
            lo,
            hi,
        };
        (bounded, exp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computing_ryu_bounds() {
        let dec = DecomposedFloat::from_f64(9.561_302_852_325_94e198);
        let (bounds, exp) = dec.ryu_bounds();
        assert_eq!(exp, 198);
        let short = bounds.shorten();
        assert_eq!(short, 956_130_285_232_594);

        let dec = DecomposedFloat::from_f64(1.149_583_513_714_581_6e21);
        let (bounds, exp) = dec.ryu_bounds();
        assert_eq!(exp, 21);
        assert_eq!(
            bounds,
            BoundedMantissa {
                mantissa: 1_149_583_513_714_581_570,
                rounding: Rounding::RoundedUp,
                lo: 1_149_583_513_714_581_503,
                hi: 1_149_583_513_714_581_636,
            }
        );

        let dec = DecomposedFloat::from_f64(9.160_789_920_761_692e20);
        let (bounds, exp) = dec.ryu_bounds();
        assert_eq!(exp, 20);
        assert_eq!(
            bounds,
            BoundedMantissa {
                mantissa: 916_078_992_076_169_150,
                rounding: Rounding::RoundedDown,
                lo: 916_078_992_076_169_084,
                hi: 916_078_992_076_169_216,
            }
        );
    }
}

#[cfg(test)]
mod prop_tests {
    use core::{cmp, num::FpCategory};

    use proptest::prelude::*;

    use super::*;

    proptest! {
        #[test]
        fn ryu_mantissa_is_accurate(value: f64) {
            if !matches!(value.classify(), FpCategory::Normal | FpCategory::Subnormal) {
                return Ok(());
            }

            let dec = DecomposedFloat::from_f64(value);
            let (mut ryu_bounds, _) = dec.ryu_bounds();
            let mut big_bounds = dec.to_base10().scale_and_get_range(&dec);
            match ryu_bounds.mantissa.cmp(&big_bounds.mantissa) {
                cmp::Ordering::Less => big_bounds.scale_down(),
                cmp::Ordering::Greater => {
                    // `big_bounds` may contain fewer digits than requested for exactly expressed numbers
                    while ryu_bounds.mantissa > big_bounds.mantissa {
                        ryu_bounds.scale_down();
                    }
                }
                cmp::Ordering::Equal => { /* do nothing */ }
            }

            prop_assert_eq!(ryu_bounds, big_bounds);
        }
    }
}

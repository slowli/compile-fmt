//! Ryu-powered conversion logic.

use super::{
    DecomposedFloat, Rounding, RoundingMode,
    biguint::POW10,
    ceil_log10_estimate,
    parts::Parts,
    round,
    ryu::{RyuInt, RyuMultiplier},
};

impl DecomposedFloat {
    /// Computes the approximation with the specified number of decimal digits. More precisely,
    /// if `self = m * 2**k`, this method computes
    ///
    /// ```text
    /// m * 2**k / 10**q
    /// ```
    ///
    /// where `q = ceil(log10(m * 2**k)) - digits`.
    ///
    /// # Important!
    ///
    /// We use an integer arithmetic approximation for `ceil(log10(_))` which can undervalue by 1;
    /// i.e., the returned value will contain either `digits` or `digits + 1` decimal digits.
    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // doesn't happen
    const fn to_ryu(self, digits: usize) -> (u64, Rounding, i16) {
        assert!(digits <= RyuInt::ACCURATE_DIGITS);

        let exp = ceil_log10_estimate(self.mantissa, self.exponent);
        let q = exp - digits as i16;
        // m * 2**k / 10**q = m * 2**(k-q) * 5**-q.
        let multiplier = RyuMultiplier::new(self.exponent - q, -q);
        let (mantissa, rounding) = multiplier
            .mul(self.mantissa, 0, RoundingMode::Round)
            .unwrap();
        (mantissa, rounding, exp)
    }

    /// Creates [`Parts`] ready for formatting.
    pub(super) const fn to_ryu_parts(self, precision: usize) -> Parts {
        let (mut mantissa, rounding, mut exp) = self.to_ryu(precision + 1);
        debug_assert!(mantissa >= POW10[precision]);
        // We can reach `POW10[precision + 2]` as a result of rounding up. This is handled gracefully below.
        debug_assert!(mantissa <= POW10[precision + 2]);

        if mantissa >= POW10[precision + 1] {
            mantissa = round::<true>(mantissa, rounding, 10);
        } else {
            // We compare `self / 10**q` to `10**digits`, which is equivalent to comparing
            // `self` to `10**(digits + q) = 10**exp`. If `self < 10**exp`, then `exp` is
            // an accurate estimate of `ceil(log10(v))`; otherwise, `ceil(log10(v)) = exp + 1`.
            // The decimal exponent is `ceil(log10(v)) - 1`; hence, we need to correct `exp`
            // iff `self / 10**q < 10**digits`.
            exp -= 1;
        }
        debug_assert!(mantissa <= POW10[precision + 1]);
        if mantissa == POW10[precision + 1] {
            // Can happen by rounding up on the previous step. Since we know the value exactly,
            // rounding is as simple as dropping an extra '0'.
            mantissa = POW10[precision];
            // Since we've dropped a *significant* zero, we must correct the exponent.
            exp += 1;
        }

        Parts {
            is_negative: self.is_negative,
            mantissa,
            exponent: exp,
        }
    }

    /// Returns the mantissa and decimal exponent for the shortest representation of `self`.
    pub(super) const fn shortest_parts(&self) -> Parts {
        let (mantissa, exponent) = if self.mantissa == 0 {
            // Zeros cannot use general range logic, but it's not necessary anyway.
            (0, 0)
        } else {
            let (bounded_mantissa, mut exponent) = self.ryu_bounds();
            let mut mantissa = bounded_mantissa.shorten();
            debug_assert!(mantissa > 0);

            // Usually, the shortened mantissa cannot end with zeros because then it would be shortened further.
            // The only case when it ends with zeros is if was rounded up (e.g., 9.87 -> 10); i.e., zeros are significant
            // and their reduction must increase `exponent` correspondingly.
            while mantissa % 10 == 0 {
                mantissa /= 10;
                exponent += 1;
            }
            (mantissa, exponent)
        };

        Parts {
            is_negative: self.is_negative,
            mantissa,
            exponent,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::float::testonly::{check_range, subnormal};

    #[test]
    fn converting_to_ryu() {
        let dec = DecomposedFloat::from_f64(1.234_567e3);
        let (rounded, rounding, exp) = dec.to_ryu(17);
        assert_eq!(exp, 3);
        assert_eq!(rounded, 123_456_700_000_000_001);
        assert_eq!(rounding, Rounding::RoundedUp);

        let dec = DecomposedFloat::from_f64(9.876_543_21e-33);
        let (rounded, rounding, exp) = dec.to_ryu(17);
        assert_eq!(exp, -32);
        assert_eq!(rounded, 98_765_432_100_000_002);
        assert_eq!(rounding, Rounding::RoundedUp);

        let dec = DecomposedFloat::from_f64(8.084_069_730_840_134e71);
        let (rounded, rounding, exp) = dec.to_ryu(17);
        assert_eq!(exp, 71);
        assert_eq!(rounded, 808_406_973_084_013_437);
        assert_eq!(rounding, Rounding::RoundedDown);

        let dec = DecomposedFloat::from_f64(8_334_639_371_270.328);
        let (rounded, rounding, exp) = dec.to_ryu(17);
        assert_eq!(exp, 12);
        assert_eq!(rounded, 833_463_937_127_032_812);
        assert_eq!(rounding, Rounding::RoundedDown);

        let dec = DecomposedFloat::from_f64(1.599_382_191_041_810_2e16);
        let (rounded, rounding, exp) = dec.to_ryu(17);
        assert_eq!(exp, 16);
        assert_eq!(rounded, 159_938_219_104_181_020);
        assert_eq!(rounding, Rounding::Exact);

        let dec = DecomposedFloat::from_f64(365_908_254_680_066.56);
        let (rounded, rounding, exp) = dec.to_ryu(17);
        assert_eq!(exp, 14);
        assert_eq!(rounded, 365_908_254_680_066_562); // The exact mantissa is 3659082546800665625
        assert_eq!(rounding, Rounding::RoundedDown);
    }

    #[test]
    fn converting_to_ryu_parts() {
        let dec = DecomposedFloat::from_f64(1.234_567e3);
        let parts = dec.to_ryu_parts(16);
        assert_eq!(
            parts,
            Parts {
                is_negative: false,
                mantissa: 12_345_670_000_000_000,
                exponent: 3,
            }
        );

        let dec = DecomposedFloat::from_f64(9.876_543_21e-33);
        let parts = dec.to_ryu_parts(16);
        assert_eq!(
            parts,
            Parts {
                is_negative: false,
                mantissa: 98_765_432_100_000_002,
                exponent: -33,
            }
        );

        let parts = dec.to_ryu_parts(10);
        assert_eq!(
            parts,
            Parts {
                is_negative: false,
                mantissa: 98_765_432_100,
                exponent: -33,
            }
        );

        let parts = dec.to_ryu_parts(2);
        assert_eq!(
            parts,
            Parts {
                is_negative: false,
                mantissa: 988,
                exponent: -33,
            }
        );

        let parts = dec.to_ryu_parts(0);
        assert_eq!(
            parts,
            Parts {
                is_negative: false,
                mantissa: 1,
                exponent: -32,
            }
        );

        let dec = DecomposedFloat::from_f64(9.561_302_852_325_94e198);
        let parts = dec.to_ryu_parts(0);
        assert_eq!(
            parts,
            Parts {
                is_negative: false,
                mantissa: 1,
                exponent: 199,
            }
        );

        let dec = DecomposedFloat::from_f64(-1_985_972_546_685_468.5);
        let parts = dec.to_ryu_parts(15);
        assert_eq!(
            parts,
            Parts {
                is_negative: true,
                mantissa: 1_985_972_546_685_468,
                exponent: 15,
            }
        );

        let dec = DecomposedFloat::from_f64(-694_740_261_748_500.0);
        let parts = dec.to_ryu_parts(11);
        assert_eq!(
            parts,
            Parts {
                is_negative: true,
                mantissa: 694_740_261_748,
                exponent: 14,
            }
        );
    }

    #[test]
    fn ryu_parts_with_max_mantissa() {
        let dec = DecomposedFloat::from_f64(-9.964_716_970_612_693e145);
        let parts = dec.to_ryu_parts(0);
        assert_eq!(
            parts,
            Parts {
                is_negative: true,
                mantissa: 1,
                exponent: 146,
            }
        );
    }

    fn shortest_mantissa(value: f64) -> u64 {
        let value = DecomposedFloat::from_f64(value);
        let mut value_base10 = value.to_base10();
        let bounded_mantissa = value_base10.scale_and_get_range(&value);
        let big = bounded_mantissa.shorten();
        let ryu = value.ryu_bounds().0.shorten();
        assert_eq!(big, ryu);
        ryu
    }

    #[test]
    fn shortest_number_for_smallest_subnormals() {
        let value = subnormal(1);
        assert_eq!(format!("{value:e}"), "5e-324");
        assert_eq!(shortest_mantissa(value), 5);
        check_range(&DecomposedFloat::from_f64(value)).unwrap();

        let value = subnormal(2);
        assert_eq!(format!("{value:e}"), "1e-323");
        assert_eq!(shortest_mantissa(value), 1);
        check_range(&DecomposedFloat::from_f64(value)).unwrap();

        let value = subnormal(3);
        assert_eq!(format!("{value:e}"), "1.5e-323");
        assert_eq!(shortest_mantissa(value), 15);
        check_range(&DecomposedFloat::from_f64(value)).unwrap();

        let value = subnormal(4);
        assert_eq!(format!("{value:e}"), "2e-323");
        assert_eq!(shortest_mantissa(value), 2);
        check_range(&DecomposedFloat::from_f64(value)).unwrap();

        let value = subnormal(10);
        assert_eq!(format!("{value:e}"), "5e-323");
        assert_eq!(shortest_mantissa(value), 5);
        check_range(&DecomposedFloat::from_f64(value)).unwrap();

        let value = subnormal(100);
        assert_eq!(format!("{value:e}"), "4.94e-322");
        assert_eq!(shortest_mantissa(value), 494);
        check_range(&DecomposedFloat::from_f64(value)).unwrap();

        let value = subnormal(12345);
        assert_eq!(format!("{value:e}"), "6.099e-320");
        assert_eq!(shortest_mantissa(value), 6099);
        check_range(&DecomposedFloat::from_f64(value)).unwrap();

        let value = subnormal(123_456_789);
        assert_eq!(format!("{value:e}"), "6.0995758e-316");
        assert_eq!(shortest_mantissa(value), 60_995_758);
        check_range(&DecomposedFloat::from_f64(value)).unwrap();
    }

    #[test]
    fn shortest_number_for_normals() {
        assert_eq!(shortest_mantissa(1.0), 1);
        check_range(&DecomposedFloat::from_f64(1.0)).unwrap();

        assert_eq!(
            shortest_mantissa(1.000_000_000_000_001),
            1_000_000_000_000_001
        );
        check_range(&DecomposedFloat::from_f64(1.000_000_000_000_001)).unwrap();

        assert_eq!(
            shortest_mantissa(1.000_000_000_000_000_4),
            10_000_000_000_000_004
        );
        check_range(&DecomposedFloat::from_f64(1.000_000_000_000_000_4)).unwrap();

        assert_eq!(shortest_mantissa(1.234_567e-9), 1_234_567);
        check_range(&DecomposedFloat::from_f64(1.234_567e-9)).unwrap();

        assert_eq!(shortest_mantissa(1e15), 1);
        check_range(&DecomposedFloat::from_f64(1e15)).unwrap();

        assert_eq!(shortest_mantissa(1e16), 1);
        check_range(&DecomposedFloat::from_f64(1e16)).unwrap();

        assert_eq!(shortest_mantissa(1.234_5e300), 12_345);
        check_range(&DecomposedFloat::from_f64(1.234_5e300)).unwrap();
    }
}

#[cfg(test)]
mod prop_tests {
    use core::num::FpCategory;

    use proptest::prelude::*;

    use super::*;
    use crate::CompileArgs;

    proptest! {
        #[test]
        fn ryu_conversion_is_accurate(value: f64) {
            if !matches!(value.classify(), FpCategory::Normal | FpCategory::Subnormal) {
                return Ok(());
            }

            let dec = DecomposedFloat::from_f64(value);
            let (rounded, ..) = dec.to_ryu(17);
            prop_assert!(rounded >= POW10[16], "{rounded}");
            prop_assert!(rounded < POW10[18], "{rounded}");

            let actual_digits = if rounded >= POW10[17] {
                18
            } else {
                17
            };

            let mut base10 = dec.to_base10();
            let (_, rounding) = base10.round(actual_digits);
            let mut precise = base10.mantissa.as_u64();
            // The rounded value can contain +1 digit compared to the requested amount
            if precise > POW10[actual_digits] {
                let should_round_up = match rounding {
                    Rounding::RoundedUp => precise % 10 > 5,
                    Rounding::RoundedDown => precise % 10 >= 5,
                    // Round ties to even in the same way Ryu rounding works
                    Rounding::Exact => precise % 10 > 5
                        || (precise % 10 == 5 && (precise / 10) % 2 == 1)
                };
                precise /= 10;
                if should_round_up {
                    precise += 1;
                }
            } else if precise < POW10[actual_digits - 1] {
                // The rounded value may contain *less* digits than the requested amount
                // if it's an exact value.
                prop_assert_eq!(rounding, Rounding::Exact);
                while precise < POW10[actual_digits - 1] {
                    precise *= 10;
                }
            }

            prop_assert_eq!(rounded, precise);
        }

        #[test]
        fn ryu_conversion_to_parts_is_accurate(value: f64, precision in 0_usize..=17) {
            if !matches!(value.classify(), FpCategory::Normal | FpCategory::Subnormal) {
                return Ok(());
            }

            let dec = DecomposedFloat::from_f64(value);
            let parts = dec.to_ryu_parts(precision);
            prop_assert!(parts.mantissa >= POW10[precision], "{parts:?}");
            prop_assert!(parts.mantissa < POW10[precision + 1], "{parts:?}");

            let mut args = CompileArgs::<128>::new();
            parts.format_exp(&mut args.as_mut());
            let expected = format!("{value:.precision$e}");
            prop_assert_eq!(args.as_str(), expected);
        }

        #[test]
        fn ryu_shortest_parts_are_accurate(value: f64) {
            if !matches!(value.classify(), FpCategory::Normal | FpCategory::Subnormal) {
                return Ok(());
            }

            let dec = DecomposedFloat::from_f64(value);
            let ryu_parts = dec.shortest_parts();
            let big_parts = dec.to_base10().shortest_parts(&dec);
            prop_assert_eq!(ryu_parts, big_parts);
        }
    }
}

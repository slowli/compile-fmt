//! Floating-point decoding logic.

use super::{
    DecomposedFloat, FloatFormat, FloatFormatInner, Parts, Rounding, RoundingMode, biguint::POW10,
    ceil_log10_estimate, round, ryu::RyuInt,
};
use crate::{CompileArgsMut, float::ryu::RyuMultiplier};

impl CompileArgsMut<'_> {
    const fn write_exp_zero(&mut self, is_negative: bool, precision: usize) {
        if is_negative {
            self.write_char('-');
        }
        self.write_char('0');
        if precision > 0 {
            self.write_char('.');
        }

        let mut i = 0;
        while i < precision {
            self.write_char('0');
            i += 1;
        }

        self.write_str_bytes(b"e0");
    }
}

impl DecomposedFloat {
    #[allow(clippy::cast_possible_truncation)]
    pub(super) const fn from_f32(value: f32) -> Self {
        const SIGN_MASK: u32 = 1 << 31;
        const FRACTION_MASK: u32 = (1 << 23) - 1;
        const EXPONENT_MASK: u32 = 0xff << 23;

        assert!(!value.is_nan() && value.is_finite());

        let bits = value.to_bits();
        let is_negative = bits & SIGN_MASK != 0;
        let exponent = ((bits & EXPONENT_MASK) >> 23) as i16 - 127;
        let mut exponent = exponent - 23;
        let mut mantissa = bits & FRACTION_MASK;
        let is_min_mantissa;
        if value.is_normal() {
            is_min_mantissa = mantissa == 0;
            mantissa += 1 << 23;
        } else {
            is_min_mantissa = false;
            // Subnormal value; need to increase the exponent by 1 as per IEEE 754 spec
            exponent += 1;
        }
        // At this point: abs(value) == 2 ** exponent * mantissa

        if mantissa == 0 {
            // Special case for zeros
            return Self {
                is_negative,
                mantissa: 0,
                is_min_mantissa,
                exponent: 0,
            };
        }

        Self {
            is_negative,
            mantissa: mantissa as u64,
            is_min_mantissa,
            exponent,
        }
    }

    #[allow(clippy::cast_possible_truncation)]
    pub(super) const fn from_f64(value: f64) -> Self {
        const SIGN_MASK: u64 = 1 << 63;
        const FRACTION_MASK: u64 = (1 << 52) - 1;
        const EXPONENT_MASK: u64 = 0x7ff << 52;

        assert!(!value.is_nan() && value.is_finite());

        let bits = value.to_bits();
        let is_negative = bits & SIGN_MASK != 0;
        let exponent = ((bits & EXPONENT_MASK) >> 52) as i16 - 1_023;
        let mut exponent = exponent - 52;
        let mut mantissa = bits & FRACTION_MASK;
        let is_min_mantissa;
        if value.is_normal() {
            is_min_mantissa = mantissa == 0;
            mantissa += 1 << 52;
        } else {
            is_min_mantissa = false;
            // Subnormal value; need to increase the exponent by 1 as per IEEE 754 spec
            exponent += 1;
        }
        // At this point: abs(value) == 2 ** exponent * mantissa

        if mantissa == 0 {
            // Special case for zeros
            return Self {
                is_negative,
                mantissa,
                is_min_mantissa,
                exponent: 0,
            };
        }

        Self {
            is_negative,
            mantissa,
            is_min_mantissa,
            exponent,
        }
    }

    #[cfg(test)]
    pub(super) fn mantissa(&self) -> u64 {
        self.mantissa
    }

    #[cfg(test)]
    pub(super) fn exponent(&self) -> i16 {
        self.exponent
    }

    #[allow(clippy::cast_possible_truncation)] // doesn't happen
    pub(super) const fn reduced(&self) -> Self {
        let Self {
            mut mantissa,
            mut exponent,
            ..
        } = *self;
        if mantissa != 0 {
            let trailing_zeros = mantissa.trailing_zeros() as i16;
            exponent += trailing_zeros;
            mantissa >>= trailing_zeros;
        }
        Self {
            mantissa,
            is_min_mantissa: self.is_min_mantissa,
            exponent,
            is_negative: self.is_negative,
        }
    }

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

    pub(super) const fn format(&self, args: &mut CompileArgsMut<'_>, fmt: FloatFormat) {
        match fmt.inner {
            FloatFormatInner::Debug => self.format_debug(args),
            FloatFormatInner::Exp(None) => self.format_exponential_shortest(args),
            FloatFormatInner::Exp(Some(precision)) => self.format_exponential(args, precision),
        }
    }

    pub(super) const fn format_exponential(&self, args: &mut CompileArgsMut<'_>, precision: usize) {
        if self.mantissa == 0 {
            // Zeros require special handling.
            args.write_exp_zero(self.is_negative, precision);
            return;
        }

        let reduced = self.reduced();
        if precision >= RyuInt::ACCURATE_DIGITS {
            reduced.to_base10().format_exponential(args, precision);
        } else {
            self.to_ryu_parts(precision).format_exp(args)
        }
    }

    /// Creates [`Parts`] ready for formatting.
    const fn to_ryu_parts(self, precision: usize) -> Parts {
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
    const fn shortest_parts(&self) -> Parts {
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

    pub(super) const fn format_exponential_shortest(&self, args: &mut CompileArgsMut<'_>) {
        self.shortest_parts().format_exp(args);
    }

    pub(super) const fn format_debug(&self, args: &mut CompileArgsMut<'_>) {
        let shortest = self.shortest_parts();
        if shortest.exponent < -4 || shortest.exponent > 15 {
            shortest.format_exp(args);
        } else {
            shortest.format_common(args);
        }
    }
}

impl Parts {
    /// Formats this value in the exponential format.
    const fn format_exp(&self, args: &mut CompileArgsMut<'_>) {
        if self.is_negative {
            args.write_char('-');
        }

        let start_pos = *args.len;
        if self.mantissa >= 10 {
            args.write_char('.');
        }
        args.write_u128_generic(self.mantissa as u128, None);
        if self.mantissa >= 10 {
            // Put '.' into the correct place.
            args.buffer.swap(start_pos, start_pos + 1);
        }

        args.write_char('e');
        args.write_i128(self.exponent as i128);
    }

    /// Formats this value in the common format.
    #[allow(clippy::cast_sign_loss)]
    const fn format_common(&self, args: &mut CompileArgsMut<'_>) {
        if self.is_negative {
            args.write_char('-');
        }

        let decimal_dot_pos = if self.exponent < 0 {
            args.write_str_bytes(b"0.");
            let mut i = self.exponent + 1;
            while i < 0 {
                args.write_char('0');
                i += 1;
            }
            None
        } else {
            Some(self.exponent as usize + 1)
        };

        let start_pos = *args.len;
        args.write_u128_generic(self.mantissa as u128, None);
        if let Some(pos) = decimal_dot_pos {
            // Pad with trailing zeros if necessary
            while *args.len < start_pos + pos {
                args.write_char('0');
            }
            args.insert_byte(b'.', start_pos + pos);
        }

        if args.buffer[*args.len - 1] == b'.' {
            args.write_char('0');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CompileArgs,
        float::testonly::{check_range, subnormal},
    };

    #[test]
    fn decomposing_f32() {
        let value = DecomposedFloat::from_f32(1.0);
        assert!(!value.is_negative);
        assert_eq!(value.mantissa, 1 << 23);
        assert_eq!(value.exponent, -23);
        let reduced = value.reduced();
        assert_eq!(reduced.mantissa, 1);
        assert_eq!(reduced.exponent, 0);

        let value = DecomposedFloat::from_f32(1.5).reduced();
        assert!(!value.is_negative);
        assert_eq!(value.mantissa, 3);
        assert_eq!(value.exponent, -1);

        let value = DecomposedFloat::from_f32(128.0).reduced();
        assert!(!value.is_negative);
        assert_eq!(value.mantissa, 1);
        assert_eq!(value.exponent, 7);
    }

    #[test]
    fn decomposing_f64() {
        let value = DecomposedFloat::from_f64(0.0);
        assert!(!value.is_negative);
        assert_eq!(value.mantissa, 0);
        assert_eq!(value.exponent, 0);

        let value = DecomposedFloat::from_f64(1.0);
        assert!(!value.is_negative);
        assert_eq!(value.mantissa, 1 << 52);
        assert_eq!(value.exponent, -52);
        let reduced = value.reduced();
        assert_eq!(reduced.mantissa, 1);
        assert_eq!(reduced.exponent, 0);

        let value = DecomposedFloat::from_f64(1.5).reduced();
        assert!(!value.is_negative);
        assert_eq!(value.mantissa, 3);
        assert_eq!(value.exponent, -1);

        let value = DecomposedFloat::from_f64(128.0).reduced();
        assert!(!value.is_negative);
        assert_eq!(value.mantissa, 1);
        assert_eq!(value.exponent, 7);

        let value = DecomposedFloat::from_f64(0.12345).reduced();
        assert!(!value.is_negative);
        assert_eq!(value.mantissa, 2_223_877_495_995_551);
        assert_eq!(value.exponent, -54);
    }

    fn shortest_mantissa(value: f64) -> u64 {
        let value = DecomposedFloat::from_f64(value);
        let mut value_base10 = value.to_base10();
        let bounded_mantissa = value_base10.scale_and_get_range(&value);
        bounded_mantissa.shorten()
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

    #[test]
    fn common_format() {
        let value = Parts {
            is_negative: false,
            mantissa: 1,
            exponent: 0,
        };
        let mut args = CompileArgs::<128>::new();
        value.format_common(&mut args.as_mut());
        assert_eq!(args.as_str(), "1.0");

        let value = Parts {
            is_negative: true,
            mantissa: 1,
            exponent: 1,
        };
        let mut args = CompileArgs::<128>::new();
        value.format_common(&mut args.as_mut());
        assert_eq!(args.as_str(), "-10.0");

        let value = Parts {
            is_negative: false,
            mantissa: 123,
            exponent: 0,
        };
        let mut args = CompileArgs::<128>::new();
        value.format_common(&mut args.as_mut());
        assert_eq!(args.as_str(), "1.23");

        let value = Parts {
            is_negative: false,
            mantissa: 123,
            exponent: -1,
        };
        let mut args = CompileArgs::<128>::new();
        value.format_common(&mut args.as_mut());
        assert_eq!(args.as_str(), "0.123");

        let value = Parts {
            is_negative: false,
            mantissa: 123,
            exponent: -3,
        };
        let mut args = CompileArgs::<128>::new();
        value.format_common(&mut args.as_mut());
        assert_eq!(args.as_str(), "0.00123");

        let value = Parts {
            is_negative: false,
            mantissa: 123,
            exponent: 1,
        };
        let mut args = CompileArgs::<128>::new();
        value.format_common(&mut args.as_mut());
        assert_eq!(args.as_str(), "12.3");

        let value = Parts {
            is_negative: false,
            mantissa: 123,
            exponent: 2,
        };
        let mut args = CompileArgs::<128>::new();
        value.format_common(&mut args.as_mut());
        assert_eq!(args.as_str(), "123.0");

        let value = Parts {
            is_negative: false,
            mantissa: 123,
            exponent: 3,
        };
        let mut args = CompileArgs::<128>::new();
        value.format_common(&mut args.as_mut());
        assert_eq!(args.as_str(), "1230.0");
    }

    #[test]
    fn converting_to_ryu() {
        let dec = DecomposedFloat::from_f64(1.234567e3);
        let (rounded, rounding, exp) = dec.to_ryu(17);
        assert_eq!(exp, 3);
        assert_eq!(rounded, 123456700000000001);
        assert_eq!(rounding, Rounding::RoundedUp);

        let dec = DecomposedFloat::from_f64(9.87654321e-33);
        let (rounded, rounding, exp) = dec.to_ryu(17);
        assert_eq!(exp, -32);
        assert_eq!(rounded, 98765432100000002);
        assert_eq!(rounding, Rounding::RoundedUp);

        let dec = DecomposedFloat::from_f64(8.084069730840134e71);
        let (rounded, rounding, exp) = dec.to_ryu(17);
        assert_eq!(exp, 71);
        assert_eq!(rounded, 808406973084013437);
        assert_eq!(rounding, Rounding::RoundedDown);

        let dec = DecomposedFloat::from_f64(8334639371270.328);
        let (rounded, rounding, exp) = dec.to_ryu(17);
        assert_eq!(exp, 12);
        assert_eq!(rounded, 833463937127032812);
        assert_eq!(rounding, Rounding::RoundedDown);

        let dec = DecomposedFloat::from_f64(1.5993821910418102e16);
        let (rounded, rounding, exp) = dec.to_ryu(17);
        assert_eq!(exp, 16);
        assert_eq!(rounded, 159938219104181020);
        assert_eq!(rounding, Rounding::Exact);

        let dec = DecomposedFloat::from_f64(365908254680066.56);
        let (rounded, rounding, exp) = dec.to_ryu(17);
        assert_eq!(exp, 14);
        assert_eq!(rounded, 365908254680066562); // The exact mantissa is 3659082546800665625
        assert_eq!(rounding, Rounding::RoundedDown);
    }

    #[test]
    fn converting_to_ryu_parts() {
        let dec = DecomposedFloat::from_f64(1.234567e3);
        let parts = dec.to_ryu_parts(16);
        assert_eq!(
            parts,
            Parts {
                is_negative: false,
                mantissa: 12345670000000000,
                exponent: 3,
            }
        );

        let dec = DecomposedFloat::from_f64(9.87654321e-33);
        let parts = dec.to_ryu_parts(16);
        assert_eq!(
            parts,
            Parts {
                is_negative: false,
                mantissa: 98765432100000002,
                exponent: -33,
            }
        );

        let parts = dec.to_ryu_parts(10);
        assert_eq!(
            parts,
            Parts {
                is_negative: false,
                mantissa: 98765432100,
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

        let dec = DecomposedFloat::from_f64(9.56130285232594e198);
        let parts = dec.to_ryu_parts(0);
        assert_eq!(
            parts,
            Parts {
                is_negative: false,
                mantissa: 1,
                exponent: 199,
            }
        );

        let dec = DecomposedFloat::from_f64(-1985972546685468.5);
        let parts = dec.to_ryu_parts(15);
        assert_eq!(
            parts,
            Parts {
                is_negative: true,
                mantissa: 1985972546685468,
                exponent: 15,
            }
        );
    }

    #[test]
    fn ryu_parts_with_max_mantissa() {
        let dec = DecomposedFloat::from_f64(-9.964716970612693e145);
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

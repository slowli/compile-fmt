#![allow(dead_code)]

use crate::CompileArgs;
use crate::argument::log10_ceil;

/// Number of decimal digits in each [`BigUint`] limb. This is the maximum number of digits guaranteed to fit
/// into `u64`.
const LIMB_DECIMAL_DIGITS: usize = 19;
/// Base of [`BigUint`] limbs.
#[allow(clippy::cast_possible_truncation)] // doesn't happen
const LIMB_BASE: u64 = 10_u64.pow(LIMB_DECIMAL_DIGITS as u32);

/// Number of [`BigUint`] limbs sufficient for lossless multiplication.
///
/// We need enough limbs to compute
///
/// ```text
/// M = (2 ** 53 - 1) * 5 ** (1023 + 52)
/// ```
///
/// (triggered by subnormal `f64` floats).
///
/// ```text
/// log10(M) = log10(2 ** 53 - 1) + 1075 * log10(5) ≈ 767.3,
/// ```
///
/// i.e., `M` has 764 decimal digits and thus fits into `ceil(764 / 19) = 41` limbs.
const LIMB_COUNT: usize = 41;

const fn pow10(exponent: usize) -> u64 {
    const POWERS_10: [u64; LIMB_DECIMAL_DIGITS + 1] = {
        let mut powers = [1_u64; LIMB_DECIMAL_DIGITS + 1];
        let mut i = 1;
        while i <= LIMB_DECIMAL_DIGITS {
            powers[i] = powers[i - 1] * 10;
            i += 1;
        }
        powers
    };

    POWERS_10[exponent]
}

/// Big integers for lossless computations for naive float formatting.
///
/// Importantly, limbs are base `LIMB_BASE = 10 ** 19`, not ordinary `2 ** 64`!
#[derive(Debug, Clone, Copy, PartialEq)]
struct BigUint([u64; LIMB_COUNT]);

impl BigUint {
    /// Converts the provided integer.
    const fn new(small: u64) -> Self {
        assert!(small < LIMB_BASE);
        // We call this method with `small` being the mantissa, i.e. `small <= 2 ** 53 - 1`.

        let mut this = Self([0u64; LIMB_COUNT]);
        this.0[0] = small;
        this
    }

    /// Computes the number of decimal digits in this integer, i.e., `ceil(log10(_))`.
    const fn digit_count(&self) -> usize {
        let mut limb_i = LIMB_COUNT - 1;
        while self.0[limb_i] == 0 {
            if limb_i == 0 {
                return 1;
            }
            limb_i -= 1;
        }

        log10_ceil(self.0[limb_i] as u128) + LIMB_DECIMAL_DIGITS * limb_i
    }

    /// Adds a small integer to this integer in place.
    const fn add_assign(&mut self, rhs: u64) {
        assert!(rhs < LIMB_BASE);

        let mut limb_i = 0;
        let mut carry = rhs;
        while limb_i < LIMB_COUNT {
            self.0[limb_i] += carry;
            if self.0[limb_i] >= LIMB_BASE {
                carry = self.0[limb_i] - LIMB_BASE;
                self.0[limb_i] -= LIMB_BASE;
            } else {
                break;
            }
            limb_i += 1;
        }
    }

    /// Multiplies this integer by a small integer in place.
    #[allow(clippy::cast_possible_truncation)] // doesn't happen; `LIMB_BASE` fits into `u64`
    const fn mul_assign(&mut self, rhs: u64) {
        let rhs = rhs as u128;
        let mut carry = 0_u128;

        let mut limb_i = 0;
        while limb_i < LIMB_COUNT {
            let product = self.0[limb_i] as u128 * rhs + carry;

            carry = product / LIMB_BASE as u128;
            self.0[limb_i] = (product % LIMB_BASE as u128) as u64;
            limb_i += 1;
        }
    }

    /// Divides self by `10 ** shift10`, rounding per "nearest, ties to even" rule.
    const fn shr10_assign(&mut self, shift10: usize) {
        assert!(shift10 > 0);

        // Find the index of the limb with the last retained digit.
        let limb_i = shift10 / LIMB_DECIMAL_DIGITS;
        let mut shift10_in_limb = shift10 % LIMB_DECIMAL_DIGITS;
        let mut pow10_modulo = pow10(shift10_in_limb);
        let mut limb_i_with_remainder = limb_i;

        let remainder = if shift10_in_limb > 0 {
            // Modify the limbs before and including the found limb.
            let mut i = LIMB_COUNT - 1;
            let mut remainder = 0;
            let remainder_pow10 = pow10(LIMB_DECIMAL_DIGITS - shift10_in_limb);

            while i >= limb_i {
                let new_remainder = self.0[i] % pow10_modulo;
                self.0[i] = self.0[i] / pow10_modulo + remainder * remainder_pow10;
                remainder = new_remainder;
                if i == 0 {
                    break; // avoid underflow
                }
                i -= 1;
            }
            remainder
        } else {
            shift10_in_limb = LIMB_DECIMAL_DIGITS;
            pow10_modulo = pow10(shift10_in_limb);
            limb_i_with_remainder -= 1;
            self.0[limb_i_with_remainder] % pow10_modulo
        };

        let round_up = if remainder > pow10_modulo / 2 {
            true
        } else if remainder == pow10_modulo / 2 {
            // Check the remaining limbs. If any of them is positive, we always round up; if all are zero,
            // we round up iff the last retained digit is odd ("ties to even").
            let mut has_positive_tail = false;
            let mut i = limb_i_with_remainder;
            while i > 0 {
                i -= 1;
                if self.0[i] != 0 {
                    has_positive_tail = true;
                    break;
                }
            }
            has_positive_tail || self.0[limb_i] % 2 != 0
        } else {
            false
        };

        // Now, move all limbs if needed and zero out the unused ones.
        if limb_i > 0 {
            let mut i = 0;
            while i < LIMB_COUNT {
                self.0[i] = if i + limb_i < LIMB_COUNT {
                    self.0[i + limb_i]
                } else {
                    0
                };
                i += 1;
            }
        }

        if round_up {
            self.add_assign(1);
        }
    }

    /// Writes this number into `args` without any conversions.
    const fn format<const CAP: usize>(&self, mut args: CompileArgs<CAP>) -> CompileArgs<CAP> {
        let mut limb_i = LIMB_COUNT - 1;
        while limb_i > 0 && self.0[limb_i] == 0 {
            limb_i -= 1;
        }

        let mut width = None;
        loop {
            let limb = self.0[limb_i] as u128;
            args = args.write_u128_generic(limb, width);

            if limb_i == 0 {
                break;
            }
            limb_i -= 1;
            width = Some(LIMB_DECIMAL_DIGITS); // pad all subsequent limbs with zeros
        }
        args
    }
}

/// Lossless base10 presentation of a floating-point value.
#[derive(Debug, Clone, Copy)]
struct Base10Float {
    is_negative: bool,
    mantissa: BigUint,
    exponent: i16,
}

impl Base10Float {
    /// Retains no more than the specified number of total (!) decimal digits in this value.
    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // doesn't happen
    const fn round(&mut self, precision: usize) {
        let mut digit_count = self.mantissa.digit_count();
        while digit_count > precision {
            // Example: 12345e-7 -> 123e-5
            let shift = digit_count - precision;
            self.mantissa.shr10_assign(shift);
            self.exponent += shift as i16;

            // Corner case: as a result of rounding up, `self.mantissa` can still have more digits than necessary.
            // That's why we use a loop above, not an `if`. In practice, the loop can spin no longer than 2 iterations.
            digit_count = self.mantissa.digit_count();
        }
    }

    /// Writes this value in the scientific format with the provided precision (exact number of decimal
    /// digits after the decimal dot).
    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
    // ^ triggered by exponent value conversions; exponents are small enough for it not to be an issue
    const fn format_scientific<const CAP: usize>(
        mut self,
        mut args: CompileArgs<CAP>,
        precision: usize,
        trim_trailing_zeros: bool,
    ) -> CompileArgs<CAP> {
        if self.is_negative {
            args = args.write_char('-');
        }

        self.round(precision + 1);

        let start_pos = args.len;
        if precision > 0 {
            // Write '.' at the start of the number; we'll swap it with the first digit afterwards.
            args = args.write_char('.');
        }
        args = self.mantissa.format(args);

        if precision > 0 {
            // Swap '.' with the first written digit
            args.buffer.swap(start_pos, start_pos + 1);
            if trim_trailing_zeros {
                args = args.trim_trailing_zeros(start_pos, false);
            } else {
                // Pad the mantissa with '0's if necessary
                while args.len <= start_pos + precision + 1 {
                    args = args.write_char('0');
                }
            }
        }

        args = args.write_char('e');
        // Example: 12345e-7 = 1.2345e-3
        let exponent = self.exponent as i32 + (self.mantissa.digit_count() as i32 - 1);
        args = args.write_i128(exponent as i128);
        args
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        clippy::cast_sign_loss
    )]
    const fn format_debug<const CAP: usize>(
        mut self,
        mut args: CompileArgs<CAP>,
    ) -> CompileArgs<CAP> {
        // Round from the very start so that the digit check below operates on the already rounded value
        // (same as `f64` / `f32` `Debug` formatting).
        self.round(f64::DIGITS as usize);

        let digit_count = self.mantissa.digit_count();
        // Smallest `k` such that `10 ** k >= |self|`.
        let log10_ceil = digit_count as i32 + self.exponent as i32;
        if log10_ceil < -3 || log10_ceil > 16 {
            return self.format_scientific(args, f64::DIGITS as usize - 1, true);
        }

        // Use the common format with <= f64::DIGITS significant digits
        if self.is_negative {
            args = args.write_char('-');
        }

        let dot_pos = if log10_ceil <= 0 {
            // No significant digits before the decimal dot
            args = args.write_char('0').write_char('.');
            let mut i = 0;
            // Write non-significant '0's after the dot if necessary
            while i < -log10_ceil {
                args = args.write_char('0');
                i += 1;
            }
            None
        } else {
            // The conversion is safe due to the check in `if` above.
            Some(log10_ceil as usize)
        };

        // At this point, mantissa is a single limb, so we can make writing it more efficient.
        let mantissa = self.mantissa.0[0];
        let start_pos = args.len;
        args = args.write_u128_generic(mantissa as u128, None);
        if let Some(dot_pos) = dot_pos {
            if args.len < start_pos + dot_pos {
                // Pad with significant '0's at the end
                while args.len < start_pos + dot_pos {
                    args = args.write_char('0');
                }
                return args; // No need to insert the dot, and we don't have non-significant trailing zeros
            }
            args = args.insert_byte(b'.', start_pos + dot_pos);
        }

        args.trim_trailing_zeros(start_pos, true)
    }
}

impl<const CAP: usize> CompileArgs<CAP> {
    /// Trims trailing zeros. Assumes that the end of the buffer contains
    /// a decimal starting from `start_pos` with a mandatory decimal dot, which may be hanging.
    const fn trim_trailing_zeros(mut self, start_pos: usize, retain_dot: bool) -> Self {
        let mut push_zero = false;
        let mut pos = self.len - 1;
        while pos > start_pos {
            let digit = self.buffer[pos];
            if digit == b'.' {
                // Remove the trailing '.' and stop
                if retain_dot {
                    push_zero = true;
                } else {
                    pos -= 1;
                }
                break;
            } else if digit != b'0' {
                break;
            }
            pos -= 1;
        }

        self.len = pos + 1;
        if push_zero {
            self = self.write_char('0');
        }
        self
    }
}

#[derive(Debug, Clone, Copy)]
struct DecomposedFloat {
    is_negative: bool,
    mantissa: u64,
    exponent: i16,
}

impl DecomposedFloat {
    #[allow(clippy::cast_possible_truncation)]
    const fn from_f64(value: f64) -> Self {
        const SIGN_MASK: u64 = 1 << 63;
        const FRACTION_MASK: u64 = (1 << 52) - 1;
        const EXPONENT_MASK: u64 = 0x7ff << 52;

        assert!(!value.is_nan() && value.is_finite());

        let bits = value.to_bits();
        let is_negative = bits & SIGN_MASK != 0;
        let exponent = ((bits & EXPONENT_MASK) >> 52) as i16 - 1_023;
        let mut exponent = exponent - 52;
        let mut mantissa = bits & FRACTION_MASK;
        if value.is_normal() {
            mantissa += 1 << 52;
        } else {
            // Subnormal value; need to increase the exponent by 1 as per IEEE 754 spec
            exponent += 1;
        }
        // At this point: abs(value) == 2 ** exponent * mantissa

        if mantissa == 0 {
            // Special case for zeros
            return Self {
                is_negative,
                mantissa,
                exponent: 0,
            };
        }

        // Reduce to simplify computations for ints and the like.
        let trailing_zeros = mantissa.trailing_zeros() as i16;
        exponent += trailing_zeros;
        mantissa >>= trailing_zeros;

        Self {
            is_negative,
            mantissa,
            exponent,
        }
    }

    /// Converts this number to base10 *losslessly*.
    const fn to_base10(self) -> Base10Float {
        /// Maximum k such that `5 ** k` fits in `u64`.
        const MAX_POW5: i16 = 27;
        const MAX_POW5_VALUE: u64 = 5_u64.pow(MAX_POW5 as u32);

        let mut mantissa = BigUint::new(self.mantissa);
        let exponent = if self.exponent >= 0 {
            // The value is an integer; compute it as a `BigUint`.
            let mut exp = self.exponent;
            while exp >= 63 {
                mantissa.mul_assign(1 << 63);
                exp -= 63;
            }
            mantissa.mul_assign(1 << exp);
            0
        } else {
            // The value is `m * 2 ** -k` where `k > 0`. Convert it to base10 as
            //
            //    (m * 5 ** k) * (2 ** -k * 5 ** -k) = (m * 5 ** k) * 10 ** -k.

            let mut exp = -self.exponent;
            while exp > MAX_POW5 {
                mantissa.mul_assign(MAX_POW5_VALUE);
                exp -= MAX_POW5;
            }
            while exp > 0 {
                mantissa.mul_assign(5);
                exp -= 1;
            }
            self.exponent
        };

        Base10Float {
            is_negative: self.is_negative,
            mantissa,
            exponent,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl BigUint {
        fn parse(mut s: &str) -> Self {
            let mut limbs = [0; LIMB_COUNT];
            let mut limb_i = 0;
            while !s.is_empty() {
                let tail;
                (s, tail) = s.split_at(s.len().saturating_sub(LIMB_DECIMAL_DIGITS));
                limbs[limb_i] = tail.parse().expect("invalid string");
                limb_i += 1;
            }
            Self(limbs)
        }
    }

    #[test]
    fn decomposing_f64() {
        let value = DecomposedFloat::from_f64(0.0);
        assert!(!value.is_negative);
        assert_eq!(value.mantissa, 0);
        assert_eq!(value.exponent, 0);

        let value = DecomposedFloat::from_f64(1.0);
        assert!(!value.is_negative);
        assert_eq!(value.mantissa, 1);
        assert_eq!(value.exponent, 0);

        let value = DecomposedFloat::from_f64(1.5);
        assert!(!value.is_negative);
        assert_eq!(value.mantissa, 3);
        assert_eq!(value.exponent, -1);

        let value = DecomposedFloat::from_f64(128.0);
        assert!(!value.is_negative);
        assert_eq!(value.mantissa, 1);
        assert_eq!(value.exponent, 7);

        let value = DecomposedFloat::from_f64(0.12345);
        assert!(!value.is_negative);
        assert_eq!(value.mantissa, 2_223_877_495_995_551);
        assert_eq!(value.exponent, -54);
    }

    #[test]
    fn converting_base10_float() {
        let value = DecomposedFloat::from_f64(1.234_567_89);
        let base10 = value.to_base10();
        assert_eq_str(
            &base10.mantissa,
            "12345678899999998900938180668163113296031951904296875",
        );

        {
            let mut shifted = base10.mantissa;
            shifted.shr10_assign(5);
            assert_eq_str(&shifted, "123456788999999989009381806681631132960319519043");
        }
        {
            let mut shifted = base10.mantissa;
            shifted.shr10_assign(8);
            assert_eq_str(&shifted, "123456788999999989009381806681631132960319519");
        }
        {
            let mut shifted = base10.mantissa;
            shifted.shr10_assign(23);
            assert_eq_str(&shifted, "123456788999999989009381806682");
        }
        {
            let mut shifted = base10.mantissa;
            shifted.shr10_assign(2 * LIMB_DECIMAL_DIGITS);
            assert_eq_str(&shifted, "123456789000000");
        }
    }

    fn assert_eq_str(lhs: &BigUint, rhs: &str) {
        assert_eq!(*lhs, BigUint::parse(rhs));
        let buffer = lhs.format(CompileArgs::<128>::new());
        assert_eq!(buffer.as_str(), rhs);
    }

    #[test]
    fn scientific_format() {
        let value = DecomposedFloat::from_f64(1e-5);
        let base10 = value.to_base10();
        let args = base10.format_scientific(CompileArgs::<128>::new(), 0, false);
        assert_eq!(args.as_str(), "1e-5");
        let args = base10.format_scientific(CompileArgs::<128>::new(), 6, false);
        assert_eq!(args.as_str(), "1.000000e-5");

        let value = DecomposedFloat::from_f64(123e76);
        let base10 = value.to_base10();
        let args = base10.format_scientific(CompileArgs::<128>::new(), 0, false);
        assert_eq!(args.as_str(), "1e78");
        let args = base10.format_scientific(CompileArgs::<128>::new(), 4, false);
        assert_eq!(args.as_str(), "1.2300e78");

        let value = DecomposedFloat::from_f64(0.987_654_321);
        let base10 = value.to_base10();

        let args = base10.format_scientific(CompileArgs::<128>::new(), 0, false);
        assert_eq!(args.as_str(), "1e0");
        let args = base10.format_scientific(CompileArgs::<128>::new(), 1, false);
        assert_eq!(args.as_str(), "9.9e-1");
        let args = base10.format_scientific(CompileArgs::<128>::new(), 3, false);
        assert_eq!(args.as_str(), "9.877e-1");
        let args = base10.format_scientific(CompileArgs::<128>::new(), 8, false);
        assert_eq!(args.as_str(), "9.87654321e-1");
        let args = base10.format_scientific(CompileArgs::<128>::new(), 14, false);
        assert_eq!(args.as_str(), "9.87654321000000e-1");

        let ridiculous_precision = "9.876543209999999461956576851662e-1";
        assert_eq!(ridiculous_precision, format!("{:.30e}", 0.987_654_321));
        let args = base10.format_scientific(CompileArgs::<128>::new(), 30, false);
        assert_eq!(args.as_str(), ridiculous_precision);
    }

    #[test]
    fn scientific_format_zero() {
        assert_eq!(format!("{:.0e}", 0.0), "0e0");
        let value = DecomposedFloat::from_f64(0.0).to_base10();
        let args = value.format_scientific(CompileArgs::<128>::new(), 0, false);
        assert_eq!(args.as_str(), "0e0");

        assert_eq!(format!("{:.1e}", 0.0), "0.0e0");
        let args = value.format_scientific(CompileArgs::<128>::new(), 1, false);
        assert_eq!(args.as_str(), "0.0e0");
    }

    #[test]
    fn scientific_format_negative_zero() {
        assert_eq!(format!("{:.0e}", -0.0), "-0e0");
        let value = DecomposedFloat::from_f64(-0.0).to_base10();
        let args = value.format_scientific(CompileArgs::<128>::new(), 0, false);
        assert_eq!(args.as_str(), "-0e0");

        assert_eq!(format!("{:.1e}", -0.0), "-0.0e0");
        let args = value.format_scientific(CompileArgs::<128>::new(), 1, false);
        assert_eq!(args.as_str(), "-0.0e0");
    }

    #[test]
    fn scientific_format_small_value() {
        let value = -4.999_352_985_234_724e-265;

        let value = DecomposedFloat::from_f64(value).to_base10();
        let args = value.format_scientific(CompileArgs::<128>::new(), 15, false);
        assert_eq!(args.as_str(), "-4.999352985234724e-265");
    }

    #[test]
    fn scientific_format_subnormal() {
        let value = 1.874_979_584_405_432e-308_f64;

        assert!(value.is_subnormal());
        let value = DecomposedFloat::from_f64(value).to_base10();
        let args = value.format_scientific(CompileArgs::<128>::new(), 15, false);
        assert_eq!(args.as_str(), "1.874979584405432e-308");
    }

    #[test]
    fn scientific_format_shortest() {
        dbg!(format!("{:e}", 4.0190268139220024e-84));
    }

    #[test]
    fn debug_format_zero() {
        let value = 0.0;
        let value = DecomposedFloat::from_f64(value).to_base10();
        let args = value.format_debug(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "0.0");

        let value = -0.0;
        let value = DecomposedFloat::from_f64(value).to_base10();
        let args = value.format_debug(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "-0.0");
    }

    #[test]
    fn debug_format_small_integers() {
        for i in -1_000..=1_000 {
            let value = f64::from(i);
            let value = DecomposedFloat::from_f64(value).to_base10();
            let args = value.format_debug(CompileArgs::<128>::new());
            assert_eq!(args.as_str(), format!("{i}.0"));
        }
    }

    #[test]
    fn debug_format_small_floats() {
        let value = DecomposedFloat::from_f64(0.123).to_base10();
        let args = value.format_debug(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "0.123");

        let value = DecomposedFloat::from_f64(0.0981).to_base10();
        let args = value.format_debug(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "0.0981");

        let value = DecomposedFloat::from_f64(-0.001).to_base10();
        let args = value.format_debug(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "-0.001");

        let value = DecomposedFloat::from_f64(0.0001).to_base10();
        let args = value.format_debug(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "0.0001");
    }

    #[test]
    fn debug_format_very_small_floats() {
        let value = DecomposedFloat::from_f64(0.00001).to_base10();
        let args = value.format_debug(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "1e-5");

        let value = DecomposedFloat::from_f64(-0.000_099_9).to_base10();
        let args = value.format_debug(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "-9.99e-5");

        let value = DecomposedFloat::from_f64(1.234_567e-9).to_base10();
        let args = value.format_debug(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "1.234567e-9");
        let value = DecomposedFloat::from_f64(-9.876_543_21e-10).to_base10();
        let args = value.format_debug(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "-9.87654321e-10");
    }

    #[allow(clippy::cast_precision_loss)] // OK for tests
    #[test]
    fn debug_format_large_integers() {
        let value = DecomposedFloat::from_f64(1e15).to_base10();
        let args = value.format_debug(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "1000000000000000");

        let value = DecomposedFloat::from_f64(-999_999_999_999_999.0).to_base10();
        let args = value.format_debug(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "-999999999999999.0");

        let value = DecomposedFloat::from_f64(1e16).to_base10();
        let args = value.format_debug(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "1e16");

        let value = DecomposedFloat::from_f64(u64::MAX as f64).to_base10();
        let args = value.format_debug(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "1.84467440737096e19");
    }

    #[test]
    fn debug_format_number_of_digits() {
        let value = 4.0190268139220024e-84;
        let mut value = DecomposedFloat::from_f64(value);
        dbg!(&value.to_base10()); // 4019026813922002423
        value.mantissa -= 1;
        dbg!(&value.to_base10()); // 4019026813922001966
        value.mantissa += 2;
        dbg!(&value.to_base10()); // 4019026813922002880

        let value = 1.874_979_584_405_432e-308_f64;
        let mut value = DecomposedFloat::from_f64(value);
        dbg!(&value);
        dbg!(&value.to_base10()); // 1874979584405431813637282
        value.mantissa -= 1;
        dbg!(&value.to_base10()); // 1874979584405430825505990
        value.mantissa += 2;
        dbg!(&value.to_base10()); // 1874979584405432801768573
    }
}

#[cfg(test)]
mod prop_tests {
    use proptest::prelude::*;

    use super::*;

    proptest! {
        #[test]
        fn scientific_formatting(value: f64, precision in 0_usize..=100) {
            let expected = format!("{value:.precision$e}");
            let base10 = DecomposedFloat::from_f64(value).to_base10();
            let args = base10.format_scientific(CompileArgs::<128>::new(), precision, false);
            prop_assert_eq!(args.as_str(), expected);
        }
    }
}

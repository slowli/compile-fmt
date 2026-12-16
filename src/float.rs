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
    /// Writes this value in the scientific format with the provided precision (exact number of decimal
    /// digits after the decimal dot).
    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
    // ^ triggered by exponent value conversions; exponents are small enough for it not to be an issue
    const fn format_scientific<const CAP: usize>(
        mut self,
        mut args: CompileArgs<CAP>,
        precision: usize,
    ) -> CompileArgs<CAP> {
        if self.is_negative {
            args = args.write_char('-');
        }

        // Retain no more than the specified number of decimal digits.
        let mut digit_count = self.mantissa.digit_count();
        while digit_count > precision + 1 {
            // Example: 12345e-7 -> 123e-5
            let shift = digit_count - precision - 1;
            self.mantissa.shr10_assign(shift);
            self.exponent += shift as i16;

            // Corner case: as a result of rounding up, `self.mantissa` can still have more digits than necessary.
            // That's why we use a loop above, not an `if`. In practice, the loop can spin no longer than 2 iterations.
            digit_count = self.mantissa.digit_count();
        }

        let mut decimal_dot_pos = None;
        if precision > 0 {
            decimal_dot_pos = Some(args.len);
            args = args.write_char('.');
        }
        args = self.mantissa.format(args);

        if let Some(pos) = decimal_dot_pos {
            // Swap '.' with the first written digit
            args.buffer.swap(pos, pos + 1);
            // Pad the mantissa with '0's if necessary
            while args.len <= pos + precision + 1 {
                args = args.write_char('0');
            }
        }

        args = args.write_char('e');
        // Example: 12345e-7 = 1.2345e-3
        let exponent = self.exponent as i32 + (self.mantissa.digit_count() as i32 - 1);
        args = args.write_i128(exponent as i128);
        args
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
        let args = base10.format_scientific(CompileArgs::<128>::new(), 0);
        assert_eq!(args.as_str(), "1e-5");
        let args = base10.format_scientific(CompileArgs::<128>::new(), 6);
        assert_eq!(args.as_str(), "1.000000e-5");

        let value = DecomposedFloat::from_f64(123e76);
        let base10 = value.to_base10();
        let args = base10.format_scientific(CompileArgs::<128>::new(), 0);
        assert_eq!(args.as_str(), "1e78");
        let args = base10.format_scientific(CompileArgs::<128>::new(), 4);
        assert_eq!(args.as_str(), "1.2300e78");

        let value = DecomposedFloat::from_f64(0.987_654_321);
        let base10 = value.to_base10();

        let args = base10.format_scientific(CompileArgs::<128>::new(), 0);
        assert_eq!(args.as_str(), "1e0");
        let args = base10.format_scientific(CompileArgs::<128>::new(), 1);
        assert_eq!(args.as_str(), "9.9e-1");
        let args = base10.format_scientific(CompileArgs::<128>::new(), 3);
        assert_eq!(args.as_str(), "9.877e-1");
        let args = base10.format_scientific(CompileArgs::<128>::new(), 8);
        assert_eq!(args.as_str(), "9.87654321e-1");
        let args = base10.format_scientific(CompileArgs::<128>::new(), 14);
        assert_eq!(args.as_str(), "9.87654321000000e-1");

        let ridiculous_precision = "9.876543209999999461956576851662e-1";
        assert_eq!(ridiculous_precision, format!("{:.30e}", 0.987_654_321));
        let args = base10.format_scientific(CompileArgs::<128>::new(), 30);
        assert_eq!(args.as_str(), ridiculous_precision);
    }

    #[test]
    fn scientific_format_zero() {
        assert_eq!(format!("{:.0e}", 0.0), "0e0");
        let value = DecomposedFloat::from_f64(0.0).to_base10();
        let args = value.format_scientific(CompileArgs::<128>::new(), 0);
        assert_eq!(args.as_str(), "0e0");

        assert_eq!(format!("{:.1e}", 0.0), "0.0e0");
        let args = value.format_scientific(CompileArgs::<128>::new(), 1);
        assert_eq!(args.as_str(), "0.0e0");
    }

    #[test]
    fn scientific_format_negative_zero() {
        assert_eq!(format!("{:.0e}", -0.0), "-0e0");
        let value = DecomposedFloat::from_f64(-0.0).to_base10();
        let args = value.format_scientific(CompileArgs::<128>::new(), 0);
        assert_eq!(args.as_str(), "-0e0");

        assert_eq!(format!("{:.1e}", -0.0), "-0.0e0");
        let args = value.format_scientific(CompileArgs::<128>::new(), 1);
        assert_eq!(args.as_str(), "-0.0e0");
    }

    #[test]
    fn scientific_format_small_value() {
        let value = -4.999_352_985_234_724e-265;

        let value = DecomposedFloat::from_f64(value).to_base10();
        let args = value.format_scientific(CompileArgs::<128>::new(), 15);
        assert_eq!(args.as_str(), "-4.999352985234724e-265");
    }

    #[test]
    fn scientific_format_subnormal() {
        let value = 1.874_979_584_405_432e-308_f64;

        assert!(value.is_subnormal());
        let value = DecomposedFloat::from_f64(value).to_base10();
        let args = value.format_scientific(CompileArgs::<128>::new(), 15);
        assert_eq!(args.as_str(), "1.874979584405432e-308");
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
            let args = base10.format_scientific(CompileArgs::<128>::new(), precision);
            prop_assert_eq!(args.as_str(), expected);
        }
    }
}

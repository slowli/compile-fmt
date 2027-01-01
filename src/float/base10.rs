//! Lossless base-10 float representation.

use super::biguint::BigUint;
use crate::{
    CompileArgsMut,
    float::{DecomposedFloat, RoundingMode, RoundingOutcome},
};

impl CompileArgsMut<'_> {
    /// Rounds digits that this buffer ends with that start from the specified position.
    /// `rounding` specifies the applied rounding of digits (used when breaking ties).
    /// Returns `true` iff rounding lead to an overflow (e.g., "999" is rounded to "10").
    const fn round_last_digit(&mut self, start_pos: usize, rounding: RoundingOutcome) -> bool {
        debug_assert!(start_pos < *self.len);
        if cfg!(debug_assertions) {
            let mut i = start_pos;
            while i < *self.len {
                debug_assert!(self.buffer[i] >= b'0' && self.buffer[i] <= b'9');
                i += 1;
            }
        }

        let last_digit = self.buffer[*self.len - 1];
        let should_round_up = if last_digit > b'5' {
            true
        } else if last_digit == b'5' {
            match rounding {
                RoundingOutcome::RoundedUp => false,
                RoundingOutcome::RoundedDown => true,
                RoundingOutcome::Exact => {
                    let penultimate_digit = self.buffer[*self.len - 2];
                    penultimate_digit & 1 == 1 // oddity of ASCII digit char is the same as the oddity of the corresponding digit
                }
            }
        } else {
            false
        };

        let overflow = if should_round_up {
            let mut pos = *self.len - 2;
            let mut carry = true;
            while carry {
                self.buffer[pos] += 1;
                carry = self.buffer[pos] > b'9';
                if carry {
                    self.buffer[pos] = b'0';
                }
                if pos == start_pos {
                    break;
                }
                pos -= 1;
            }

            if carry {
                // Overflow rounding up. Since we add 1, we know exactly how to fill the digits: 1000....,
                // and all zeros other than the first one are already in place!
                self.buffer[start_pos] = b'1';
            }
            carry
        } else {
            false
        };
        *self.len -= 1;
        overflow
    }
}

/// Lossless base10 presentation of a floating-point value: `(-1)^sign * mantissa * 10**exponent`.
#[derive(Debug, Clone)]
pub(super) struct Base10Float {
    // Fields are public for test-only methods in the corresponding module
    pub(super) is_negative: bool,
    pub(super) mantissa: BigUint,
    pub(super) exponent: i16,
}

impl Base10Float {
    /// Retains no more than the specified number of total (!) decimal digits in this value.
    /// Value after rounding may contain +1 decimal digit!
    /// Returns the exponent shift.
    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // doesn't happen
    pub(super) const fn round(&mut self, precision: usize) -> (usize, RoundingOutcome) {
        let digit_count = self.mantissa.floor_digit_count();
        let mut exp_shift = 0;
        let mut rounding = RoundingOutcome::Exact;

        // Example: 12345e-7 -> 123e-5
        if digit_count > precision {
            let shift = digit_count - precision;
            rounding = self.mantissa.div_pow10_assign(shift, RoundingMode::Round);
            exp_shift += shift;
            self.exponent += shift as i16;
        }

        (exp_shift, rounding)
    }

    /// Writes this value in the exponential format with the provided precision (exact number of decimal
    /// digits after the decimal dot).
    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
    // ^ triggered by exponent value conversions; exponents are small enough for it not to be an issue
    #[cold]
    pub(super) const fn format_exponential(
        mut self,
        args: &mut CompileArgsMut<'_>,
        precision: usize,
    ) {
        if self.is_negative {
            args.write_char('-');
        }

        let (_, rounding) = self.round(precision + 1);

        let start_pos = *args.len;
        if precision > 0 {
            // Write '.' at the start of the number; we'll swap it with the first digit afterward.
            args.write_char('.');
        }
        let mut actual_digits = self.mantissa.format(args, precision + 2); // Account for possible extra digit
        if actual_digits > precision + 1 {
            debug_assert!(actual_digits == precision + 2);
            // Round the last decimal digit
            let digits_start = start_pos + (precision > 0) as usize;
            if args.round_last_digit(digits_start, rounding) {
                // Overflow rounding up; need to fix up the exponent
                actual_digits += 1;
            }
        }

        if precision > 0 {
            // Swap '.' with the first written digit
            args.buffer.swap(start_pos, start_pos + 1);
            // Pad the mantissa with '0's if necessary
            while *args.len <= start_pos + precision + 1 {
                args.write_char('0');
            }
        }

        args.write_char('e');
        // Example: 12345e-7 = 1.2345e-3
        let exponent = self.exponent as i32 + (actual_digits as i32 - 1);
        args.write_i128(exponent as i128);
    }
}

impl DecomposedFloat {
    /// Converts this number to base10 *losslessly*.
    #[allow(clippy::cast_sign_loss)] // doesn't happen due to checks
    pub(super) const fn to_base10(self) -> Base10Float {
        let mut mantissa = BigUint::new(self.mantissa);
        let exponent = if self.exponent >= 0 {
            // The value is an integer; compute it as a `BigUint`.
            mantissa.mul_pow2(self.exponent as usize);
            0
        } else {
            // The value is `m * 2 ** -k` where `k > 0`. Convert it to base10 as
            //
            //    (m * 5 ** k) * (2 ** -k * 5 ** -k) = (m * 5 ** k) * 10 ** -k.
            mantissa.mul_pow5(-self.exponent as usize);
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
mod test {
    use super::*;
    use crate::{CompileArgs, float::biguint::LIMB_DECIMAL_DIGITS};

    #[test]
    fn rounding_written_digits() {
        let all_roundings = [
            RoundingOutcome::Exact,
            RoundingOutcome::Exact,
            RoundingOutcome::RoundedDown,
        ];

        for rounding in all_roundings {
            let mut args = CompileArgs::<128>::new();
            args.as_mut().write_str_bytes(b"123456789");
            args.as_mut().round_last_digit(0, rounding);
            assert_eq!(args.as_str(), "12345679");
        }

        for rounding in all_roundings {
            let mut args = CompileArgs::<128>::new();
            args.as_mut().write_str_bytes(b"987654321");
            args.as_mut().round_last_digit(0, rounding);
            assert_eq!(args.as_str(), "98765432");
        }

        for rounding in [RoundingOutcome::Exact, RoundingOutcome::RoundedDown] {
            let mut args = CompileArgs::<128>::new();
            args.as_mut().write_str_bytes(b"5555");
            args.as_mut().round_last_digit(0, rounding);
            assert_eq!(args.as_str(), "556");
        }
        let mut args = CompileArgs::<128>::new();
        args.as_mut().write_str_bytes(b"5555");
        args.as_mut()
            .round_last_digit(0, RoundingOutcome::RoundedUp);
        assert_eq!(args.as_str(), "555");

        for rounding in [RoundingOutcome::Exact, RoundingOutcome::RoundedUp] {
            let mut args = CompileArgs::<128>::new();
            args.as_mut().write_str_bytes(b"5585");
            args.as_mut().round_last_digit(0, rounding);
            assert_eq!(args.as_str(), "558");
        }

        let mut args = CompileArgs::<128>::new();
        args.as_mut().write_str_bytes(b"5585");
        args.as_mut()
            .round_last_digit(0, RoundingOutcome::RoundedDown);
        assert_eq!(args.as_str(), "559");

        let mut args = CompileArgs::<128>::new();
        args.as_mut().write_str_bytes(b"999");
        let overflow = args
            .as_mut()
            .round_last_digit(0, RoundingOutcome::RoundedDown);
        assert!(overflow);
        assert_eq!(args.as_str(), "10");
    }

    #[test]
    fn formatting_base10_float() {
        let value = DecomposedFloat::from_f32(1e-5).reduced().to_base10();
        let mut args = CompileArgs::<128>::new();
        value.format_exponential(&mut args.as_mut(), 0);
        assert_eq!(args.as_str(), "1e-5");

        let value = DecomposedFloat::from_f32(1e-5).reduced().to_base10();
        let mut args = CompileArgs::<128>::new();
        value.format_exponential(&mut args.as_mut(), 4);
        assert_eq!(args.as_str(), "1.0000e-5");

        let value = DecomposedFloat::from_f32(9.656187e24).reduced().to_base10();
        let mut args = CompileArgs::<128>::new();
        value.format_exponential(&mut args.as_mut(), 0);
        assert_eq!(args.as_str(), "1e25");

        let value = DecomposedFloat::from_f32(1.1834825e36)
            .reduced()
            .to_base10();
        let mut args = CompileArgs::<128>::new();
        value.format_exponential(&mut args.as_mut(), 19);
        assert_eq!(args.as_str(), "1.1834824825530381682e36");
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
            let rounding = shifted.div_pow10_assign(5, RoundingMode::Round);
            assert_eq_str(&shifted, "123456788999999989009381806681631132960319519043");
            assert_eq!(rounding, RoundingOutcome::RoundedUp);
        }
        {
            let mut shifted = base10.mantissa;
            let rounding = shifted.div_pow10_assign(8, RoundingMode::Round);
            assert_eq_str(&shifted, "123456788999999989009381806681631132960319519");
            assert_eq!(rounding, RoundingOutcome::RoundedDown);
        }
        {
            let mut shifted = base10.mantissa;
            let rounding = shifted.div_pow10_assign(23, RoundingMode::Round);
            assert_eq_str(&shifted, "123456788999999989009381806682");
            assert_eq!(rounding, RoundingOutcome::RoundedUp);
        }
        {
            let mut shifted = base10.mantissa;
            let rounding = shifted.div_pow10_assign(2 * LIMB_DECIMAL_DIGITS, RoundingMode::Round);
            assert_eq_str(&shifted, "123456789000000");
            assert_eq!(rounding, RoundingOutcome::RoundedUp);
        }
    }

    fn assert_eq_str(lhs: &BigUint, rhs: &str) {
        assert_eq!(*lhs, BigUint::parse(rhs));
        let mut buffer = CompileArgs::<128>::new();
        lhs.format(&mut buffer.as_mut(), rhs.len());
        assert_eq!(buffer.as_str(), rhs);
    }
}

//! Floating-point decoding logic.

#[cfg(test)]
use proptest::prelude::*;

use super::{
    FloatFormat, FloatFormatInner, RoundingMode, RoundingOutcome,
    biguint::{BigUint, LIMB_DECIMAL_DIGITS, POW10},
    digit_count,
    ryu::RyuInt,
};
use crate::CompileArgsMut;

const fn round<const TIES_TO_EVEN: bool>(
    value: u64,
    rounding: RoundingOutcome,
    modulo: u64,
) -> u64 {
    let (output, remainder) = (value / modulo, value % modulo);
    let should_round_up = match rounding {
        RoundingOutcome::RoundedUp => remainder > modulo / 2,
        RoundingOutcome::RoundedDown => remainder >= modulo / 2,
        RoundingOutcome::Exact => {
            if TIES_TO_EVEN {
                remainder > modulo / 2 || (remainder == modulo / 2 && output % 2 == 1)
            } else {
                remainder >= modulo / 2
            }
        }
    };
    output + should_round_up as u64
}

/// Computes an estimate of `ceil(log10(m * 2**k)) = ceil(log10(m) + k * log10(2))`.
/// The real value of `ceil(_)` is either this or one greater.
///
/// Largely copied from the standard library.
const fn ceil_log10_estimate(mantissa: u64, exp: i16) -> i16 {
    assert!(mantissa != 0);

    // 2^(nbits-1) < mant <= 2^nbits if mant > 0
    let nbits = 64 - (mantissa - 1).leading_zeros() as i64;
    // 1292913986 = floor(2^32 * log_10 2)
    // therefore this always underestimates (or is exact), but not much.
    (((nbits + exp as i64) * 1292913986) >> 32) as i16
}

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

/// Parsed representation of a number: `(-1)^sign * mantissa * 2**exponent`. We use the same type for
/// `f32` and `f64` for simplicity (`f32` mantissas could fit into `u32`).
#[derive(Debug, Clone, Copy)]
pub(super) struct DecomposedFloat {
    is_negative: bool,
    mantissa: u64,
    /// Does `mantissa` has the lowest possible value for normal values (i.e., `1 << 52` for `f64`
    /// and `1 << 23` for `f32`)?
    is_min_mantissa: bool,
    exponent: i16,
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
    const fn reduced(&self) -> Self {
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

    /// Converts this number to base10 *losslessly*.
    #[allow(clippy::cast_sign_loss)] // doesn't happen due to checks
    const fn to_base10(self) -> Base10Float {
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
    const fn to_ryu(self, digits: usize) -> (RyuInt, i16) {
        assert!(digits <= RyuInt::ACCURATE_DIGITS);
        let exp = ceil_log10_estimate(self.mantissa, self.exponent);
        (self.to_ryu_with_q(exp - digits as i16), exp)
    }

    /// Generalization of [`Self::to_ryu()`] that allows specifying `q`.
    const fn to_ryu_with_q(self, q: i16) -> RyuInt {
        // m * 2**k / 10**q = m * 2**(k-q) * 5**-q.
        // Multiplication by any power of 2 is trivial in `RyuInt`, and we have dedicated methods
        // to multiply by powers of 5 as well.
        RyuInt::new(self.mantissa)
            .mul_pow2(self.exponent - q)
            .mul_pow5(-q)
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
    const fn to_ryu_parts(&self, precision: usize) -> Parts {
        let (ryu, mut exp) = self.to_ryu(precision + 1);
        let (mut mantissa, rounding) = ryu.as_u64().unwrap();
        debug_assert!(mantissa >= POW10[precision]);
        debug_assert!(mantissa < POW10[precision + 2]);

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

    pub(super) const fn format_exponential_shortest(&self, args: &mut CompileArgsMut<'_>) {
        self.to_base10().format_exponential_shortest(args, self);
    }

    pub(super) const fn format_debug(&self, args: &mut CompileArgsMut<'_>) {
        self.to_base10().format_debug(args, self);
    }
}

/// Lossless base10 presentation of a floating-point value: `(-1)^sign * mantissa * 10**exponent`.
#[derive(Debug, Clone)]
struct Base10Float {
    is_negative: bool,
    mantissa: BigUint,
    exponent: i16,
}

impl Base10Float {
    /// Retains no more than the specified number of total (!) decimal digits in this value.
    /// Value after rounding may contain +1 decimal digit!
    /// Returns the exponent shift.
    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // doesn't happen
    const fn round(&mut self, precision: usize) -> (usize, RoundingOutcome) {
        let digit_count = self.mantissa.floor_digit_count();
        let mut exp_shift = 0;
        let mut rounding = RoundingOutcome::Exact;

        // Example: 12345e-7 -> 123e-5
        if digit_count > precision {
            let shift = digit_count - precision;
            rounding = self.mantissa.div_pow10_assign(shift);
            exp_shift += shift;
            self.exponent += shift as i16;
        }

        // FIXME: exp_shift is unused
        (exp_shift, rounding)
    }

    /// Writes this value in the exponential format with the provided precision (exact number of decimal
    /// digits after the decimal dot).
    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
    // ^ triggered by exponent value conversions; exponents are small enough for it not to be an issue
    #[cold]
    const fn format_exponential(mut self, args: &mut CompileArgsMut<'_>, precision: usize) {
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

    /// Computes the mantissas for the rounding range of this number, i.e. the range numbers in which
    /// have `self` as the closest presentable `f64` number.
    ///
    /// The range is computed as `self + {plus, -minus} * 2**(k - 1)`, where `k` is the original (base2) exponent,
    /// and `plus > 0`, `minus > 0` are small integers.
    #[allow(clippy::cast_sign_loss)] // doesn't happen due to checks
    const fn range_mantissas(&mut self, original: &DecomposedFloat) -> (BigUint, BigUint) {
        // Usually, the low / high neighbors of a value `m * 2**k` are `(m +- 1) * 2**k`,
        // which means that the range ends are at distances `plus = minus = 1`.
        // If `m` is the lowest possible one for normals (`2 ** 52`), then the lower neighbor
        // is actually `(2**53 - 1) * 2**(k - 1)`, which is 2 times closer to the value;
        // i.e., in this case `plus = 1`, `minus = 1/2`.
        let is_min_mantissa = original.is_min_mantissa;

        let (minus, plus) = if original.exponent > 0 {
            debug_assert!(self.exponent == 0); // by construction

            let mut pow2 = BigUint::new(1);
            if is_min_mantissa {
                if original.exponent == 1 {
                    // plus = 1, minus = 1/2. Rescale by 10 to have an integer low bound.
                    let new_mantissa = self.mantissa.as_u64() * 10;
                    self.mantissa = BigUint::new(new_mantissa);
                    self.exponent = -1;
                    return (
                        BigUint::new(new_mantissa - 5),
                        BigUint::new(new_mantissa + 10),
                    );
                }

                // Both deltas are integers, which we can directly add to the mantissa
                pow2.mul_pow2((original.exponent - 2) as usize);
                let minus = pow2;
                pow2.mul_assign(2);
                (minus, pow2)
            } else {
                pow2.mul_pow2((original.exponent - 1) as usize);
                (pow2, pow2)
            }
        } else {
            // Rescale in-place by 10 for subsequent comparison among mantissas. In case of the min mantissa,
            // we need to scale by 100 instead in order to make the lower bound mantissa integer.
            debug_assert!(self.exponent == original.exponent);

            if is_min_mantissa {
                self.mantissa.mul_assign(100);
                self.exponent -= 2;
            } else {
                self.mantissa.mul_assign(10);
                self.exponent -= 1;
            }

            let mut pow5 = BigUint::new(1);
            pow5.mul_pow5(-self.exponent as usize);
            if is_min_mantissa {
                let mut plus = pow5;
                plus.mul_assign(2);
                (pow5, plus)
            } else {
                (pow5, pow5)
            }
        };
        (self.mantissa.sub(&minus), self.mantissa.add(&plus))
    }

    /// Returns the range of floats that will round to this value, together with the possibly scaled mantissa.
    /// The returned mantissas all have the same scale (the exponent of this value) and are rounded to `u64`s.
    /// This is possible because the greatest possible number of significant digits for `f64` values
    /// is less than 19 digits that fit into `u64`.
    const fn scale_and_get_range(&mut self, _original: &DecomposedFloat) -> BoundedMantissa {
        /*
        let (mut lo, mut hi) = self.range_mantissas(original);
        // `LIMB_DECIMAL_DIGITS` is always an overkill for the number of significant digits we need to retain,
        // so start with it. This will make mantissa fit into `u64`, making its handling simpler.
        let (exp_shift, rounding) = self.round(LIMB_DECIMAL_DIGITS);
        let lo_rounding = lo.shr10_assign(exp_shift, RoundingMode::Floor);
        let hi_rounding = hi.shr10_assign(exp_shift, RoundingMode::Ceil);
        let mantissa = self.mantissa.as_u64();

        let mut lo = lo.as_u64();
        if matches!(lo_rounding, RoundingOutcome::Exact) && original.mantissa % 2 == 0 {
            // The low boundary is exact and should be included per IEEE 754. Offset by 1 to arrive
            // at the exclusive boundary.
            lo -= 1;
        }

        // `hi` can overflow `u64`. In this case, we can use `u64::MAX` since `round(value, digits) < hi`
        // would trivially hold for all LHS values.
        let (mut hi, hi_overflow) = hi.saturate_as_u64();
        if !hi_overflow
            && matches!(hi_rounding, RoundingOutcome::Exact)
            && original.mantissa % 2 == 0
        {
            hi += 1; // Exclude the exact upper bound
        }

        BoundedMantissa {
            mantissa,
            rounding,
            lo,
            hi,
        }
         */
        todo!()
    }

    /// Returns the mantissa and decimal exponent for the shortest representation of `self`.
    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // doesn't happen
    const fn shortest_parts(mut self, original: &DecomposedFloat) -> Parts {
        let (mantissa, exp_shift) = if original.mantissa == 0 {
            // Zeros cannot use general range logic, but it's not necessary anyway.
            (0, 0)
        } else {
            let bounded_mantissa = self.scale_and_get_range(original);
            let mut exp_shift = digit_count(bounded_mantissa.hi) - 1;
            let mut mantissa = bounded_mantissa.shorten();
            debug_assert!(mantissa > 0);

            // Trim trailing zeros
            while mantissa % 10 == 0 {
                mantissa /= 10;
                exp_shift += 1;
            }
            (mantissa, exp_shift)
        };
        debug_assert!(exp_shift <= i64::MAX as usize);
        let exponent = self.exponent + exp_shift as i16;
        Parts {
            is_negative: self.is_negative,
            mantissa,
            exponent,
        }
    }

    const fn format_exponential_shortest(
        self,
        args: &mut CompileArgsMut<'_>,
        original: &DecomposedFloat,
    ) {
        self.shortest_parts(original).format_exp(args);
    }

    const fn format_debug(self, args: &mut CompileArgsMut<'_>, original: &DecomposedFloat) {
        let shortest = self.shortest_parts(original);
        if shortest.exponent < -4 || shortest.exponent > 15 {
            shortest.format_exp(args);
        } else {
            shortest.format_common(args);
        }
    }
}

/// Mantissa together with exclusive boundaries on the rounding range of the corresponding floating-point value.
#[derive(Debug)]
struct BoundedMantissa {
    mantissa: u64,
    /// How was the mantissa rounded to arrive at the `u64` precision?
    rounding: RoundingOutcome,
    lo: u64,
    hi: u64,
}

impl BoundedMantissa {
    /// Technically, we don't need `mantissa` at all; we just need to find the maximum integer `k >= 0`
    /// for which there exists integer `m: lo < m * 10**k < hi`. However, most of impls (Rust included)
    /// prefer representations closer to the real value (`m * 10**k ≈ mantissa`).
    const fn shorten(self) -> u64 {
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

/// Derived parts of the formatted representation of a floating-point value.
#[derive(Debug, PartialEq)]
struct Parts {
    is_negative: bool,
    mantissa: u64,
    /// The exponent is *normalized*, i.e., the value is equal to mantissa_0 '.' mantissa_1... 'e' exponent,
    /// where mantissa_i is the i-th decimal digit of `mantissa`.
    exponent: i16,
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

/// Checks that the `value` range computed using the logic in this module is correct.
#[cfg(test)]
#[allow(clippy::cast_sign_loss)] // doesn't happen
pub(super) fn check_range(value: &DecomposedFloat) -> Result<(), TestCaseError> {
    let mut prev = *value;
    if prev.is_min_mantissa {
        prev.mantissa = 2 * prev.mantissa - 1;
        prev.exponent -= 1;
    } else {
        prev.mantissa -= 1;
    }
    let mut prev_base10 = prev.to_base10();

    let mut next = *value;
    next.mantissa += 1;
    let mut next_base10 = next.to_base10();

    let mut base10 = value.to_base10();
    let (mut lo2, mut hi2) = base10.range_mantissas(value);
    lo2.mul_assign(2);
    hi2.mul_assign(2);

    // Normalize `prev_base10` / `next_base10` to use the same exponent as `base10`.
    prop_assert!(prev_base10.exponent >= base10.exponent);
    let exp_diff = prev_base10.exponent - base10.exponent;
    if exp_diff > 0 {
        prev_base10.mantissa.mul_assign(POW10[exp_diff as usize]);
    }

    prop_assert!(next_base10.exponent >= base10.exponent);
    let exp_diff = next_base10.exponent - base10.exponent;
    if exp_diff > 0 {
        next_base10.mantissa.mul_assign(POW10[exp_diff as usize]);
    }

    prop_assert_eq!(prev_base10.mantissa.add(&base10.mantissa), lo2);
    prop_assert_eq!(next_base10.mantissa.add(&base10.mantissa), hi2);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CompileArgs, float::tests::subnormal};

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
            let rounding = shifted.div_pow10_assign(5);
            assert_eq_str(&shifted, "123456788999999989009381806681631132960319519043");
            assert_eq!(rounding, RoundingOutcome::RoundedUp);
        }
        {
            let mut shifted = base10.mantissa;
            let rounding = shifted.div_pow10_assign(8);
            assert_eq_str(&shifted, "123456788999999989009381806681631132960319519");
            assert_eq!(rounding, RoundingOutcome::RoundedDown);
        }
        {
            let mut shifted = base10.mantissa;
            let rounding = shifted.div_pow10_assign(23);
            assert_eq_str(&shifted, "123456788999999989009381806682");
            assert_eq!(rounding, RoundingOutcome::RoundedUp);
        }
        {
            let mut shifted = base10.mantissa;
            let rounding = shifted.div_pow10_assign(2 * LIMB_DECIMAL_DIGITS);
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
    fn ceil_log10_is_somewhat_accurate() {
        let est = ceil_log10_estimate(1 << 52, -52);
        assert_eq!(est, 0);
        let est = ceil_log10_estimate(3 << 51, -52); // 1.5
        assert_eq!(est, 0);

        let dec = DecomposedFloat::from_f64(1.234e3);
        let est = ceil_log10_estimate(dec.mantissa, dec.exponent);
        assert_eq!(est, 3);

        let dec = DecomposedFloat::from_f64(9.999e5);
        let est = ceil_log10_estimate(dec.mantissa, dec.exponent);
        assert_eq!(est, 6);

        let dec = DecomposedFloat::from_f64(9.999e-15);
        let est = ceil_log10_estimate(dec.mantissa, dec.exponent);
        assert_eq!(est, -14);
    }

    #[test]
    fn converting_to_ryu() {
        let dec = DecomposedFloat::from_f64(1.234567e3);
        let (ryu, exp) = dec.to_ryu(17);
        assert_eq!(exp, 3);
        let (rounded, rounding) = ryu.as_u64().unwrap();
        assert_eq!(rounded, 123456700000000001);
        assert_eq!(rounding, RoundingOutcome::RoundedUp);

        let dec = DecomposedFloat::from_f64(9.87654321e-33);
        let (ryu, exp) = dec.to_ryu(17);
        assert_eq!(exp, -32);
        let (rounded, rounding) = ryu.as_u64().unwrap();
        assert_eq!(rounded, 98765432100000002);
        assert_eq!(rounding, RoundingOutcome::RoundedUp);

        let dec = DecomposedFloat::from_f64(8.084069730840134e71);
        let (ryu, exp) = dec.to_ryu(17);
        assert_eq!(exp, 71);
        let (rounded, rounding) = ryu.as_u64().unwrap();
        assert_eq!(rounded, 808406973084013437);
        assert_eq!(rounding, RoundingOutcome::RoundedDown);

        let dec = DecomposedFloat::from_f64(8334639371270.328);
        let (ryu, exp) = dec.to_ryu(17);
        assert_eq!(exp, 12);
        let (rounded, rounding) = ryu.as_u64().unwrap();
        assert_eq!(rounded, 833463937127032812);
        assert_eq!(rounding, RoundingOutcome::RoundedDown);

        let dec = DecomposedFloat::from_f64(1.5993821910418102e16);
        let (ryu, exp) = dec.to_ryu(17);
        assert_eq!(exp, 16);
        let (rounded, rounding) = ryu.as_u64().unwrap();
        assert_eq!(rounded, 159938219104181020);
        assert_eq!(rounding, RoundingOutcome::Exact);

        let dec = DecomposedFloat::from_f64(365908254680066.56);
        let (ryu, exp) = dec.to_ryu(17);
        assert_eq!(exp, 14);
        let (rounded, rounding) = ryu.as_u64().unwrap();
        assert_eq!(rounded, 365908254680066562); // The exact mantissa is 3659082546800665625
        assert_eq!(rounding, RoundingOutcome::RoundedDown);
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
}

#[cfg(test)]
mod prop_tests {
    use core::num::FpCategory;

    use proptest::prelude::*;

    use super::*;
    use crate::CompileArgs;

    proptest! {
        #[test]
        fn ceil_log10_is_somewhat_accurate(value: f64) {
            if !matches!(value.classify(), FpCategory::Normal | FpCategory::Subnormal) {
                return Ok(());
            }

            let dec = DecomposedFloat::from_f64(value);
            let actual = ceil_log10_estimate(dec.mantissa, dec.exponent);
            let expected = value.abs().log10().ceil() as i16;
            prop_assert!(
                actual == expected || actual + 1 == expected,
                "actual={actual}, expected={expected}"
            );
        }

        #[test]
        fn ryu_conversion_is_accurate(value: f64) {
            if !matches!(value.classify(), FpCategory::Normal | FpCategory::Subnormal) {
                return Ok(());
            }

            let dec = DecomposedFloat::from_f64(value);
            let (ryu, _) = dec.to_ryu(17);
            let (rounded, _) = ryu.as_u64().unwrap();
            prop_assert!(rounded >= POW10[16], "{ryu:?}");
            prop_assert!(rounded < POW10[18], "{ryu:?}");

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
                    RoundingOutcome::RoundedUp => precise % 10 > 5,
                    RoundingOutcome::RoundedDown => precise % 10 >= 5,
                    // Round ties to even in the same way Ryu rounding works
                    RoundingOutcome::Exact => precise % 10 > 5
                        || (precise % 10 == 5 && (precise / 10) % 2 == 1)
                };
                precise /= 10;
                if should_round_up {
                    precise += 1;
                }
            } else if precise < POW10[actual_digits - 1] {
                // The rounded value may contain *less* digits than the requested amount
                // if it's an exact value.
                prop_assert_eq!(rounding, RoundingOutcome::Exact);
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
    }
}

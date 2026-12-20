#![allow(dead_code)]

use core::fmt;

use crate::CompileArgs;

/// Number of decimal digits in each [`BigUint`] limb. This is the maximum number of digits guaranteed to fit
/// into `u64`.
const LIMB_DECIMAL_DIGITS: usize = 19;
/// Base of [`BigUint`] limbs.
#[allow(clippy::cast_possible_truncation)] // doesn't happen
const LIMB_BASE: u64 = 10_u64.pow(LIMB_DECIMAL_DIGITS as u32);

// FIXME: can scale numbers by 10**q for efficiency gain. Need to efficiently compute `m * 5**a / 2**b`
//   and `m * 2**a / 5**b`.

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

const POW10: [u64; LIMB_DECIMAL_DIGITS + 1] = {
    let mut powers = [1_u64; LIMB_DECIMAL_DIGITS + 1];
    let mut i = 1;
    while i <= LIMB_DECIMAL_DIGITS {
        powers[i] = powers[i - 1] * 10;
        i += 1;
    }
    powers
};

const fn max(x: usize, y: usize) -> usize {
    if x > y { x } else { y }
}

/// Returns the number of decimal digits in `x`.
const fn digit_count(x: u64) -> usize {
    match x {
        0..=9 => 1,
        10..=99 => 2,
        100..=999 => 3,
        1_000..=9_999 => 4,
        10_000..=99_999 => 5,
        100_000..=999_999 => 6,
        1_000_000..=9_999_999 => 7,
        10_000_000..=99_999_999 => 8,
        100_000_000..=999_999_999 => 9,
        1_000_000_000..=9_999_999_999 => 10,
        10_000_000_000..=99_999_999_999 => 11,
        100_000_000_000..=999_999_999_999 => 12,
        1_000_000_000_000..=9_999_999_999_999 => 13,
        10_000_000_000_000..=99_999_999_999_999 => 14,
        100_000_000_000_000..=999_999_999_999_999 => 15,
        1_000_000_000_000_000..=9_999_999_999_999_999 => 16,
        10_000_000_000_000_000..=99_999_999_999_999_999 => 17,
        100_000_000_000_000_000..=999_999_999_999_999_999 => 18,
        1_000_000_000_000_000_000..=9_999_999_999_999_999_999 => 19,
        _ => 20,
    }
}

/// Rounding mode used in [`BigUint::shr10_assign()`].
#[derive(Debug, Clone, Copy)]
enum RoundingMode {
    /// Round towards zero.
    Floor,
    /// Round towards infinity.
    Ceil,
    /// Round to nearest, ties to even.
    Round,
}

/// Outcome of the rounding operation in [`BigUint::shr10_assign()`].
#[derive(Debug, Clone, Copy)]
enum RoundingOutcome {
    /// No rounding took place, i.e. no information about the number was lost.
    Exact,
    /// Rounding did take place.
    Rounded,
}

/// Big integers for lossless computations for naive float formatting.
///
/// Importantly, limbs are base `LIMB_BASE = 10 ** 19`, not ordinary `2 ** 64`!
#[derive(Clone, Copy, PartialEq)]
struct BigUint {
    digits: [u64; LIMB_COUNT],
    len: usize,
}

impl fmt::Debug for BigUint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut is_significant = false;
        for &limb in self.digits[..self.len].iter().rev() {
            let is_first = limb != 0 && !is_significant;
            if limb != 0 {
                is_significant = true;
            }
            if is_significant {
                if is_first {
                    write!(formatter, "{limb}")?;
                } else {
                    // Pad with zeros from the start.
                    write!(formatter, "{limb:0LIMB_DECIMAL_DIGITS$}")?;
                }
            }
        }
        Ok(())
    }
}

impl BigUint {
    /// Converts the provided integer.
    const fn new(small: u64) -> Self {
        assert!(small < LIMB_BASE);
        // We call this method with `small` being the mantissa, i.e. `small <= 2 ** 53 - 1`.

        let mut this = Self {
            digits: [0_u64; LIMB_COUNT],
            len: 1,
        };
        this.digits[0] = small;
        this
    }

    #[allow(clippy::cast_possible_truncation)] // doesn't happen due to checks
    const fn add(&self, other: &Self) -> Self {
        let mut digits = [0_u64; LIMB_COUNT];
        let mut len = max(self.len, other.len);
        let mut carry = 0;
        let mut limb_i = 0;

        while limb_i < len {
            let limb = self.digits[limb_i] as u128 + other.digits[limb_i] as u128 + carry;
            digits[limb_i] = if limb >= LIMB_BASE as u128 {
                carry = 1;
                (limb - LIMB_BASE as u128) as u64
            } else {
                carry = 0;
                limb as u64
            };
            limb_i += 1;
        }

        if carry != 0 {
            digits[len] = carry as u64;
            len += 1;
        }
        Self { digits, len }
    }

    const fn sub(&self, other: &Self) -> Self {
        debug_assert!(other.len <= self.len);

        let mut digits = [0_u64; LIMB_COUNT];
        let mut carry = 0;
        let mut limb_i = 0;
        while limb_i < self.len {
            let to_sub = other.digits[limb_i] + carry;
            digits[limb_i] = if self.digits[limb_i] >= to_sub {
                carry = 0;
                self.digits[limb_i] - to_sub
            } else {
                carry = 1;
                LIMB_BASE - to_sub + self.digits[limb_i]
            };
            limb_i += 1;
        }
        assert!(carry == 0, "underflow during subtraction");
        // Length can be overestimated, but it's OK for the use cases
        Self {
            digits,
            len: self.len,
        }
    }

    const fn mul_pow2(&mut self, mut exp: usize) {
        while exp >= 63 {
            self.mul_assign(1 << 63);
            exp -= 63;
        }
        self.mul_assign(1 << exp);
    }

    const fn mul_pow5(&mut self, mut exp: usize) {
        /// Maximum power of 5 that fits into `u64`.
        const MAX_EXP5: usize = 27;
        const POW5: [u64; MAX_EXP5 + 1] = {
            let mut powers = [1_u64; MAX_EXP5 + 1];
            let mut i = 1;
            while i <= MAX_EXP5 {
                powers[i] = powers[i - 1] * 5;
                i += 1;
            }
            powers
        };

        while exp > MAX_EXP5 {
            self.mul_assign(POW5[MAX_EXP5]);
            exp -= MAX_EXP5;
        }
        self.mul_assign(POW5[exp]);
    }

    /// Computes the number of decimal digits in this integer, i.e., `ceil(log10(_))`.
    const fn digit_count(&self) -> usize {
        let mut limb_i = self.len - 1;
        while self.digits[limb_i] == 0 {
            if limb_i == 0 {
                return 1;
            }
            limb_i -= 1;
        }

        digit_count(self.digits[limb_i]) + LIMB_DECIMAL_DIGITS * limb_i
    }

    const fn as_u64(&self) -> u64 {
        if cfg!(debug_assertions) {
            let mut i = 1;
            while i < LIMB_DECIMAL_DIGITS {
                debug_assert!(self.digits[i] == 0);
                i += 1;
            }
        }
        self.digits[0]
    }

    /// Adds a small integer to this integer in place.
    const fn add_assign(&mut self, rhs: u64) {
        debug_assert!(rhs < LIMB_BASE);

        let mut limb_i = 0;
        let mut carry = rhs;
        while limb_i < self.len {
            self.digits[limb_i] += carry;
            if self.digits[limb_i] >= LIMB_BASE {
                carry = self.digits[limb_i] - LIMB_BASE;
                self.digits[limb_i] -= LIMB_BASE;
            } else {
                carry = 0; // no need to perform further computations
                break;
            }
            limb_i += 1;
        }

        if carry > 0 {
            self.digits[limb_i] = carry;
            self.len += 1;
        }
    }

    /// Multiplies this integer by a small integer in place.
    #[allow(clippy::cast_possible_truncation)] // doesn't happen; `LIMB_BASE` fits into `u64`
    const fn mul_assign(&mut self, rhs: u64) {
        assert!(rhs > 0);
        if rhs == 1 {
            return; // No-op
        }

        let rhs = rhs as u128;
        let mut carry = 0_u128;

        let mut limb_i = 0;
        while limb_i < self.len {
            let product = self.digits[limb_i] as u128 * rhs + carry;
            carry = product / LIMB_BASE as u128;
            self.digits[limb_i] = (product % LIMB_BASE as u128) as u64;
            limb_i += 1;
        }

        if carry > 0 {
            debug_assert!(carry < LIMB_BASE as u128);
            self.digits[limb_i] = carry as u64;
            self.len += 1;
        }
    }

    /// Divides self by `10 ** shift10`, rounding per "nearest, ties to even" rule.
    const fn shr10_assign(&mut self, shift10: usize, rounding: RoundingMode) -> RoundingOutcome {
        if shift10 == 0 {
            return RoundingOutcome::Exact; // No-op shift
        }

        // Find the index of the limb with the last retained digit.
        let limb_i = shift10 / LIMB_DECIMAL_DIGITS;
        let mut shift10_in_limb = shift10 % LIMB_DECIMAL_DIGITS;
        let mut pow10_modulo = POW10[shift10_in_limb];
        let mut limb_i_with_remainder = limb_i;

        let remainder = if shift10_in_limb > 0 {
            // Modify the limbs before and including the found limb.
            let mut i = self.len - 1;
            let mut remainder = 0;
            let remainder_pow10 = POW10[LIMB_DECIMAL_DIGITS - shift10_in_limb];

            while i >= limb_i {
                let new_remainder = self.digits[i] % pow10_modulo;
                self.digits[i] = self.digits[i] / pow10_modulo + remainder * remainder_pow10;
                remainder = new_remainder;
                if i == 0 {
                    break; // avoid underflow
                }
                i -= 1;
            }
            remainder
        } else {
            shift10_in_limb = LIMB_DECIMAL_DIGITS;
            pow10_modulo = POW10[shift10_in_limb];
            limb_i_with_remainder -= 1;
            self.digits[limb_i_with_remainder] % pow10_modulo
        };

        let mut has_positive_tail = false;
        let mut i = limb_i_with_remainder;
        while i > 0 {
            i -= 1;
            if self.digits[i] != 0 {
                has_positive_tail = true;
                break;
            }
        }

        let round_up = match rounding {
            RoundingMode::Floor => false,
            RoundingMode::Ceil => remainder > 0 || has_positive_tail,
            RoundingMode::Round => {
                if remainder > pow10_modulo / 2 {
                    true
                } else if remainder == pow10_modulo / 2 {
                    // Check the remaining limbs. If any of them is positive, we always round up; if all are zero,
                    // we round up iff the last retained digit is odd ("ties to even").
                    has_positive_tail || self.digits[limb_i] % 2 != 0
                } else {
                    false
                }
            }
        };

        // Now, move all limbs if needed and zero out the unused ones.
        if limb_i > 0 {
            let mut i = 0;
            while i < self.len {
                self.digits[i] = if i + limb_i < self.len {
                    self.digits[i + limb_i]
                } else {
                    0
                };
                i += 1;
            }
        }
        self.len -= limb_i;

        if round_up {
            self.add_assign(1);
        }

        if remainder > 0 || has_positive_tail {
            RoundingOutcome::Rounded
        } else {
            RoundingOutcome::Exact
        }
    }

    /// Writes this number into `args` without any conversions.
    const fn format<const CAP: usize>(&self, mut args: CompileArgs<CAP>) -> CompileArgs<CAP> {
        let mut limb_i = self.len - 1;
        while limb_i > 0 && self.digits[limb_i] == 0 {
            limb_i -= 1;
        }

        let mut width = None;
        loop {
            let limb = self.digits[limb_i] as u128;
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
#[derive(Debug, Clone)]
struct Base10Float {
    is_negative: bool,
    mantissa: BigUint,
    exponent: i16,
}

impl Base10Float {
    /// Retains no more than the specified number of total (!) decimal digits in this value.
    /// Returns the exponent shift.
    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // doesn't happen
    const fn round(&mut self, precision: usize) -> usize {
        let mut digit_count = self.mantissa.digit_count();
        let mut exp_shift = 0;
        while digit_count > precision {
            // Example: 12345e-7 -> 123e-5
            let shift = digit_count - precision;
            self.mantissa.shr10_assign(shift, RoundingMode::Round);
            exp_shift += shift;
            self.exponent += shift as i16;

            // Corner case: as a result of rounding up, `self.mantissa` can still have more digits than necessary.
            // That's why we use a loop above, not an `if`. In practice, the loop can spin no longer than 2 iterations.
            digit_count = self.mantissa.digit_count();
        }
        exp_shift
    }

    /// Writes this value in the exponential format with the provided precision (exact number of decimal
    /// digits after the decimal dot).
    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
    // ^ triggered by exponent value conversions; exponents are small enough for it not to be an issue
    const fn format_exponential<const CAP: usize>(
        mut self,
        mut args: CompileArgs<CAP>,
        precision: usize,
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
            // Pad the mantissa with '0's if necessary
            while args.len <= start_pos + precision + 1 {
                args = args.write_char('0');
            }
        }

        args = args.write_char('e');
        // Example: 12345e-7 = 1.2345e-3
        let exponent = self.exponent as i32 + (self.mantissa.digit_count() as i32 - 1);
        args = args.write_i128(exponent as i128);
        args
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
        let is_min_mantissa = original.mantissa == 1 << 52;

        let (minus, plus) = if original.exponent > 0 {
            debug_assert!(self.exponent == 0); // by construction

            let mut pow2 = BigUint::new(1);
            if is_min_mantissa {
                if original.exponent == 1 {
                    // value == 2**53, plus = 1, minus = 1/2. Rescale by 10 to have an integer low bound.
                    debug_assert!(self.mantissa.digits[0] == 1 << 53);
                    let new_mantissa = 10 * (1 << 53);
                    self.mantissa.digits[0] = new_mantissa;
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
    const fn scale_and_get_range(&mut self, original: &DecomposedFloat) -> (u64, u64, u64) {
        const fn saturate_as_u64(value: &BigUint) -> (u64, bool) {
            if value.digits[1] != 0 {
                // It's sufficient to check the 2nd limb because high bounds are not *that* large
                // to spill into the third and following limbs.
                (u64::MAX, true)
            } else {
                (value.digits[0], false)
            }
        }

        let (mut lo, mut hi) = self.range_mantissas(original);
        // `LIMB_DECIMAL_DIGITS` is always an overkill for the number of significant digits we need to retain,
        // so start with it. This will make mantissa fit into `u64`, making its handling simpler.
        let exp_shift = self.round(LIMB_DECIMAL_DIGITS);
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
        let (mut hi, hi_overflow) = saturate_as_u64(&hi);
        if !hi_overflow
            && matches!(hi_rounding, RoundingOutcome::Exact)
            && original.mantissa % 2 == 0
        {
            hi += 1; // Exclude the exact upper bound
        }
        (lo, mantissa, hi)
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // doesn't happen
    const fn format_exponential_shortest<const CAP: usize>(
        mut self,
        mut args: CompileArgs<CAP>,
        original: &DecomposedFloat,
    ) -> CompileArgs<CAP> {
        if self.is_negative {
            args = args.write_char('-');
        }

        let (mantissa, exp_shift) = if original.mantissa == 0 {
            // Zeros cannot use general range logic, but it's not necessary anyway.
            (0, 0)
        } else {
            let (lo, mantissa, hi) = self.scale_and_get_range(original);
            let mut exp_shift = digit_count(hi) - 1;
            let mut mantissa = Self::shorten_mantissa(mantissa, lo, hi);
            debug_assert!(mantissa > 0);

            // Trim trailing zeros
            while mantissa % 10 == 0 {
                mantissa /= 10;
                exp_shift += 1;
            }
            (mantissa, exp_shift)
        };
        let start_pos = args.len;
        if mantissa >= 10 {
            args = args.write_char('.');
        }
        args = args.write_u128_generic(mantissa as u128, None);
        if mantissa >= 10 {
            // Put '.' into the correct place.
            args.buffer.swap(start_pos, start_pos + 1);
        }

        args = args.write_char('e');
        let exponent = self.exponent as i32 + exp_shift as i32;
        args.write_i128(exponent as i128)
    }

    /// Technically, we don't need `mantissa` at all; we just need to find the maximum integer `k >= 0`
    /// for which there exists integer `m: lo < m * 10**k < hi`. However, most of impls (Rust included)
    /// prefer representations closer to the real value (`m * 10**k ≈ mantissa`).
    const fn shorten_mantissa(mantissa: u64, mut lo: u64, mut hi: u64) -> u64 {
        /// Round to nearest, ties to even for a small value.
        const fn round(value: u64, modulo: u64) -> u64 {
            let (output, remainder) = (value / modulo, value % modulo);
            output + (remainder >= modulo / 2) as u64
        }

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
                    round(mantissa, POW10[trimmed_digits])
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

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        clippy::cast_sign_loss
    )]
    const fn format_debug<const CAP: usize>(self, _args: CompileArgs<CAP>) -> CompileArgs<CAP> {
        todo!()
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

        Self {
            is_negative,
            mantissa,
            exponent,
        }
    }

    #[allow(clippy::cast_possible_truncation)] // doesn't happen
    const fn reduced(&self) -> Self {
        let Self {
            mut mantissa,
            mut exponent,
            ..
        } = *self;
        let trailing_zeros = mantissa.trailing_zeros() as i16;
        exponent += trailing_zeros;
        mantissa >>= trailing_zeros;
        Self {
            mantissa,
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

    const fn format_exponential<const CAP: usize>(
        &self,
        args: CompileArgs<CAP>,
        precision: usize,
    ) -> CompileArgs<CAP> {
        self.reduced()
            .to_base10()
            .format_exponential(args, precision)
    }

    const fn format_exponential_shortest<const CAP: usize>(
        &self,
        args: CompileArgs<CAP>,
    ) -> CompileArgs<CAP> {
        self.to_base10().format_exponential_shortest(args, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use proptest::prelude::*;

    impl BigUint {
        fn parse(mut s: &str) -> Self {
            let mut digits = [0; LIMB_COUNT];
            let mut limb_i = 0;
            while !s.is_empty() {
                let tail;
                (s, tail) = s.split_at(s.len().saturating_sub(LIMB_DECIMAL_DIGITS));
                digits[limb_i] = tail.parse().expect("invalid string");
                limb_i += 1;
            }
            Self {
                digits,
                len: limb_i,
            }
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
    fn log10_ceil_is_correct() {
        for i in 0..10 {
            assert_eq!(digit_count(i), 1, "{i}");
        }
        for i in 10..100 {
            assert_eq!(digit_count(i), 2, "{i}");
        }
        for i in 100..1_000 {
            assert_eq!(digit_count(i), 3, "{i}");
        }

        for (i, value) in POW10.iter().copied().enumerate().skip(1) {
            let expected = i + 1;
            assert_eq!(digit_count(value), expected, "{value}");
            assert_eq!(digit_count(value - 1), expected - 1, "{value}");
            assert_eq!(digit_count(value + 1), expected, "{value}");
        }
        assert_eq!(digit_count(u64::MAX), 20);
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
            shifted.shr10_assign(5, RoundingMode::Round);
            assert_eq_str(&shifted, "123456788999999989009381806681631132960319519043");
        }
        {
            let mut shifted = base10.mantissa;
            shifted.shr10_assign(8, RoundingMode::Round);
            assert_eq_str(&shifted, "123456788999999989009381806681631132960319519");
        }
        {
            let mut shifted = base10.mantissa;
            shifted.shr10_assign(23, RoundingMode::Round);
            assert_eq_str(&shifted, "123456788999999989009381806682");
        }
        {
            let mut shifted = base10.mantissa;
            shifted.shr10_assign(2 * LIMB_DECIMAL_DIGITS, RoundingMode::Round);
            assert_eq_str(&shifted, "123456789000000");
        }
    }

    fn assert_eq_str(lhs: &BigUint, rhs: &str) {
        assert_eq!(*lhs, BigUint::parse(rhs));
        let buffer = lhs.format(CompileArgs::<128>::new());
        assert_eq!(buffer.as_str(), rhs);
    }

    #[test]
    fn exponential_format() {
        let value = DecomposedFloat::from_f64(1e-5);
        let args = value.format_exponential(CompileArgs::<128>::new(), 0);
        assert_eq!(args.as_str(), "1e-5");
        let args = value.format_exponential(CompileArgs::<128>::new(), 6);
        assert_eq!(args.as_str(), "1.000000e-5");

        let value = DecomposedFloat::from_f64(123e76);
        let args = value.format_exponential(CompileArgs::<128>::new(), 0);
        assert_eq!(args.as_str(), "1e78");
        let args = value.format_exponential(CompileArgs::<128>::new(), 4);
        assert_eq!(args.as_str(), "1.2300e78");

        let value = DecomposedFloat::from_f64(0.987_654_321);
        let args = value.format_exponential(CompileArgs::<128>::new(), 0);
        assert_eq!(args.as_str(), "1e0");
        let args = value.format_exponential(CompileArgs::<128>::new(), 1);
        assert_eq!(args.as_str(), "9.9e-1");
        let args = value.format_exponential(CompileArgs::<128>::new(), 3);
        assert_eq!(args.as_str(), "9.877e-1");
        let args = value.format_exponential(CompileArgs::<128>::new(), 8);
        assert_eq!(args.as_str(), "9.87654321e-1");
        let args = value.format_exponential(CompileArgs::<128>::new(), 14);
        assert_eq!(args.as_str(), "9.87654321000000e-1");

        let ridiculous_precision = "9.876543209999999461956576851662e-1";
        assert_eq!(ridiculous_precision, format!("{:.30e}", 0.987_654_321));
        let args = value.format_exponential(CompileArgs::<128>::new(), 30);
        assert_eq!(args.as_str(), ridiculous_precision);
    }

    #[test]
    fn exponential_format_zero() {
        assert_eq!(format!("{:.0e}", 0.0), "0e0");
        let value = DecomposedFloat::from_f64(0.0).to_base10();
        let args = value
            .clone()
            .format_exponential(CompileArgs::<128>::new(), 0);
        assert_eq!(args.as_str(), "0e0");

        assert_eq!(format!("{:.1e}", 0.0), "0.0e0");
        let args = value.format_exponential(CompileArgs::<128>::new(), 1);
        assert_eq!(args.as_str(), "0.0e0");
    }

    #[test]
    fn exponential_format_negative_zero() {
        assert_eq!(format!("{:.0e}", -0.0), "-0e0");
        let value = DecomposedFloat::from_f64(-0.0).to_base10();
        let args = value
            .clone()
            .format_exponential(CompileArgs::<128>::new(), 0);
        assert_eq!(args.as_str(), "-0e0");

        assert_eq!(format!("{:.1e}", -0.0), "-0.0e0");
        let args = value.format_exponential(CompileArgs::<128>::new(), 1);
        assert_eq!(args.as_str(), "-0.0e0");
    }

    #[test]
    fn exponential_format_small_value() {
        let value = -4.999_352_985_234_724e-265;

        let value = DecomposedFloat::from_f64(value).to_base10();
        let args = value.format_exponential(CompileArgs::<128>::new(), 15);
        assert_eq!(args.as_str(), "-4.999352985234724e-265");
    }

    #[test]
    fn exponential_format_subnormal() {
        let value = 1.874_979_584_405_432e-308_f64;

        assert!(value.is_subnormal());
        let value = DecomposedFloat::from_f64(value).to_base10();
        let args = value.format_exponential(CompileArgs::<128>::new(), 15);
        assert_eq!(args.as_str(), "1.874979584405432e-308");
    }

    #[test]
    fn shortest_exponential_format() {
        let value = DecomposedFloat::from_f64(1.0);
        let args = value.format_exponential_shortest(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "1e0");

        let value = DecomposedFloat::from_f64(1234.0);
        let args = value.format_exponential_shortest(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "1.234e3");

        let value = DecomposedFloat::from_f64(-0.252_525);
        let args = value.format_exponential_shortest(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "-2.52525e-1");

        let value = DecomposedFloat::from_f64(1.874_979_584_405_432e-308_f64);
        let args = value.format_exponential_shortest(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "1.874979584405432e-308");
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

    pub(super) fn subnormal(mantissa: u64) -> f64 {
        assert!(mantissa > 0 && mantissa < 1 << 52);
        let value = f64::from_bits(mantissa);
        assert!(value.is_subnormal());
        value
    }

    fn shortest_mantissa(value: f64) -> u64 {
        let value = DecomposedFloat::from_f64(value);
        let mut value_base10 = value.to_base10();
        let (lo, mantissa, hi) = value_base10.scale_and_get_range(&value);
        Base10Float::shorten_mantissa(mantissa, lo, hi)
    }

    #[allow(clippy::cast_sign_loss)] // doesn't happen
    pub(super) fn check_range(value: &DecomposedFloat) -> Result<(), TestCaseError> {
        let mut prev = *value;
        if prev.mantissa == 1 << 52 {
            prev.mantissa = (1 << 53) - 1;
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
    fn shortest_exp_format_for_subnormals() {
        for mantissa in 1..=10_000 {
            let value = subnormal(mantissa);
            let expected = format!("{value:e}");
            let decomposed = DecomposedFloat::from_f64(value);
            check_range(&decomposed).unwrap();

            let args = decomposed.format_exponential_shortest(CompileArgs::<128>::new());
            assert_eq!(args.as_str(), expected, "mantissa={mantissa}");
        }
    }

    #[allow(clippy::excessive_precision)] // used for illustration purposes
    #[test]
    fn shortest_exp_format_regression() {
        let value = -701_231_358_663_595.25; // This is the exact presentable f64 value
        assert_eq!(format!("{value:e}"), "-7.012313586635953e14");
        let value = DecomposedFloat::from_f64(value);
        check_range(&value).unwrap();
        let args = value.format_exponential_shortest(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "-7.012313586635953e14");
    }

    #[test]
    fn shortest_exp_format_zero_exponent() {
        let value = -7_103_778_753_567_618.0;
        assert_eq!(format!("{value:e}"), "-7.103778753567618e15");
        let value = DecomposedFloat::from_f64(value);
        check_range(&value).unwrap();
        let args = value.format_exponential_shortest(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "-7.103778753567618e15");
    }

    #[test]
    fn shortest_exp_format_corner_cases() {
        let value = 1.842_347_232_028_869_2e131;
        assert_eq!(format!("{value:e}"), "1.8423472320288692e131");
        let value = DecomposedFloat::from_f64(value);
        check_range(&value).unwrap();
        let args = value.format_exponential_shortest(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "1.8423472320288692e131");

        let value = -7_484_908_220_739_990.0;
        assert_eq!(format!("{value:e}"), "-7.48490822073999e15");
        let value = DecomposedFloat::from_f64(value);
        check_range(&value).unwrap();
        let args = value.format_exponential_shortest(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "-7.48490822073999e15");

        let value = -1.770_335_492_202_32e103;
        assert_eq!(format!("{value:e}"), "-1.77033549220232e103");
        let value = DecomposedFloat::from_f64(value);
        check_range(&value).unwrap();
        let args = value.format_exponential_shortest(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "-1.77033549220232e103");

        let value = -1.267_324_743_130_563e-94;
        assert_eq!(format!("{value:e}"), "-1.267324743130563e-94");
        let value = DecomposedFloat::from_f64(value);
        check_range(&value).unwrap();
        let args = value.format_exponential_shortest(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "-1.267324743130563e-94");

        let value = 3.844_682_652_369_816e17;
        assert_eq!(format!("{value:e}"), "3.844682652369816e17");
        let value = DecomposedFloat::from_f64(value);
        check_range(&value).unwrap();
        let args = value.format_exponential_shortest(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "3.844682652369816e17");

        let value = -1.4377014141938206e16;
        assert_eq!(format!("{value:e}"), "-1.4377014141938206e16");
        let value = DecomposedFloat::from_f64(value);
        let args = value.format_exponential_shortest(CompileArgs::<128>::new());
        assert_eq!(args.as_str(), "-1.4377014141938206e16");
    }

    #[allow(clippy::float_cmp)] // the entire point of the test
    pub(super) fn check_repr(value: f64, actual: &str) -> Result<(), TestCaseError> {
        let expected = format!("{value:e}");
        if actual != expected {
            println!("Found divergence from Rust: {expected} / {actual}");

            let (_, act_exp) = actual.split_once('e').unwrap();
            let (_, exp_exp) = expected.split_once('e').unwrap();
            prop_assert_eq!(act_exp, exp_exp);
            // The found representation must be shortest, i.e. have the same number of digits
            // as the standard one.
            prop_assert_eq!(actual.len(), expected.len());
            // Check that the found representation round-trips correctly to `value`
            // (which the main criteria of its correctness).
            prop_assert_eq!(value, actual.parse::<f64>()?, "{}", actual);
        }
        Ok(())
    }

    #[test]
    fn shortest_exp_format_for_smallest_mantissa() {
        let min_value = DecomposedFloat::from_f64(f64::MIN_POSITIVE);
        assert_eq!(min_value.mantissa, 1 << 52);
        let min_exponent = min_value.exponent;
        assert_eq!(min_exponent, -1_074);

        let max_value = DecomposedFloat::from_f64(f64::MAX);
        let max_exponent = max_value.exponent;
        assert_eq!(max_exponent, 971);

        let mut value_bits = 1_u64 << 52;
        for exp in min_exponent..=max_exponent {
            let value = f64::from_bits(value_bits);
            let decomposed = DecomposedFloat::from_f64(value);
            assert_eq!(decomposed.mantissa, min_value.mantissa);
            assert_eq!(decomposed.exponent, exp);

            check_range(&decomposed).unwrap();
            let args = decomposed.format_exponential_shortest(CompileArgs::<128>::new());
            check_repr(value, args.as_str()).unwrap();

            value_bits += 1 << 52; // increases exponent by 1
        }
    }
}

#[cfg(test)]
mod prop_tests {
    use super::{
        tests::{check_range, check_repr, subnormal},
        *,
    };
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn computing_range(value: f64) {
            if value != 0.0 && value.is_finite() {
                check_range(&DecomposedFloat::from_f64(value))?;
            }
        }

        #[test]
        fn exponential_formatting(value: f64, precision in 0_usize..=100) {
            let expected = format!("{value:.precision$e}");
            let base10 = DecomposedFloat::from_f64(value).to_base10();
            let args = base10.format_exponential(CompileArgs::<128>::new(), precision);
            prop_assert_eq!(args.as_str(), expected);
        }

        #[test]
        fn exponential_formatting_for_subnormals(
            mantissa in 1_u64..1 << 52,
            precision in 0_usize..=100,
        ) {
            let value = subnormal(mantissa);
            let expected = format!("{value:.precision$e}");
            let base10 = DecomposedFloat::from_f64(value).to_base10();
            let args = base10.format_exponential(CompileArgs::<128>::new(), precision);
            prop_assert_eq!(args.as_str(), expected);
        }

        #[test]
        fn shortest_exponential_formatting(value: f64) {
            let dec = DecomposedFloat::from_f64(value);
            let args = dec.format_exponential_shortest(CompileArgs::<128>::new());
            check_repr(value, args.as_str())?;
        }

        #[test]
        fn shortest_exponential_formatting_for_subnormals(mantissa in 1_u64..1 << 52) {
            let value = subnormal(mantissa);
            let dec = DecomposedFloat::from_f64(value);
            let args = dec.format_exponential_shortest(CompileArgs::<128>::new());
            check_repr(value, args.as_str())?;
        }
    }
}

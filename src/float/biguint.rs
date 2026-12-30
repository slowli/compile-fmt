//! Big unsigned integers.

use core::fmt;

use super::{RoundingOutcome, max, min};
use crate::{CompileArgs, CompileArgsMut};

/// Number of decimal digits in each [`BigUint`] limb. This is the maximum number of digits guaranteed to fit
/// into `u64`.
pub(super) const LIMB_DECIMAL_DIGITS: usize = 19;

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
/// log2(M) = log2(2 ** 53 - 1) + 1075 * log2(5) ≈ 2549.1,
/// ```
///
/// i.e., `M` has 2550 binary digits and thus fits into `ceil(2550 / 64) = 40` limbs.
const LIMB_COUNT: usize = 40;

pub(super) const POW10: [u64; LIMB_DECIMAL_DIGITS + 1] = {
    let mut powers = [1_u64; LIMB_DECIMAL_DIGITS + 1];
    let mut i = 1;
    while i <= LIMB_DECIMAL_DIGITS {
        powers[i] = powers[i - 1] * 10;
        i += 1;
    }
    powers
};

/// Big integers for lossless computations for naive float formatting.
///
/// Importantly, limbs are base `LIMB_BASE = 10 ** 19`, not ordinary `2 ** 64`!
#[derive(Clone, Copy, PartialEq)]
pub(super) struct BigUint {
    pub(super) digits: [u64; LIMB_COUNT],
    pub(super) len: usize,
}

impl fmt::Debug for BigUint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut buffer = CompileArgs::<764>::new();
        self.format(&mut buffer.as_mut(), self.floor_digit_count() + 1);
        formatter.write_str(buffer.as_str())
    }
}

impl BigUint {
    /// Converts the provided integer.
    pub(super) const fn new(small: u64) -> Self {
        let mut this = Self {
            digits: [0_u64; LIMB_COUNT],
            len: 1,
        };
        this.digits[0] = small;
        this
    }

    #[cfg(test)]
    pub(super) fn parse(mut s: &str) -> Self {
        let mut this = Self::new(0);
        let mut limb_i = 0;
        while !s.is_empty() {
            let tail;
            (s, tail) = s.split_at(s.len().saturating_sub(LIMB_DECIMAL_DIGITS));
            let decimal_limb: u64 = tail.parse().expect("invalid string");
            let mut part = Self::new(decimal_limb);
            part.mul_pow10(limb_i * LIMB_DECIMAL_DIGITS);

            this = this.add(&part);
            limb_i += 1;
        }
        this
    }

    const fn is_zero(&self) -> bool {
        self.len == 0 || (self.len == 1 && self.digits[0] == 0)
    }

    #[allow(clippy::cast_possible_truncation)] // doesn't happen due to checks
    pub(super) const fn add(&self, other: &Self) -> Self {
        let mut digits = [0_u64; LIMB_COUNT];
        let mut len = max(self.len, other.len);
        let mut carry = 0;
        let mut limb_i = 0;

        while limb_i < len {
            let limb = self.digits[limb_i] as u128 + other.digits[limb_i] as u128 + carry;
            digits[limb_i] = limb as u64;
            carry = limb >> 64;
            limb_i += 1;
        }

        if carry != 0 {
            digits[len] = carry as u64;
            len += 1;
        }
        Self { digits, len }
    }

    pub(super) const fn sub(&self, other: &Self) -> Self {
        debug_assert!(other.len <= self.len);

        let mut digits = [0_u64; LIMB_COUNT];
        let mut carry = 0;
        let mut limb_i = 0;
        while limb_i < self.len {
            let to_sub = other.digits[limb_i] + carry;
            let overflow;
            (digits[limb_i], overflow) = self.digits[limb_i].overflowing_sub(to_sub);
            carry = overflow as u64;
            limb_i += 1;
        }
        assert!(carry == 0, "underflow during subtraction");

        let mut len = self.len;
        while len > 0 && digits[len - 1] == 0 {
            len -= 1;
        }

        Self { digits, len }
    }

    /// Multiplies self by the given power of 2.
    pub(super) const fn mul_pow2(&mut self, exp: usize) {
        let shift_in_limb = exp % 64;
        if shift_in_limb != 0 {
            let mut limb_i = 0;
            let mut carry = 0;
            while limb_i < self.len {
                let next_carry = self.digits[limb_i] >> (64 - shift_in_limb);
                debug_assert!(next_carry < 1 << shift_in_limb);
                self.digits[limb_i] = self.digits[limb_i] << shift_in_limb | carry;
                carry = next_carry;
                limb_i += 1;
            }

            if carry > 0 {
                self.digits[self.len] = carry;
                self.len += 1;
            }
        }

        let limb_shift = exp / 64;
        if limb_shift > 0 {
            self.len += limb_shift;
            let mut limb_i = self.len - 1;
            loop {
                self.digits[limb_i] = self.digits[limb_i - limb_shift];
                self.digits[limb_i - limb_shift] = 0;
                if limb_i == limb_shift {
                    break;
                }
                limb_i -= 1;
            }
        }
    }

    /// Divides self by the given power of 2 rounding towards zero.
    pub(super) const fn div_pow2(&mut self, exp: usize) {
        debug_assert!(exp < 64); // Used with exp == 1 so far
        if exp == 0 || self.len == 0 {
            return; // No-op shift
        }

        let mask = (1 << exp) - 1;
        let mut limb_i = self.len - 1;
        let mut carry = 0;
        loop {
            let next_carry = self.digits[limb_i] & mask;
            self.digits[limb_i] = (self.digits[limb_i] >> exp) | (carry << (64 - exp));
            carry = next_carry;

            if limb_i == 0 {
                break;
            }
            limb_i -= 1;
        }

        if self.digits[self.len - 1] == 0 {
            self.len -= 1;
        }
    }

    pub(super) const fn mul_pow5(&mut self, mut exp: usize) {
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

    const fn mul_pow10(&mut self, mut exp: usize) {
        while exp >= LIMB_DECIMAL_DIGITS {
            self.mul_assign(POW10[LIMB_DECIMAL_DIGITS]);
            exp -= LIMB_DECIMAL_DIGITS;
        }
        self.mul_assign(POW10[exp]);
    }

    /// Estimates the number of decimal digits `k` in this integer, i.e., `ceil(log10(_))`.
    /// The real number of digits is always either `k` or `k + 1`.
    pub(super) const fn floor_digit_count(&self) -> usize {
        /// Computes `floor(log10(2**k)) = floor(k * log10(2))`.
        const fn log10_floor(k: usize) -> usize {
            debug_assert!(k < u32::MAX as usize);
            ((k as u64 * 1_292_913_987) >> 32) as usize
        }

        let limb_i = self.len - 1;
        let leading_zeros = self.digits[limb_i].leading_zeros() as usize;
        let bits = 64 - leading_zeros + limb_i * 64;
        log10_floor(bits)
    }

    pub(super) const fn is_odd(&self) -> bool {
        self.digits[0] & 1 == 1
    }

    pub(super) const fn as_u64(&self) -> u64 {
        if cfg!(debug_assertions) {
            let mut i = 1;
            while i < LIMB_DECIMAL_DIGITS {
                debug_assert!(self.digits[i] == 0);
                i += 1;
            }
        }
        self.digits[0]
    }

    pub(super) const fn saturate_as_u64(&self) -> (u64, bool) {
        if self.digits[1] != 0 {
            // It's sufficient to check the 2nd limb because high bounds are not *that* large
            // to spill into the third and following limbs.
            (u64::MAX, true)
        } else {
            (self.digits[0], false)
        }
    }

    /// Adds a small integer to this integer in place.
    pub(super) const fn add_assign(&mut self, rhs: u64) {
        let mut limb_i = 0;
        let mut carry = rhs;
        while limb_i < self.len {
            let overflow;
            (self.digits[limb_i], overflow) = self.digits[limb_i].overflowing_add(carry);
            if overflow {
                carry = 1;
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
    pub(super) const fn mul_assign(&mut self, rhs: u64) {
        assert!(rhs > 0);
        if rhs == 1 {
            return; // No-op
        }

        let rhs = rhs as u128;
        let mut carry = 0_u128;

        let mut limb_i = 0;
        while limb_i < self.len {
            let product = self.digits[limb_i] as u128 * rhs + carry;
            carry = product >> 64;
            self.digits[limb_i] = product as u64;
            limb_i += 1;
        }

        if carry > 0 {
            debug_assert!(carry <= u64::MAX as u128);
            self.digits[limb_i] = carry as u64;
            self.len += 1;
        }
    }

    /// Divides self by `rhs` rounding down (as with `/` on `u64`). Returns the division remainder.
    pub(super) const fn div_assign(&mut self, rhs: u64) -> u64 {
        assert!(rhs != 0);
        if self.len == 0 {
            return 0; // `0 / rhs` is always a no-op; handle it specially to avoid underflow later
        }

        let rhs = rhs as u128;

        let mut borrow = 0_u128;
        let mut limb_i = self.len - 1;
        loop {
            let divisor = (borrow << 64) + self.digits[limb_i] as u128;
            (self.digits[limb_i], borrow) = ((divisor / rhs) as u64, divisor % rhs);
            if limb_i == 0 {
                break;
            }
            limb_i -= 1;
        }

        // Reduce the number of limbs if appropriate.
        while self.len > 0 && self.digits[self.len - 1] == 0 {
            self.len -= 1;
        }

        borrow as u64
    }

    /// Divides self by `10 ** exp`.
    pub(super) const fn div_pow10_assign(&mut self, mut exp: usize) -> RoundingOutcome {
        if exp == 0 {
            return RoundingOutcome::Exact; // No-op division
        }

        // Multiply self by 2 to get the rounding later.
        self.mul_pow2(1);
        let mut is_rounded = false;
        while exp >= LIMB_DECIMAL_DIGITS {
            let rem = self.div_assign(POW10[LIMB_DECIMAL_DIGITS]);
            is_rounded = is_rounded || rem > 0;
            exp -= LIMB_DECIMAL_DIGITS;
        }
        let rem = self.div_assign(POW10[exp]);
        is_rounded = is_rounded || rem > 0;

        let is_rem_geq_half = self.is_odd();
        self.div_pow2(1);
        match (is_rem_geq_half, is_rounded) {
            (false, false) => RoundingOutcome::Exact,
            (false, true) => RoundingOutcome::RoundedDown,
            (true, false) => {
                // The remainder is an exact half; apply "ties to even" logic.
                if self.is_odd() {
                    self.add_assign(1);
                    RoundingOutcome::RoundedUp
                } else {
                    RoundingOutcome::RoundedDown
                }
            }
            (true, true) => {
                self.add_assign(1);
                RoundingOutcome::RoundedUp
            }
        }
    }

    /*
    /// Divides self by `10 ** shift10`, rounding per "nearest, ties to even" rule.
    pub(super) const fn shr10_assign(
        &mut self,
        shift10: usize,
        rounding: RoundingMode,
    ) -> RoundingOutcome {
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
            if round_up {
                RoundingOutcome::RoundedUp
            } else {
                RoundingOutcome::RoundedDown
            }
        } else {
            RoundingOutcome::Exact
        }
    }*/

    /// Writes this number into `args` without any conversions. `digits` must be the upper boundary
    /// on the number of digits in the number.
    ///
    /// Returns the number of digits written.
    pub(super) const fn format(&self, args: &mut CompileArgsMut<'_>, digits: usize) -> usize {
        assert!(digits > 0);

        let mut q = *self;
        *args.len += digits;
        let mut remaining_digits = digits;
        while remaining_digits != 0 {
            let rem = q.div_assign(POW10[LIMB_DECIMAL_DIGITS]);
            let chunk_digits = min(remaining_digits, LIMB_DECIMAL_DIGITS);
            *args.len -= chunk_digits;
            args.write_u128_generic(rem as u128, Some(chunk_digits));
            *args.len -= chunk_digits;
            remaining_digits -= chunk_digits;
        }

        debug_assert!(q.is_zero(), "insufficient digits for formatting value");

        // Determine leading zeros.
        let (start_pos, mut pos) = (*args.len, *args.len);
        while pos < *args.len + digits - 1 && args.buffer[pos] == b'0' {
            pos += 1;
        }

        // Restore the buffer length
        *args.len += digits;
        args.remove_range(start_pos..pos);
        *args.len - start_pos
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counting_digits() {
        assert_eq!(BigUint::new(0).floor_digit_count(), 0);
        assert_eq!(BigUint::new(1).floor_digit_count(), 0);
        assert_eq!(BigUint::new(9).floor_digit_count(), 1);
        assert_eq!(BigUint::new(10).floor_digit_count(), 1);
        assert_eq!(BigUint::new(99).floor_digit_count(), 2);
        assert_eq!(BigUint::new(100).floor_digit_count(), 2);
        assert_eq!(BigUint::new(999_999).floor_digit_count(), 6);
        assert_eq!(BigUint::new(1_000_000).floor_digit_count(), 6);
        assert_eq!(BigUint::new(999_999_999_999).floor_digit_count(), 12);
        assert_eq!(BigUint::new(1_000_000_000_000).floor_digit_count(), 12);
        assert_eq!(
            BigUint::new(999_999_999_999_999_999).floor_digit_count(),
            18
        );
        assert_eq!(
            BigUint::new(1_000_000_000_000_000_000).floor_digit_count(),
            18
        );

        let i = BigUint::parse("1000000000000000000000000");
        assert_eq!(i.floor_digit_count(), 24);
    }

    #[test]
    fn mul_pow2_works() {
        let mut value = BigUint::new(1);
        value.mul_pow2(1);
        assert_eq!(value, BigUint::new(2));
        value.mul_pow2(5);
        assert_eq!(value, BigUint::new(64));
        value.mul_pow2(10);
        assert_eq!(value, BigUint::new(65_536));
        value.mul_pow2(60);
        assert_eq!(value, BigUint::parse("75557863725914323419136"));

        let mut value = BigUint::new(14_937_649);
        value.mul_pow2(96);
        assert_eq!(
            value,
            BigUint::parse("1183482482553038168189864196192600064")
        );
    }

    #[test]
    fn div_pow2_works() {
        let mut value = BigUint::parse("11497177183628082275390625");
        value.div_pow2(1);
        assert_eq!(value, BigUint::parse("5748588591814041137695312"));
        value.div_pow2(1);
        assert_eq!(value, BigUint::parse("2874294295907020568847656"));
    }
}

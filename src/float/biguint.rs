//! Big unsigned integers.

use core::fmt;

use super::{RoundingMode, RoundingOutcome, digit_count, max};
use crate::CompileArgsMut;

/// Number of decimal digits in each [`BigUint`] limb. This is the maximum number of digits guaranteed to fit
/// into `u64`.
pub(super) const LIMB_DECIMAL_DIGITS: usize = 19;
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
    pub(super) const fn new(small: u64) -> Self {
        assert!(small < LIMB_BASE);
        // We call this method with `small` being the mantissa, i.e. `small <= 2 ** 53 - 1`.

        let mut this = Self {
            digits: [0_u64; LIMB_COUNT],
            len: 1,
        };
        this.digits[0] = small;
        this
    }

    #[cfg(test)]
    pub(super) fn parse(mut s: &str) -> Self {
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

    #[allow(clippy::cast_possible_truncation)] // doesn't happen due to checks
    pub(super) const fn add(&self, other: &Self) -> Self {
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

    pub(super) const fn sub(&self, other: &Self) -> Self {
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

    pub(super) const fn mul_pow2(&mut self, mut exp: usize) {
        while exp >= 63 {
            self.mul_assign(1 << 63);
            exp -= 63;
        }
        self.mul_assign(1 << exp);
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

    /// Computes the number of decimal digits in this integer, i.e., `ceil(log10(_))`.
    pub(super) const fn digit_count(&self) -> usize {
        let mut limb_i = self.len - 1;
        while self.digits[limb_i] == 0 {
            if limb_i == 0 {
                return 1;
            }
            limb_i -= 1;
        }

        digit_count(self.digits[limb_i]) + LIMB_DECIMAL_DIGITS * limb_i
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
    }

    /// Writes this number into `args` without any conversions.
    pub(super) const fn format(&self, args: &mut CompileArgsMut<'_>) {
        let mut limb_i = self.len - 1;
        while limb_i > 0 && self.digits[limb_i] == 0 {
            limb_i -= 1;
        }

        let mut width = None;
        loop {
            let limb = self.digits[limb_i] as u128;
            args.write_u128_generic(limb, width);

            if limb_i == 0 {
                break;
            }
            limb_i -= 1;
            width = Some(LIMB_DECIMAL_DIGITS); // pad all subsequent limbs with zeros
        }
    }
}

//! Test-only big integer functionality to check main logic (mostly for shortest exponential formatting).

use core::{cmp, error::Error, fmt, str::FromStr};

use proptest::{prelude::TestCaseError, prop_assert, prop_assert_eq};

use super::{
    BoundedMantissa, DecomposedFloat, Parts, RoundingMode, RoundingOutcome,
    base10::Base10Float,
    biguint::{BigUint, POW10},
    round,
    ryu::RyuInt,
};
use crate::float::biguint::{LIMB_COUNT, LIMB_DECIMAL_DIGITS};

/// Returns the number of decimal digits in `x`.
fn digit_count(x: u64) -> usize {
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

impl BigUint {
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

    #[allow(clippy::cast_possible_truncation)] // doesn't happen due to checks
    fn add(&self, other: &Self) -> Self {
        let mut digits = [0_u64; LIMB_COUNT];
        let mut len = self.len.max(other.len);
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

    fn sub(&self, other: &Self) -> Self {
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

    fn mul_pow10(&mut self, mut exp: usize) {
        while exp >= LIMB_DECIMAL_DIGITS {
            self.mul_assign(POW10[LIMB_DECIMAL_DIGITS]);
            exp -= LIMB_DECIMAL_DIGITS;
        }
        self.mul_assign(POW10[exp]);
    }

    pub(super) fn as_u64(&self) -> u64 {
        if cfg!(debug_assertions) {
            let mut i = 1;
            while i < LIMB_DECIMAL_DIGITS {
                debug_assert!(self.digits[i] == 0);
                i += 1;
            }
        }
        self.digits[0]
    }

    pub(super) fn saturate_as_u64(&self) -> (u64, bool) {
        if self.digits[1] != 0 {
            // It's sufficient to check the 2nd limb because high bounds are not *that* large
            // to spill into the third and following limbs.
            (u64::MAX, true)
        } else {
            (self.digits[0], false)
        }
    }
}

impl Base10Float {
    /// Computes the mantissas for the rounding range of this number, i.e. the range numbers in which
    /// have `self` as the closest presentable `f64` number.
    ///
    /// The range is computed as `self + {plus, -minus} * 2**(k - 1)`, where `k` is the original (base2) exponent,
    /// and `plus > 0`, `minus > 0` are small integers.
    #[allow(clippy::cast_sign_loss)] // doesn't happen due to checks
    pub(super) fn range_mantissas(&mut self, original: &DecomposedFloat) -> (BigUint, BigUint) {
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
    pub(super) fn scale_and_get_range(&mut self, original: &DecomposedFloat) -> BoundedMantissa {
        let (mut lo, mut hi) = self.range_mantissas(original);
        // `LIMB_DECIMAL_DIGITS` is always an overkill for the number of significant digits we need to retain,
        // so start with it. This will make mantissa fit into `u64`, making its handling simpler.
        let (exp_shift, rounding) = self.round(RyuInt::ACCURATE_DIGITS);
        let lo_rounding = lo.div_pow10_assign(exp_shift, RoundingMode::Floor);
        let hi_rounding = hi.div_pow10_assign(exp_shift, RoundingMode::Ceil);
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
    }

    /// Returns the mantissa and decimal exponent for the shortest representation of `self`.
    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // doesn't happen
    pub(super) fn shortest_parts(mut self, original: &DecomposedFloat) -> Parts {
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
        debug_assert!(exp_shift <= i16::MAX as usize);
        let exponent = self.exponent + exp_shift as i16;
        Parts {
            is_negative: self.is_negative,
            mantissa,
            exponent,
        }
    }
}

impl BoundedMantissa {
    pub(super) fn scale_down(&mut self) {
        self.lo /= 10;
        self.hi = if self.hi % 10 == 0 {
            self.hi / 10
        } else {
            1 + self.hi / 10
        };
        let old_mantissa = self.mantissa;
        self.mantissa = round::<true>(self.mantissa, self.rounding, 10);

        // If we performed any rounding, it overrides the previous one. Otherwise, the previous rounding stays.
        self.rounding = match (self.mantissa * 10).cmp(&old_mantissa) {
            cmp::Ordering::Less => RoundingOutcome::RoundedDown,
            cmp::Ordering::Greater => RoundingOutcome::RoundedUp,
            cmp::Ordering::Equal => self.rounding,
        };
    }
}

pub(super) fn subnormal(mantissa: u64) -> f64 {
    assert!(mantissa > 0 && mantissa < 1 << 52);
    let value = f64::from_bits(mantissa);
    assert!(value.is_subnormal());
    value
}

/// Checks that the `value` range computed using the logic in this module is correct.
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

pub(super) fn check_repr<T>(value: T, actual: &str) -> Result<(), TestCaseError>
where
    T: fmt::Debug + fmt::LowerExp + FromStr<Err: Error> + PartialEq,
{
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
        prop_assert_eq!(value, actual.parse::<T>()?, "{}", actual);
    }
    Ok(())
}

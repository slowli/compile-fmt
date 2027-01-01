//! Approximate big integer arithmetic used for shortest exp representation as per Ryu algorithm.

use super::{Rounding, RoundingMode, biguint::BigUint};

/// Maximum power of 5 that fits into `u64`.
const MAX_U64_EXP5: usize = 26;
/// Small powers of 5 that fit into `u64`.
const SMALL_POW5: [u64; MAX_U64_EXP5 + 1] = {
    let mut powers = [1; MAX_U64_EXP5 + 1];
    let mut i = 1;
    while i <= MAX_U64_EXP5 {
        powers[i] = powers[i - 1] * 5;
        i += 1;
    }
    powers
};

#[allow(clippy::cast_possible_truncation)] // intentional
const fn limbs_from_products(lo: u128, mid: u128, hi: u128) -> [u64; 4] {
    let a = lo as u64;
    let (b, overflow) = ((lo >> 64) as u64).overflowing_add(mid as u64);

    let (c_part, overflow_part) = ((mid >> 64) as u64).overflowing_add(overflow as u64);
    let (c, overflow) = c_part.overflowing_add(hi as u64);
    let overflow = overflow || overflow_part;

    let d = (hi >> 64) as u64 + overflow as u64;
    [a, b, c, d]
}

const fn combine_bits(hi: u64, lo: u64, hi_bits: u32) -> u64 {
    assert!(0 < hi_bits && hi_bits <= 64);
    let hi_part = hi << (64 - hi_bits);
    let lo_part = if hi_bits == 64 { 0 } else { lo >> hi_bits };
    hi_part | lo_part
}

/// Computes `ceil(log2(5**k)) = ceil(5 * log2(5))` with integer arithmetic.
const fn ceil_log2_exp5(exp: usize) -> usize {
    /// ceil(log2(5) * 2**30)
    const CEIL_LOG2_5_SCALED: u64 = 2_493_151_308;

    assert!(exp < 1_000);
    ((exp as u64 * CEIL_LOG2_5_SCALED) >> 30) as usize + 1
}

/// Approximate number for fast multiplication:
///
/// ```text
/// value = (lo + hi * 2**64) * 2**exp.
/// ```
///
/// `exp` may be negative (used e.g., for `1 / 5**k` approximations).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct RyuInt {
    /// Lower mantissa bits.
    lo: u64,
    /// Upper mantissa bits.
    hi: u64,
    /// Power of 2 exponent of the number.
    exp: i16,
}

impl RyuInt {
    /// Number of accurate decimal digits retained for implemented arithmetic operations on `f64` inputs.
    pub(super) const ACCURATE_DIGITS: usize = 18;

    pub(super) const fn new(small: u64) -> Self {
        Self {
            lo: small,
            hi: 0,
            exp: 0,
        }
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // doesn't happen
    const fn from_big(big: &BigUint) -> Self {
        if big.len <= 2 {
            return Self {
                lo: big.digits[0],
                hi: big.digits[1],
                exp: 0,
            };
        }

        let mut this = Self::from_limbs([
            big.digits[big.len - 3],
            big.digits[big.len - 2],
            big.digits[big.len - 1],
            0,
        ]);
        this.exp += 64 * (big.len - 3) as i16;
        this
    }

    #[allow(clippy::cast_possible_truncation)] // doesn't happen
    const fn from_limbs([a, b, c, d]: [u64; 4]) -> Self {
        const fn get_bit(x: u64, bit: u32) -> bool {
            let mask = 1 << bit;
            x & mask != 0
        }

        const fn add_and_shift(lo: u64, hi: u64, carry: bool) -> (u64, u64, i16) {
            let (mut lo, carry) = lo.overflowing_add(carry as u64);
            let (hi, carry) = hi.overflowing_add(carry as u64);
            if carry {
                debug_assert!(hi == 0 && lo == 0);
                lo = 1;
            }
            (lo, hi, if carry { 128 } else { 0 })
        }

        if d == 0 {
            if c == 0 {
                return Self {
                    lo: a,
                    hi: b,
                    exp: 0,
                };
            }

            let shift = c.leading_zeros();
            let hi = combine_bits(c, b, 64 - shift);
            let lo = combine_bits(b, a, 64 - shift);
            let should_round_up = get_bit(a, 63 - shift);
            let (lo, hi, exp_shift) = add_and_shift(lo, hi, should_round_up);

            return Self {
                lo,
                hi,
                exp: (64 - shift) as i16 + exp_shift,
            };
        }

        let shift = d.leading_zeros();
        let hi = combine_bits(d, c, 64 - shift);
        let lo = combine_bits(c, b, 64 - shift);
        let should_round_up = get_bit(b, 63 - shift);
        let (lo, hi, exp_shift) = add_and_shift(lo, hi, should_round_up);

        Self {
            lo,
            hi,
            exp: (128 - shift) as i16 + exp_shift,
        }
    }

    pub(super) const fn mul(&self, other: &Self) -> Self {
        let lo = self.lo as u128 * other.lo as u128;
        let mid1 = self.lo as u128 * other.hi as u128;
        let mid2 = self.hi as u128 * other.lo as u128;
        let (mid, mid_overflow) = mid1.overflowing_add(mid2);
        let hi = self.hi as u128 * other.hi as u128 + ((mid_overflow as u128) << 64);

        let limbs = limbs_from_products(lo, mid, hi);
        let mut product = Self::from_limbs(limbs);
        product.exp += self.exp + other.exp;
        product
    }

    /// Returns `5 ** exp`.
    const fn pow5_positive(exp: usize) -> Self {
        const POW5_16: RyuInt = RyuInt::new(SMALL_POW5[15] * 5);
        const POW5_32: RyuInt = POW5_16.mul(&POW5_16);
        const POW5_64: RyuInt = POW5_32.mul(&POW5_32);
        const POW5_128: RyuInt = POW5_64.mul(&POW5_64);
        const POW5_256: RyuInt = POW5_128.mul(&POW5_128);

        assert!(exp < 512);
        let mut this = Self::new(SMALL_POW5[exp & 15]);
        if exp & 16 != 0 {
            this = this.mul(&POW5_16);
        }
        if exp & 32 != 0 {
            this = this.mul(&POW5_32);
        }
        if exp & 64 != 0 {
            this = this.mul(&POW5_64);
        }
        if exp & 128 != 0 {
            this = this.mul(&POW5_128);
        }
        if exp & 256 != 0 {
            this = this.mul(&POW5_256);
        }
        this
    }

    /// Computes `5 ** -exp` slowly, by using `BigUint`.
    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // doesn't happen
    const fn inv_pow5_slow(exp: usize) -> Self {
        // Find `k` such that `2**k / 5**exp >= 2*128`; `k >= 128 + exp * log2(5)`.
        let k = 128 + ceil_log2_exp5(exp);
        let mut big = BigUint::new(1);
        big.mul_pow2(k + 1);

        let mut i = exp;
        while i >= MAX_U64_EXP5 {
            big.div_assign(SMALL_POW5[MAX_U64_EXP5]);
            i -= MAX_U64_EXP5;
        }
        big.div_assign(SMALL_POW5[i]);

        // `big` is now 2 times the expected number, so we use its oddity to determine whether to round up.
        let should_round_up = big.is_odd();
        big.div_pow2(1);
        if should_round_up {
            big.add_assign(1);
        }

        let mut this = Self::from_big(&big);
        this.exp -= k as i16;
        this
    }

    const fn inv_pow5(exp: usize) -> Self {
        const SMALL_INV_POW5: [RyuInt; 16] = {
            let mut powers = [RyuInt::new(1); 16];
            let mut i = 1;
            while i < 16 {
                powers[i] = RyuInt::inv_pow5_slow(i);
                i += 1;
            }
            powers
        };
        const INV_POW5_16: RyuInt = RyuInt::inv_pow5_slow(16);
        const INV_POW5_32: RyuInt = RyuInt::inv_pow5_slow(32);
        const INV_POW5_64: RyuInt = RyuInt::inv_pow5_slow(64);
        const INV_POW5_128: RyuInt = RyuInt::inv_pow5_slow(128);
        const INV_POW5_256: RyuInt = RyuInt::inv_pow5_slow(256);

        assert!(exp < 512);
        let mut this = SMALL_INV_POW5[exp & 15];
        if exp & 16 != 0 {
            this = this.mul(&INV_POW5_16);
        }
        if exp & 32 != 0 {
            this = this.mul(&INV_POW5_32);
        }
        if exp & 64 != 0 {
            this = this.mul(&INV_POW5_64);
        }
        if exp & 128 != 0 {
            this = this.mul(&INV_POW5_128);
        }
        if exp & 256 != 0 {
            this = this.mul(&INV_POW5_256);
        }
        this
    }

    pub(super) const fn mul_pow2(&self, exp: i16) -> Self {
        Self {
            exp: self.exp.checked_add(exp).expect("exponent overflow"),
            ..*self
        }
    }

    #[allow(clippy::cast_sign_loss)] // guarded by check
    const fn pow5(exp: i16) -> Self {
        if exp >= 0 {
            Self::pow5_positive(exp as usize)
        } else {
            Self::inv_pow5((-exp) as usize)
        }
    }

    /// Rounds towards zero. Returns `None` on overflow, and the value + the most significant truncated digit
    /// (0 = false, 1 = true) otherwise.
    #[allow(clippy::cast_sign_loss)] // guarded by check
    #[allow(clippy::cast_possible_truncation)] // intentional
    const fn as_u64(&self) -> Option<(u64, bool)> {
        if self.exp >= 64 {
            None
        } else if self.exp >= 0 {
            if self.hi != 0 {
                return None;
            }
            let Some(value) = self.lo.checked_shl(self.exp as u32) else {
                return None;
            };
            Some((value, false))
        } else {
            let shift = -self.exp as u32; // > 0
            let mantissa = self.lo as u128 + ((self.hi as u128) << 64);

            let half = 1_u128 << (shift - 1);
            let is_geq_half = mantissa & half != 0;
            let mantissa = mantissa >> shift;

            if mantissa > u64::MAX as u128 {
                None
            } else {
                Some((mantissa as u64, is_geq_half))
            }
        }
    }
}

/// `2 ** exp2 * 5 ** exp5`, with exponents retained.
#[derive(Debug)]
pub(super) struct RyuMultiplier {
    value: RyuInt,
    exp2: i16,
    exp5: i16,
}

impl RyuMultiplier {
    pub(super) const fn new(exp2: i16, exp5: i16) -> Self {
        Self {
            value: RyuInt::pow5(exp5).mul_pow2(exp2),
            exp2,
            exp5,
        }
    }

    /// Computes the kind of a result of multiplying `self` by `mantissa * 2 ** exp2`.
    ///
    /// We need this because of lossy multiplication arithmetic. We might obtain a value very close
    /// to an integer or a half as a result of multiplication, but not exactly equal to it. In this case,
    /// we need to distinguish the cases when the value is exactly an integer (or has 1/2 fractional part),
    /// because it influences behavior on ties.
    #[allow(clippy::cast_sign_loss)] // guarded by check
    const fn mul_kind(&self, mantissa: u64, exp2: i16) -> FractionKind {
        let mut kind = FractionKind::new(mantissa, self.exp2 + exp2);
        if !matches!(kind, FractionKind::NotIntOrHalf) {
            let pow5_divides_mantissa = if self.exp5 < 0 {
                let exp5 = (-self.exp5) as usize;
                if exp5 < SMALL_POW5.len() {
                    mantissa % SMALL_POW5[exp5] == 0
                } else {
                    false // `5 ** exp5` is too large, thus it cannot divide `mantissa`
                }
            } else {
                true
            };

            if !pow5_divides_mantissa {
                kind = FractionKind::NotIntOrHalf;
            }
            // Else, the result is retained.
        }
        kind
    }

    /// Multiplies `self` by `mantissa * 2 ** exp2` and then rounds the obtained value to an integer.
    /// `exp2` is in `-2..=0`.
    ///
    /// Returns `None` on overflow, i.e. if the multiplication result doesn't fit into `u64` after rounding.
    pub(super) const fn mul(
        &self,
        mantissa: u64,
        exp2: i16,
        rounding_mode: RoundingMode,
    ) -> Option<(u64, Rounding)> {
        let result_kind = self.mul_kind(mantissa, exp2);
        let value = self.value.mul(&RyuInt::new(mantissa)).mul_pow2(exp2);
        let Some((value, is_geq_half)) = value.as_u64() else {
            return None;
        };

        let should_round_up = match result_kind {
            FractionKind::Int => {
                let value = value + is_geq_half as u64;
                return Some((value, Rounding::Exact));
            }
            FractionKind::Half => {
                // This is the only case when "ties to even" may be triggered
                match rounding_mode {
                    RoundingMode::Floor => false,
                    RoundingMode::Ceil => true,
                    RoundingMode::Round => value % 2 == 1,
                }
            }
            FractionKind::NotIntOrHalf => {
                match rounding_mode {
                    RoundingMode::Floor => false,
                    RoundingMode::Ceil => true, // value is not an int
                    RoundingMode::Round => is_geq_half, // no tie, so `is_geq_half` means `{value} > 0.5`.
                }
            }
        };
        let value = value + should_round_up as u64;
        let rounding = if should_round_up {
            Rounding::RoundedUp
        } else {
            Rounding::RoundedDown
        };
        Some((value, rounding))
    }
}

/// Fraction kind used in the rounding logic.
#[derive(Debug, PartialEq)]
enum FractionKind {
    /// The fraction is an integer.
    Int,
    /// The fraction has a half fractional part (e.g., 5/2).
    Half,
    /// The fraction is neither an integer nor has a half fractional part.
    NotIntOrHalf,
}

impl FractionKind {
    /// Computes the kind of `mantissa * 2**exp2` fraction.
    #[allow(clippy::cast_sign_loss)] // guarded by check
    const fn new(mantissa: u64, exp2: i16) -> Self {
        if exp2 >= 0 {
            return FractionKind::Int;
        }

        let exp2 = (-exp2) as usize; // > 0
        if exp2 <= 63 {
            let remainder_mask = (1_u64 << exp2) - 1;
            let remainder = mantissa & remainder_mask;
            if remainder == 0 {
                FractionKind::Int
            } else if remainder == 1_u64 << (exp2 - 1) {
                FractionKind::Half
            } else {
                FractionKind::NotIntOrHalf
            }
        } else if exp2 == 64 {
            // Can only get a half
            if mantissa == 1_u64 << 63 {
                FractionKind::Half
            } else {
                FractionKind::NotIntOrHalf
            }
        } else {
            FractionKind::NotIntOrHalf // `2 ** exp2` is too large
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{super::biguint::BigUint, *};
    use crate::float::DecomposedFloat;

    #[test]
    fn combining_bits() {
        let (lo, hi) = (0, 1);
        let combined = combine_bits(hi, lo, 1);
        assert_eq!(combined, 1 << 63);
        let combined = combine_bits(hi, lo, 2);
        assert_eq!(combined, 1 << 62);
        let combined = combine_bits(hi, lo, 63);
        assert_eq!(combined, 2);
        let combined = combine_bits(hi, lo, 64);
        assert_eq!(combined, 1);
    }

    #[test]
    fn powers_of_5_by_multiplication() {
        let mut x = RyuInt::new(5);
        let mut y = BigUint::new(5);
        for exp5 in 1..=1_000 {
            let from_big = RyuInt::from_big(&y);
            assert!(
                check_close(&x, &from_big, 256),
                "exp5={exp5}: big={y:?}, x={x:?}, from_big={from_big:?}"
            );

            x = x.mul(&RyuInt::new(5));
            y.mul_pow5(1);
        }
    }

    fn check_close(lhs: &RyuInt, rhs: &RyuInt, acceptable_diff: u64) -> bool {
        if lhs.exp != rhs.exp || lhs.hi != rhs.hi {
            return false;
        }
        let lo_diff = lhs.lo.abs_diff(rhs.lo);
        lo_diff <= acceptable_diff
    }

    #[test]
    fn powers_of_5_fast() {
        for exp5 in 1..512 {
            let actual = RyuInt::pow5_positive(exp5);
            let mut big = BigUint::new(1);
            big.mul_pow5(exp5);
            let expected = RyuInt::from_big(&big);
            assert!(
                check_close(&actual, &expected, 2),
                "exp5={exp5}: big={big:?}, actual={actual:?}, expected={expected:?}"
            );
        }
    }

    #[test]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::cast_sign_loss
    )] // doesn't happen
    fn ceil_log2_exp5_is_accurate() {
        for exp in 1..1_000 {
            let expected = (exp as f64 * 5.0_f64.log2()).ceil() as usize;
            let actual = ceil_log2_exp5(exp);
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn inv_pow5_is_accurate() {
        let pow_fns = [
            ("slow", RyuInt::inv_pow5_slow as fn(_) -> _, 2),
            ("fast", RyuInt::inv_pow5, 3),
        ];
        for (name, pow, max_diff) in pow_fns {
            println!("Testing {name}");
            for exp in 1..512 {
                let actual = pow(exp);
                let one = actual.mul(&RyuInt::pow5_positive(exp));

                assert!(one.exp <= 0, "exp={exp}: actual={actual:?}, one={one:?}");
                assert!(one.exp >= -128, "exp={exp}: actual={actual:?}, one={one:?}");
                let mantissa = (u128::from(one.hi) << 64) + u128::from(one.lo);

                let diff = if one.exp == -128 {
                    mantissa.abs_diff(u128::MAX) + 1
                } else {
                    mantissa.abs_diff(1 << -one.exp)
                };
                assert!(
                    diff <= max_diff,
                    "exp={exp}: actual={actual:?}, one={one:?}, diff={diff}"
                );
            }
        }
    }

    #[test]
    fn rounding_to_half() {
        let dec = DecomposedFloat::from_f64(-694_740_261_748_500.0);
        let exp10_estimate = 15;
        let q = exp10_estimate - 12;
        let multiplier = RyuMultiplier::new(dec.exponent - q, -q);
        assert_eq!(multiplier.exp2, -6);
        assert_eq!(multiplier.exp5, -3);

        let div_res = FractionKind::new(dec.mantissa, multiplier.exp2);
        assert_eq!(div_res, FractionKind::Half);
        let div_res = multiplier.mul_kind(dec.mantissa, 0);
        assert_eq!(div_res, FractionKind::Half);

        let value = multiplier
            .mul(dec.mantissa, 0, RoundingMode::Round)
            .unwrap();
        assert_eq!(value, (694_740_261_748, Rounding::RoundedDown));
    }
}

#[cfg(test)]
mod prop_tests {
    use proptest::{bits, prelude::*};

    use super::*;

    proptest! {
        #[test]
        #[allow(clippy::cast_possible_truncation)] // intentional
        fn combining_bits(bits in bits::u128::ANY, hi_bits in 1_u32..=64) {
            let (lo, hi) = (bits as u64, (bits >> 64) as u64);
            let actual = combine_bits(hi, lo, hi_bits);
            let expected = (bits >> hi_bits) as u64;
            prop_assert_eq!(actual, expected);
        }
    }
}

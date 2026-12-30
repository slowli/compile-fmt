//! Compile-time floating point number formatting.

use core::num::FpCategory;

use self::decoding::DecomposedFloat;
use crate::{
    CompileArgsMut,
    format::{ConstDefault, FormatArgument},
};

mod biguint;
mod decoding;
#[cfg(test)]
mod prop_tests;
mod ryu;
#[cfg(test)]
mod tests;

// FIXME: can scale numbers by 10**q for efficiency gain. Need to efficiently compute `m * 5**a / 2**b`
//   and `m * 2**a / 5**b`. Further, we only need `u128` precision (Ryu paper). As-is, the approach is ~10-50x slower than `std` for `{:e}` formatting,
//   but is up to 5x (!) faster for ridiculous precisions like `{:.100e}`.

const fn max(x: usize, y: usize) -> usize {
    if x > y { x } else { y }
}

const fn min(x: usize, y: usize) -> usize {
    if x < y { x } else { y }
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

/// Floating point types.
pub trait FloatingPoint: FormatArgument<Details = FloatFormat> {
    /// Maximum mantissa precision for the shortest exponential representation.
    #[doc(hidden)] // implementation detail
    const MAX_SHORTEST_PRECISION: usize;
    /// Maximum exponent length in bytes (including 'e' char).
    #[doc(hidden)] // implementation detail
    const MAX_EXP_LEN: usize;
    /// Maximum length of the debug representation, excluding the sign.
    #[doc(hidden)] // implementation detail
    const MAX_DEBUG_LEN_WITHOUT_SIGN: usize;
}

impl FloatingPoint for f32 {
    const MAX_SHORTEST_PRECISION: usize = 8; // e.g., in 1.40001925e-14
    const MAX_EXP_LEN: usize = 4; // "e-38"

    // e.g., on 5e15 = 5000000000000000.0. This is longer than small values using the common format
    // 0.000<9 digits> = 14 chars, and the exponential format (also 14 chars per computations below).
    const MAX_DEBUG_LEN_WITHOUT_SIGN: usize = 18;
}

impl FloatingPoint for f64 {
    const MAX_SHORTEST_PRECISION: usize = 16; // e.g., in 2.5504650947068237e163
    const MAX_EXP_LEN: usize = 5; // "e-308"

    // The worst case for the common format is a 17-digit mantissa with `e-4`,
    // which leads to a `0.000<17 digits>` form (total 22 chars / bytes), while the exponential
    // format has up to 23 chars / bytes per calculations below.
    const MAX_DEBUG_LEN_WITHOUT_SIGN: usize = 23;
}

#[derive(Debug, Clone, Copy, Default)]
enum FloatFormatInner {
    /// Exponential format (`{:e}`) with optional precision.
    Exp(Option<usize>),
    /// Debug format (`{:?}`).
    #[default]
    Debug,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FloatFormat {
    inner: FloatFormatInner,
}

impl ConstDefault for FloatFormat {
    const DEFAULT: Self = Self {
        inner: FloatFormatInner::Debug,
    };
}

impl FloatFormat {
    pub(crate) const fn exp(precision: Option<usize>) -> Self {
        Self {
            inner: FloatFormatInner::Exp(precision),
        }
    }

    pub(crate) const fn capacity<T: FloatingPoint>(&self, is_negative: bool) -> usize {
        let mantissa_capacity = match self.inner {
            FloatFormatInner::Debug => {
                return (is_negative as usize) + T::MAX_DEBUG_LEN_WITHOUT_SIGN;
            }
            FloatFormatInner::Exp(None) => 2 + T::MAX_SHORTEST_PRECISION,
            FloatFormatInner::Exp(Some(0)) => 1,
            FloatFormatInner::Exp(Some(precision)) => 2 + precision,
        };
        (is_negative as usize) + mantissa_capacity + T::MAX_EXP_LEN
    }

    const fn value_len<T: FloatingPoint>(&self, cat: FpCategory, is_negative: bool) -> usize {
        match cat {
            FpCategory::Infinite if is_negative => 4,    // "-Inf"
            FpCategory::Infinite | FpCategory::Nan => 3, // "Inf" / "NaN"
            FpCategory::Zero
                if matches!(
                    self.inner,
                    FloatFormatInner::Debug | FloatFormatInner::Exp(None | Some(0))
                ) =>
            {
                is_negative as usize + 3 // sign + 0.0 / sign + 0e0
            }
            _ => self.capacity::<T>(is_negative),
        }
    }

    pub(crate) const fn f32_len(&self, value: f32) -> usize {
        self.value_len::<f32>(value.classify(), value.is_sign_negative())
    }

    pub(crate) const fn f64_len(&self, value: f64) -> usize {
        self.value_len::<f64>(value.classify(), value.is_sign_negative())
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
#[derive(Debug, Clone, Copy, PartialEq)]
enum RoundingOutcome {
    /// No rounding took place, i.e. no information about the number was lost.
    Exact,
    /// The value was rounded down (towards zero).
    RoundedDown,
    /// The value was rounded up (towards infinity).
    RoundedUp,
}

impl CompileArgsMut<'_> {
    pub(crate) const fn write_f32(&mut self, value: f32, format: FloatFormat) {
        if let Some(special) = Self::special_repr(value.classify(), value.is_sign_negative()) {
            self.write_str_bytes(special.as_bytes());
            return;
        }
        DecomposedFloat::from_f32(value).format(self, format)
    }

    const fn special_repr(cls: FpCategory, is_negative: bool) -> Option<&'static str> {
        match cls {
            FpCategory::Infinite => Some(if is_negative { "-inf" } else { "inf" }),
            FpCategory::Nan => Some("NaN"),
            FpCategory::Zero | FpCategory::Subnormal | FpCategory::Normal => {
                None // proceed with formatting
            }
        }
    }

    pub(crate) const fn write_f64(&mut self, value: f64, format: FloatFormat) {
        if let Some(special) = Self::special_repr(value.classify(), value.is_sign_negative()) {
            self.write_str_bytes(special.as_bytes());
            return;
        }
        DecomposedFloat::from_f64(value).format(self, format)
    }
}

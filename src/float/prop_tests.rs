//! Property testing for floating-point formatting.

use core::{error::Error, fmt, str::FromStr};

use proptest::{option, prelude::*};

use super::{
    testonly::{check_range, check_repr, subnormal},
    *,
};
use crate::CompileArgs;

fn check_debug_format<T>(value: T, decompose: fn(T) -> DecomposedFloat) -> Result<(), TestCaseError>
where
    T: Copy + fmt::Debug + fmt::LowerExp + FromStr<Err: Error> + PartialEq,
{
    let expected = format!("{value:?}");
    let dec = decompose(value);
    let mut args = CompileArgs::<128>::new();
    dec.format_debug(&mut args.as_mut());
    if expected.contains('e') {
        check_repr(value, args.as_str())?;
    } else {
        let actual = args.as_str();
        prop_assert!(!actual.contains('e'), "{actual}");
        if actual != expected {
            println!("Found common format divergence: {actual} / {expected}");
            prop_assert_eq!(actual.len(), expected.len());
            prop_assert_eq!(actual.parse::<T>()?, value);
        }
    }
    Ok(())
}

fn check_shortest_precision<T>(value: T, max_precision: usize) -> Result<(), TestCaseError>
where
    T: fmt::LowerExp,
{
    let formatted = format!("{value:e}");
    let exp_pos = formatted.find('e').unwrap();
    let mantissa = &formatted[..exp_pos];
    let precision = if let Some(dot_pos) = mantissa.find('.') {
        mantissa.len() - dot_pos - 1
    } else {
        0
    };
    prop_assert!(
        precision <= max_precision,
        "precision={precision}, mantissa={mantissa}"
    );
    Ok(())
}

fn float_format() -> impl Strategy<Value = FloatFormat> {
    prop_oneof![
        Just(FloatFormat::DEFAULT),
        option::of(0_usize..=100).prop_map(FloatFormat::exp),
    ]
}

trait FormatFloatingPoint: FloatingPoint + Copy {
    fn estimate_len(self, fmt: FloatFormat) -> usize;
    fn write(self, args: &mut CompileArgsMut<'_>, fmt: FloatFormat);
}

impl FormatFloatingPoint for f32 {
    fn estimate_len(self, fmt: FloatFormat) -> usize {
        fmt.f32_len(self)
    }

    fn write(self, args: &mut CompileArgsMut<'_>, fmt: FloatFormat) {
        args.write_f32(self, fmt);
    }
}

impl FormatFloatingPoint for f64 {
    fn estimate_len(self, fmt: FloatFormat) -> usize {
        fmt.f64_len(self)
    }

    fn write(self, args: &mut CompileArgsMut<'_>, fmt: FloatFormat) {
        args.write_f64(self, fmt);
    }
}

fn check_len_estimate<T>(value: T, fmt: FloatFormat) -> Result<(), TestCaseError>
where
    T: FormatFloatingPoint,
{
    let estimated_len = value.estimate_len(fmt);
    let mut args = CompileArgs::<128>::new();
    value.write(&mut args.as_mut(), fmt);
    let real_len = args.as_str().len();
    prop_assert!(
        estimated_len >= real_len,
        "estimated={estimated_len}, real={real_len}"
    );

    if let FloatFormatInner::Exp(precision) = fmt.inner {
        let acceptable_overhead = if precision.is_some() {
            T::MAX_EXP_LEN - 2 // The only room for error is the number of digits in the exponent (e-308 vs e0)
        } else {
            // Worst case: 1 vs max mantissa digits (+ decimal dot) + the diff in exp digits above
            T::MAX_SHORTEST_PRECISION + 1 + T::MAX_EXP_LEN - 2
        };
        prop_assert!(
            estimated_len - real_len <= acceptable_overhead,
            "estimated={estimated_len}, real={real_len}"
        );
    }
    Ok(())
}

fn test_exponential_formatting<T>(
    value: T,
    precision: usize,
    decompose: fn(T) -> DecomposedFloat,
) -> Result<(), TestCaseError>
where
    T: Copy + fmt::LowerExp,
{
    let expected = format!("{value:.precision$e}");
    let dec = decompose(value);
    let mut args = CompileArgs::<128>::new();
    dec.format_exponential(&mut args.as_mut(), precision);
    prop_assert_eq!(args.as_str(), expected);
    Ok(())
}

proptest! {
    #[test]
    #[allow(clippy::cast_possible_truncation)] // doesn't happen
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
    fn max_shortest_precision_is_correct_for_f32(value: f32) {
        check_shortest_precision(value, f32::MAX_SHORTEST_PRECISION)?;
    }

    #[test]
    fn max_shortest_precision_is_correct_for_f64(value: f64) {
        check_shortest_precision(value, f64::MAX_SHORTEST_PRECISION)?;
    }

    #[test]
    fn computing_range(value: f64) {
        if value != 0.0 && value.is_finite() {
            check_range(&DecomposedFloat::from_f64(value))?;
        }
    }

    #[test]
    fn computing_range_f32(value: f32) {
        if value != 0.0 && value.is_finite() {
            check_range(&DecomposedFloat::from_f32(value))?;
        }
    }

    #[test]
    fn exponential_formatting(value: f64, precision in 0_usize..=17) {
        test_exponential_formatting(value, precision, DecomposedFloat::from_f64)?;
    }

    #[test]
    fn exponential_formatting_excessive_precision(value: f64, precision in 18_usize..=100) {
        test_exponential_formatting(value, precision, DecomposedFloat::from_f64)?;
    }

    #[test]
    fn exponential_formatting_f32(value: f32, precision in 0_usize..=17) {
        test_exponential_formatting(value, precision, DecomposedFloat::from_f32)?;
    }

    #[test]
    fn exponential_formatting_f32_excessive_precision(value: f32, precision in 18_usize..=100) {
        test_exponential_formatting(value, precision, DecomposedFloat::from_f32)?;
    }

    #[test]
    fn exponential_formatting_for_subnormals(
        mantissa in 1_u64..1 << 52,
        precision in 0_usize..=17,
    ) {
        let value = subnormal(mantissa);
        test_exponential_formatting(value, precision, DecomposedFloat::from_f64)?;
    }

    #[test]
    fn exponential_formatting_for_subnormals_excessive_precision(
        mantissa in 1_u64..1 << 52,
        precision in 18_usize..=100,
    ) {
        let value = subnormal(mantissa);
        test_exponential_formatting(value, precision, DecomposedFloat::from_f64)?;
    }

    #[test]
    fn shortest_exponential_formatting(value: f64) {
        let dec = DecomposedFloat::from_f64(value);
        let mut args = CompileArgs::<128>::new();
        dec.format_exponential_shortest(&mut args.as_mut());
        check_repr(value, args.as_str())?;
    }

    #[test]
    fn shortest_exponential_formatting_f32(value: f32) {
        let dec = DecomposedFloat::from_f32(value);
        let mut args = CompileArgs::<128>::new();
        dec.format_exponential_shortest(&mut args.as_mut());
        check_repr(value, args.as_str())?;
    }

    #[test]
    fn shortest_exponential_formatting_for_subnormals(mantissa in 1_u64..1 << 52) {
        let value = subnormal(mantissa);
        let dec = DecomposedFloat::from_f64(value);
        let mut args = CompileArgs::<128>::new();
        dec.format_exponential_shortest(&mut args.as_mut());
        check_repr(value, args.as_str())?;
    }

    #[test]
    fn estimated_len_is_somewhat_accurate(value: f64, fmt in float_format()) {
        check_len_estimate(value, fmt)?;
    }

    #[test]
    fn estimated_len_is_somewhat_accurate_for_f32(value: f32, fmt in float_format()) {
        check_len_estimate(value, fmt)?;
    }

    #[test]
    fn debug_format(value: f64) {
        check_debug_format(value, DecomposedFloat::from_f64)?;
    }

    #[test]
    fn debug_format_f32(value: f32) {
        check_debug_format(value, DecomposedFloat::from_f32)?;
    }
}

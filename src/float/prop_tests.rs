//! Property testing for floating-point formatting.

use core::{error::Error, fmt, str::FromStr};

use proptest::{option, prelude::*};

use super::{
    decoding::check_range,
    tests::{check_repr, subnormal},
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
        if actual != expected {
            println!("Found common format divergence: {actual} / {expected}");
            prop_assert_eq!(actual.len(), expected.len());
            prop_assert_eq!(actual.parse::<T>()?, value);
        }
    }
    Ok(())
}

proptest! {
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
    fn exponential_formatting(value: f64, precision in 0_usize..=100) {
        let expected = format!("{value:.precision$e}");
        let dec = DecomposedFloat::from_f64(value);
        let mut args = CompileArgs::<128>::new();
        dec.format_exponential(&mut args.as_mut(), precision);
        prop_assert_eq!(args.as_str(), expected);
    }

    #[test]
    fn exponential_formatting_f32(value: f32, precision in 0_usize..=100) {
        let expected = format!("{value:.precision$e}");
        let dec = DecomposedFloat::from_f32(value);
        let mut args = CompileArgs::<128>::new();
        dec.format_exponential(&mut args.as_mut(), precision);
        prop_assert_eq!(args.as_str(), expected);
    }

    #[test]
    fn exponential_formatting_for_subnormals(
        mantissa in 1_u64..1 << 52,
        precision in 0_usize..=100,
    ) {
        let value = subnormal(mantissa);
        let expected = format!("{value:.precision$e}");
        let dec = DecomposedFloat::from_f64(value);
        let mut args = CompileArgs::<128>::new();
        dec.format_exponential(&mut args.as_mut(), precision);
        prop_assert_eq!(args.as_str(), expected);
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
    fn estimated_len_is_somewhat_accurate(value: f64, precision in option::of(0_usize..=100)) {
        let fmt = FloatFormat::exp(precision);
        let estimated_len = fmt.value_len(value);
        let mut args = CompileArgs::<128>::new();
        args.as_mut().write_f64(value, fmt);
        let real_len = args.as_str().len();
        prop_assert!(estimated_len >= real_len, "estimated={estimated_len}, real={real_len}");

        let acceptable_overhead = if precision.is_some() {
            3 // The only room for error is the number of digits in the exponent (e-308 vs e0)
        } else {
            21 // Worst case: 1 vs 19 mantissa digits + 3 exponent digits
        };
        prop_assert!(
            estimated_len - real_len <= acceptable_overhead,
            "estimated={estimated_len}, real={real_len}"
        );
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

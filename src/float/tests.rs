use core::{error::Error, fmt, str::FromStr};

use proptest::prelude::*;

use super::{biguint::POW10, decoding::check_range, *};
use crate::CompileArgs;

fn format_exp(value: &DecomposedFloat, precision: usize) -> CompileArgs<128> {
    let mut args = CompileArgs::new();
    value.format_exponential(&mut args.as_mut(), precision);
    args
}

fn format_exp_shortest(value: &DecomposedFloat) -> CompileArgs<128> {
    let mut args = CompileArgs::new();
    value.format_exponential_shortest(&mut args.as_mut());
    args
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
fn capacity_is_somewhat_correct() {
    let capacity = FloatFormat::DEFAULT.capacity::<f64>(false);
    assert_eq!(capacity, 23); // 17 mantissa digits + '.' + 'e' + 4 exponent digits
    let capacity = FloatFormat::DEFAULT.capacity::<f64>(true);
    assert_eq!(capacity, 24); // '-' + 17 mantissa digits + '.' + 'e' + 4 exponent digits

    let capacity = FloatFormat::DEFAULT.capacity::<f32>(false);
    assert_eq!(capacity, 14); // 9 mantissa digits + '.' + 'e' + 3 exponent digits
    let capacity = FloatFormat::DEFAULT.capacity::<f32>(true);
    assert_eq!(capacity, 15); // '-' + 9 mantissa digits + '.' + 'e' + 3 exponent digits

    let capacity = FloatFormat::exp(None).capacity::<f64>(true);
    assert_eq!(capacity, 24); // same estimate as for the default format
    let capacity = FloatFormat::exp(Some(0)).capacity::<f64>(true);
    assert_eq!(capacity, 7); // -1e-308
    let capacity = FloatFormat::exp(Some(0)).capacity::<f32>(true);
    assert_eq!(capacity, 6); // -1e-38
    let capacity = FloatFormat::exp(Some(1)).capacity::<f64>(true);
    assert_eq!(capacity, 9); // -1.0e-308
    let capacity = FloatFormat::exp(Some(1)).capacity::<f32>(true);
    assert_eq!(capacity, 8); // -1.0e-38
}

#[test]
fn exponential_format() {
    let value = DecomposedFloat::from_f64(1e-5);
    let args = format_exp(&value, 0);
    assert_eq!(args.as_str(), "1e-5");
    let args = format_exp(&value, 6);
    assert_eq!(args.as_str(), "1.000000e-5");

    let value = DecomposedFloat::from_f64(123e76);
    let args = format_exp(&value, 0);
    assert_eq!(args.as_str(), "1e78");
    let args = format_exp(&value, 4);
    assert_eq!(args.as_str(), "1.2300e78");

    let value = DecomposedFloat::from_f64(0.987_654_321);
    let args = format_exp(&value, 0);
    assert_eq!(args.as_str(), "1e0");
    let args = format_exp(&value, 1);
    assert_eq!(args.as_str(), "9.9e-1");
    let args = format_exp(&value, 3);
    assert_eq!(args.as_str(), "9.877e-1");
    let args = format_exp(&value, 8);
    assert_eq!(args.as_str(), "9.87654321e-1");
    let args = format_exp(&value, 14);
    assert_eq!(args.as_str(), "9.87654321000000e-1");

    let ridiculous_precision = "9.876543209999999461956576851662e-1";
    assert_eq!(ridiculous_precision, format!("{:.30e}", 0.987_654_321));
    let args = format_exp(&value, 30);
    assert_eq!(args.as_str(), ridiculous_precision);
}

#[test]
fn exponential_format_zero() {
    assert_eq!(format!("{:.0e}", 0.0), "0e0");
    let value = DecomposedFloat::from_f64(0.0);
    let args = format_exp(&value, 0);
    assert_eq!(args.as_str(), "0e0");

    assert_eq!(format!("{:.1e}", 0.0), "0.0e0");
    let args = format_exp(&value, 1);
    assert_eq!(args.as_str(), "0.0e0");
}

#[test]
fn exponential_format_negative_zero() {
    assert_eq!(format!("{:.0e}", -0.0), "-0e0");
    let value = DecomposedFloat::from_f64(-0.0);
    let args = format_exp(&value, 0);
    assert_eq!(args.as_str(), "-0e0");

    assert_eq!(format!("{:.1e}", -0.0), "-0.0e0");
    let args = format_exp(&value, 1);
    assert_eq!(args.as_str(), "-0.0e0");
}

#[test]
fn exponential_format_small_value() {
    let value = -4.999_352_985_234_724e-265;

    let value = DecomposedFloat::from_f64(value);
    let args = format_exp(&value, 15);
    assert_eq!(args.as_str(), "-4.999352985234724e-265");
}

#[test]
fn exponential_format_subnormal() {
    let value = 1.874_979_584_405_432e-308_f64;

    assert!(value.is_subnormal());
    let value = DecomposedFloat::from_f64(value);
    let args = format_exp(&value, 15);
    assert_eq!(args.as_str(), "1.874979584405432e-308");
}

#[test]
fn shortest_exponential_format() {
    let value = DecomposedFloat::from_f64(1.0);
    let args = format_exp_shortest(&value);
    assert_eq!(args.as_str(), "1e0");

    let value = DecomposedFloat::from_f64(1234.0);
    let args = format_exp_shortest(&value);
    assert_eq!(args.as_str(), "1.234e3");

    let value = DecomposedFloat::from_f64(-0.252_525);
    let args = format_exp_shortest(&value);
    assert_eq!(args.as_str(), "-2.52525e-1");

    let value = DecomposedFloat::from_f64(1.874_979_584_405_432e-308_f64);
    let args = format_exp_shortest(&value);
    assert_eq!(args.as_str(), "1.874979584405432e-308");
}

#[test]
fn shortest_exponential_format_f32() {
    let value = DecomposedFloat::from_f32(1.0);
    let args = format_exp_shortest(&value);
    assert_eq!(args.as_str(), "1e0");

    let value = DecomposedFloat::from_f32(1234.0);
    let args = format_exp_shortest(&value);
    assert_eq!(args.as_str(), "1.234e3");

    let value = DecomposedFloat::from_f32(-0.252_525);
    let args = format_exp_shortest(&value);
    assert_eq!(args.as_str(), "-2.52525e-1");

    let value = DecomposedFloat::from_f32(1.874_979_5e-30);
    let args = format_exp_shortest(&value);
    assert_eq!(args.as_str(), "1.8749795e-30");
}

pub(super) fn subnormal(mantissa: u64) -> f64 {
    assert!(mantissa > 0 && mantissa < 1 << 52);
    let value = f64::from_bits(mantissa);
    assert!(value.is_subnormal());
    value
}

#[test]
fn shortest_exp_format_for_subnormals() {
    for mantissa in 1..=10_000 {
        let value = subnormal(mantissa);
        let expected = format!("{value:e}");
        let decomposed = DecomposedFloat::from_f64(value);
        check_range(&decomposed).unwrap();

        let args = format_exp_shortest(&decomposed);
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
    let args = format_exp_shortest(&value);
    assert_eq!(args.as_str(), "-7.012313586635953e14");
}

#[test]
fn shortest_exp_format_zero_exponent() {
    let value = -7_103_778_753_567_618.0;
    assert_eq!(format!("{value:e}"), "-7.103778753567618e15");
    let value = DecomposedFloat::from_f64(value);
    check_range(&value).unwrap();
    let args = format_exp_shortest(&value);
    assert_eq!(args.as_str(), "-7.103778753567618e15");
}

#[test]
fn shortest_exp_format_corner_cases() {
    let value = 1.842_347_232_028_869_2e131;
    assert_eq!(format!("{value:e}"), "1.8423472320288692e131");
    let value = DecomposedFloat::from_f64(value);
    check_range(&value).unwrap();
    let args = format_exp_shortest(&value);
    assert_eq!(args.as_str(), "1.8423472320288692e131");

    let value = -7_484_908_220_739_990.0;
    assert_eq!(format!("{value:e}"), "-7.48490822073999e15");
    let value = DecomposedFloat::from_f64(value);
    check_range(&value).unwrap();
    let args = format_exp_shortest(&value);
    assert_eq!(args.as_str(), "-7.48490822073999e15");

    let value = -1.770_335_492_202_32e103;
    assert_eq!(format!("{value:e}"), "-1.77033549220232e103");
    let value = DecomposedFloat::from_f64(value);
    check_range(&value).unwrap();
    let args = format_exp_shortest(&value);
    assert_eq!(args.as_str(), "-1.77033549220232e103");

    let value = -1.267_324_743_130_563e-94;
    assert_eq!(format!("{value:e}"), "-1.267324743130563e-94");
    let value = DecomposedFloat::from_f64(value);
    check_range(&value).unwrap();
    let args = format_exp_shortest(&value);
    assert_eq!(args.as_str(), "-1.267324743130563e-94");

    let value = 3.844_682_652_369_816e17;
    assert_eq!(format!("{value:e}"), "3.844682652369816e17");
    let value = DecomposedFloat::from_f64(value);
    check_range(&value).unwrap();
    let args = format_exp_shortest(&value);
    assert_eq!(args.as_str(), "3.844682652369816e17");

    let value = -1.437_701_414_193_820_6e16;
    assert_eq!(format!("{value:e}"), "-1.4377014141938206e16");
    let value = DecomposedFloat::from_f64(value);
    let args = format_exp_shortest(&value);
    assert_eq!(args.as_str(), "-1.4377014141938206e16");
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

#[test]
fn shortest_exp_format_for_smallest_mantissa() {
    let min_value = DecomposedFloat::from_f64(f64::MIN_POSITIVE);
    assert_eq!(min_value.mantissa(), 1 << 52);
    let min_exponent = min_value.exponent();
    assert_eq!(min_exponent, -1_074);

    let max_value = DecomposedFloat::from_f64(f64::MAX);
    let max_exponent = max_value.exponent();
    assert_eq!(max_exponent, 971);

    let mut value_bits = 1_u64 << 52;
    for exp in min_exponent..=max_exponent {
        let value = f64::from_bits(value_bits);
        let decomposed = DecomposedFloat::from_f64(value);
        assert_eq!(decomposed.mantissa(), min_value.mantissa());
        assert_eq!(decomposed.exponent(), exp);

        check_range(&decomposed).unwrap();
        let args = format_exp_shortest(&decomposed);
        check_repr(value, args.as_str()).unwrap();

        value_bits += 1 << 52; // increases exponent by 1
    }
}

#[test]
fn debug_format_basics() {
    for value in [
        1.0,
        42.0,
        -100.0,
        1_234_567.0,
        1e15,
        0.0123,
        0.0054,
        9.9e-4,
        -0.981,
    ] {
        let expected = format!("{value:?}");
        assert!(!expected.contains('e'), "{expected}");
        let mut args = CompileArgs::<128>::new();
        DecomposedFloat::from_f64(value).format_debug(&mut args.as_mut());
        assert_eq!(args.as_str(), expected);
    }

    for value in [9.9e-5, f64::MIN_POSITIVE, 1e16, f64::MAX] {
        let expected = format!("{value:?}");
        assert_eq!(expected, format!("{value:e}"));
        let mut args = CompileArgs::<128>::new();
        DecomposedFloat::from_f64(value).format_debug(&mut args.as_mut());
        assert_eq!(args.as_str(), expected);
    }
}

#[test]
fn special_cases_are_formatted_like_in_std() {
    assert_eq!(format!("{:e}", f64::NAN), "NaN");
    assert_eq!(format!("{:e}", f64::INFINITY), "inf");
    assert_eq!(format!("{:e}", f64::NEG_INFINITY), "-inf");
}

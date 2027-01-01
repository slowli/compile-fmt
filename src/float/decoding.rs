//! Floating-point decoding logic.

use super::{DecomposedFloat, FloatFormat, FloatFormatInner, Parts, ryu::RyuInt};
use crate::CompileArgsMut;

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
    pub(super) const fn reduced(&self) -> Self {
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

    pub(super) const fn format_exponential_shortest(&self, args: &mut CompileArgsMut<'_>) {
        self.shortest_parts().format_exp(args);
    }

    pub(super) const fn format_debug(&self, args: &mut CompileArgsMut<'_>) {
        let shortest = self.shortest_parts();
        if shortest.exponent < -4 || shortest.exponent > 15 {
            shortest.format_exp(args);
        } else {
            shortest.format_common(args);
        }
    }
}

impl Parts {
    /// Formats this value in the exponential format.
    pub(super) const fn format_exp(&self, args: &mut CompileArgsMut<'_>) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CompileArgs,
        float::testonly::{check_range, subnormal},
    };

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
}

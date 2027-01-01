//! Fuzzing with the help of AFL++.

use std::fmt;

use arbitrary::Arbitrary;
use compile_fmt::{ArgumentWrapper, CompileArgs};

const MAX_PRECISION: usize = 1_024;
const ARGS_LEN: usize = MAX_PRECISION + 20;

#[derive(Debug, Clone, Copy, Arbitrary)]
enum Value {
    F32(f32),
    F64(f64),
}

impl Value {
    fn std_format(self, fmt: Format) -> String {
        match fmt {
            Format::Debug => {
                let value: &dyn fmt::Debug = match &self {
                    Self::F32(value) => value,
                    Self::F64(value) => value,
                };
                format!("{value:?}")
            }
            Format::Exp(precision) => {
                let value: &dyn fmt::LowerExp = match &self {
                    Self::F32(value) => value,
                    Self::F64(value) => value,
                };
                if let Some(precision) = precision {
                    format!("{value:.precision$e}")
                } else {
                    format!("{value:e}")
                }
            }
        }
    }

    fn compile_format(self, fmt: Format) -> CompileArgs<ARGS_LEN> {
        let arg = match fmt {
            Format::Debug => match self {
                Self::F32(value) => ArgumentWrapper::new(value).into_argument(),
                Self::F64(value) => ArgumentWrapper::new(value).into_argument(),
            },
            Format::Exp(precision) => match self {
                Self::F32(value) => ArgumentWrapper::new(value)
                    .with_fmt(compile_fmt::exp(precision))
                    .into_argument(),
                Self::F64(value) => ArgumentWrapper::new(value)
                    .with_fmt(compile_fmt::exp(precision))
                    .into_argument(),
            },
        };
        CompileArgs::format(&[arg])
    }
}

#[derive(Debug, Clone, Copy, Arbitrary)]
enum Format {
    Debug,
    Exp(Option<usize>),
}

impl Format {
    /// Cuts the max precision so that it's manageable.
    fn normalize(&mut self) {
        if let Self::Exp(Some(precision)) = self {
            *precision %= MAX_PRECISION;
        }
    }
}

/// Fuzz input.
#[derive(Debug, Arbitrary)]
pub struct Input {
    value: Value,
    format: Format,
}

impl Input {
    /// Tests that `std` and `compile-fmt` formatting of floating-point numbers match exactly.
    ///
    /// # Panics
    ///
    /// Panics if outputs produced by `std` and `compile-fmt` are not identical.
    pub fn test(&self, print: bool) {
        if print {
            println!("Input: {self:?}");
        }

        let &Self { value, mut format } = self;
        format.normalize();

        let expected = value.std_format(format);
        let actual = value.compile_format(format);
        assert_eq!(
            actual.as_str(),
            expected,
            "value={value:?}, format={format:?}"
        );
    }
}

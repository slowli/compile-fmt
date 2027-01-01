//! Runs fuzzing logic on each input from the AFL crashes directory, which should be specified as the first arg.
//!
//! # Examples
//!
//! Example of usage:
//!
//! ```shell
//! cargo run -p compile-fmt-fuzz --bin debug -- fuzz/out/default/crashes
//! ```

use std::{env, fs, panic};

use compile_fmt_fuzz::fuzz;

fn main() {
    let dir = env::args()
        .nth(1)
        .expect("Missing directory with AFL failing inputs, e.g. `out/default/crashes`");
    let entries = fs::read_dir(&dir).unwrap_or_else(|err| {
        panic!("Failed reading dir `{dir}`: {err}");
    });
    for entry in entries {
        let entry = entry.unwrap_or_else(|err| {
            panic!("Failed reading dir `{dir}`: {err}");
        });

        let path = entry.path();
        if path.ends_with("README.txt") {
            continue; // text file, not a failing input
        }
        let meta = entry.metadata().unwrap_or_else(|err| {
            panic!("Failed reading metadata for `{path:?}`: {err}");
        });
        if !meta.is_file() {
            continue;
        }

        println!("Reading file `{path:?}`...");
        let data = fs::read(&path).unwrap_or_else(|err| {
            panic!("Failed reading file `{path:?}`: {err}");
        });
        println!("Read `{path:?}`: {} B", data.len());
        if panic::catch_unwind(move || fuzz(&data, true)).is_err() {
            println!("Input `{path:?}` panicked; relevant data should be printed above");
        }
    }
}

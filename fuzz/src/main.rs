//! AFL harness.

use compile_fmt_fuzz::Input;

fn main() {
    afl::fuzz!(|input: Input| input.test(false));
}

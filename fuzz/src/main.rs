use compile_fmt_fuzz::fuzz;

fn main() {
    afl::fuzz!(|data: &[u8]| fuzz(data, false));
}

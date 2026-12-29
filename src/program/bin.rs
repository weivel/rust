//! `weivel-host`, the host program's command line.

fn main() {
    weivel_rust::program::main(std::env::args_os().skip(1).collect())
}

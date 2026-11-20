//! Prints what the release parser reads from each argument.
//! Usage: `cargo run --example release_parse -- "<name>" ...`
fn main() {
    for name in std::env::args().skip(1) {
        println!("{name}\n{:#?}\n", moss::release::parse(&name));
    }
}

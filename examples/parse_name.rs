//! Prints what the scanner makes of a library path.
//!
//! ```bash
//! cargo run --example parse_name -- "Movies/Heat (1995)/Heat (1995).mkv"
//! ```

fn main() {
    let rel = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "Heat (1995)/Heat (1995).mkv".to_string());
    let movie = moss::catalog::parse::parse_movie(&rel);
    println!("movie: {movie:?}");
    println!(
        "sort title: {}",
        moss::catalog::parse::sort_title(&movie.title)
    );
    println!("folded: {}", moss::search::normalize::fold(&movie.title));
}

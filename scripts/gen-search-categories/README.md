# gen-search-categories

Writes `crates/moss/src/catalog/search/categories.rs`, the table
`catalog::search::fold` uses to fold text exactly as the Go oracle does.

    go run ./scripts/gen-search-categories > crates/moss/src/catalog/search/categories.rs

Run it with `GOWORK=off` inside this directory if the workspace's `go.work` is
active (it would otherwise refuse a second module).

**Rerun it whenever the oracle's Go version changes** — that is, whenever the Go
toolchain named in the moss `go.mod` moves to a release with a new Unicode
version. Go 1.26 ships Unicode 15.0.0 while the Rust crates carry newer tables,
and the table must come from the Go side for the two to agree by construction.

After regenerating, prove it: `cargo test -p moss
fold_table_matches_go_for_every_scalar` rebuilds Go's fold output for all
1,112,064 scalar values from the Rust `fold` and compares the SHA-256.

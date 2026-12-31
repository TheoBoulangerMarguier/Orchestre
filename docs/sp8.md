# SP8 docs index

Measurements on the Linux build machine, 31 December 2026. This is not the user's Windows PC. Windows behaviour of the product is still proven by CI.

| Measurement | Result |
| --- | --- |
| Installed rustdoc HTML tree | 759,381,646 bytes |
| `cargo doc --no-deps` on a tiny crate, cold | 0.803 s |
| Same crate, warm | 0.015 s |
| Tiny crate HTML | 1,277,554 bytes |
| Orchestre workspace `cargo doc --no-deps`, warm tree | 2.018 s, 7,585,189 bytes |
| rustdoc JSON on stable 1.101 | Unusable. `--output-format json` needs nightly `-Z unstable-options` |
| rust-analyzer on the pinned toolchain | Not installed |
| `rg -l "Vec::new"` over `std` HTML | 489 ms, 29 files, no signatures |
| One `std::fs::read_to_string` HTML page | 6,267 bytes, about 1,566 tokens by a chars/4 proxy |
| Signature of that function | about 17 tokens by the same proxy |
| Source read after a signature change | under 1 ms |
| docs.rs HEAD for `serde` | HTTP 200, `application/zstd`, 130 ms |

## Pick

**D6, live workspace.** D7 was not picked.

docs.rs answered, but it needs the network, and it cannot return a signature that changed in the workspace before that crate is published. The MS8 exit asks for a changed signature after rebuild. rustdoc JSON is not usable on the stable toolchain this product pins. rust-analyzer is not on that toolchain, and Windows CI cannot depend on an optional binary.

The index therefore reads the current workspace sources and their rustdoc comments, keyed by source hash, `Cargo.lock`, and the toolchain id. Lookup rebuilds when that key changes. A dependency version request other than the lockfile version is refused. HTML is not scraped. docs.rs is not fetched. The indexer does not run `build.rs` or proc macros.

This does not claim SP1 passed, that the network is off, or that the user profile has a read fence.

//! The Swift binding generator, built from the same pinned uniffi as the scaffolding (plan decision
//! 2). `cargo run -p connect-core --features bindgen --bin uniffi-bindgen -- generate ...`

fn main() {
    uniffi::uniffi_bindgen_main();
}

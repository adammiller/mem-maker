//! `picker`, the command line front end.
//!
//! M1 adds the clap surface (`index sync`, `index status`, `previews warm`, `analyze`, `pick`,
//! `report`, `eval`, `run`). M0 only establishes the crate so the workspace builds and lints.

fn main() {
    println!(
        "picker {}: command surface lands in M1",
        env!("CARGO_PKG_VERSION")
    );
}

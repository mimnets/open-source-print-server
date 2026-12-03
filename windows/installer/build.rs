// Windows manifest: asks for administrator rights on start (UAC), modern controls, sharp on high-DPI screens.
// For `cargo test` set PRINTSRV_AS_INVOKER=1 (test programs cannot start when they ask for elevation).
use embed_manifest::{embed_manifest, manifest::ExecutionLevel, new_manifest};

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let level = if std::env::var_os("PRINTSRV_AS_INVOKER").is_some() {
            ExecutionLevel::AsInvoker
        } else {
            ExecutionLevel::RequireAdministrator
        };
        embed_manifest(new_manifest("printsrv.setup").requested_execution_level(level))
            .expect("unable to embed manifest");
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=PRINTSRV_AS_INVOKER");
}

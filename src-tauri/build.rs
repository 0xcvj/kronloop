use std::path::Path;

fn main() {
    // Tauri's `externalBin` bundling expects the sidecar staged at
    // `src-tauri/binaries/<name>-<target-triple>[.exe]`. If it's missing,
    // `tauri_build::build()` aborts with the cryptic message:
    //   `resource path `binaries/kronloop-run-<triple>` doesn't exist`
    //
    // Detect that case up-front and emit a clearer, actionable error so the
    // dev knows to run the staging script before invoking cargo directly.
    //
    // See `scripts/stage-sidecar.mjs` and the `stage-sidecar` / `dev:all` /
    // `build:all` npm scripts in package.json. `pnpm tauri dev` / `pnpm tauri
    // build` invoke this automatically via `beforeDevCommand` /
    // `beforeBuildCommand` in tauri.conf.json.
    if let Ok(target) = std::env::var("TARGET") {
        let exe = if target.contains("windows") {
            ".exe"
        } else {
            ""
        };
        let sidecar = format!("binaries/kronloop-run-{target}{exe}");
        let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
        let sidecar_path = Path::new(&manifest_dir).join(&sidecar);
        if !sidecar_path.exists() {
            eprintln!();
            eprintln!("error: missing Tauri sidecar binary");
            eprintln!("       expected: {}", sidecar_path.display());
            eprintln!();
            eprintln!("The `kronloop-run` workspace binary must be staged as a sidecar");
            eprintln!("before building the `relay` Tauri crate. Run from the repo root:");
            eprintln!();
            eprintln!("    pnpm stage-sidecar              # debug build (for `cargo build`)");
            eprintln!(
                "    pnpm stage-sidecar:release      # release build (for `cargo build --release`)"
            );
            eprintln!();
            eprintln!("Or use the Tauri entrypoints which stage automatically:");
            eprintln!();
            eprintln!("    pnpm tauri dev");
            eprintln!("    pnpm tauri build");
            eprintln!();
            std::process::exit(1);
        }
    }

    tauri_build::build()
}

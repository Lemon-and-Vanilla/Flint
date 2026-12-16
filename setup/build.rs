fn main() {
    println!("cargo:rerun-if-changed=resources/setup.rc");
    println!("cargo:rerun-if-changed=resources/setup.manifest");
    println!("cargo:rerun-if-env-changed=FLINT_PAYLOAD");
    match std::env::var("FLINT_PAYLOAD") {
        Ok(p) => println!("cargo:rerun-if-changed={p}"),
        // Built without Flint inside (e.g. `cargo build` of the whole workspace): the
        // program only says to use scripts\build-setup.ps1.
        Err(_) => println!("cargo:rustc-cfg=no_payload"),
    }
    println!("cargo::rustc-check-cfg=cfg(no_payload)");
    // Setup carries Flint's version number, not its own.
    println!("cargo:rerun-if-changed=../flint/Cargo.toml");
    let manifest = std::fs::read_to_string("../flint/Cargo.toml").expect("reading flint/Cargo.toml");
    let version = manifest
        .lines()
        .find_map(|l| l.strip_prefix("version = \"").and_then(|v| v.strip_suffix('"')))
        .expect("flint's version");
    compile_resources("setup.rc", version);
}

/// Writes the resource script to OUT_DIR with the version filled in (from flint's
/// Cargo.toml) and the files it names made absolute, then compiles it.
fn compile_resources(rc: &str, version: &str) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources");
    let mut parts: Vec<String> = version.split('.').map(|p| p.parse::<u32>().unwrap_or(0).to_string()).collect();
    parts.resize(4, "0".into());
    let mut text = std::fs::read_to_string(dir.join(rc)).expect("reading the resource script");
    text = text.replace("VERSION_COMMAS", &parts.join(",")).replace("VERSION_TEXT", version);
    for entry in std::fs::read_dir(&dir).expect("reading resources").flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let full = entry.path().to_string_lossy().replace('\\', "\\\\");
        text = text.replace(&format!("\"{name}\""), &format!("\"{full}\""));
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join(rc);
    std::fs::write(&out, text).expect("writing the resource script");
    embed_resource::compile(&out, embed_resource::NONE)
        .manifest_optional()
        .expect("compiling Windows resources (icon + manifest)");
}


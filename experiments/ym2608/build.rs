use std::{env, fs, path::PathBuf};

fn main() {
    // The baseline uses the same sequence and drum mixer with the original
    // oscillator module. Production is imported directly from src/main.rs.
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::create_dir_all(out.join("mdrv")).unwrap();
    for (source, module) in [
        ("../../src/mdrv.rs", "mdrv.rs"),
        ("../../src/mdrv/sequence.rs", "mdrv/sequence.rs"),
        ("../../src/mdrv/synth.rs", "mdrv/synth.rs"),
        ("../../src/pmd/sequence.rs", "sequence.rs"),
        ("../../src/pmd/synth.rs", "synth.rs"),
        ("src/baseline.rs", "tones.rs"),
    ] {
        println!("cargo:rerun-if-changed={source}");
        fs::copy(source, out.join(module)).unwrap();
    }
    fs::write(
        out.join("modules.rs"),
        "#[allow(dead_code)] mod mdrv; mod sequence;",
    )
    .unwrap();
}

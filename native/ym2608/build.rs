fn main() {
    println!("cargo:rerun-if-changed=bridge.cpp");
    println!("cargo:rerun-if-changed=ymfm/src");
    let mut build = cc::Build::new();
    build.cpp(true).std("c++17").include("ymfm/src").files([
        "bridge.cpp",
        "ymfm/src/ymfm_opn.cpp",
        "ymfm/src/ymfm_ssg.cpp",
        "ymfm/src/ymfm_adpcm.cpp",
    ]);
    // Unoptimized per-sample chip emulation can starve the debug player.
    if std::env::var("OPT_LEVEL").as_deref() == Ok("0") {
        build.opt_level(2);
    }
    if build.get_compiler().is_like_msvc() {
        build.flag("/EHsc").flag("/Gy").flag("/Gw");
    } else {
        build.flag("-ffunction-sections").flag("-fdata-sections");
    }
    build.compile("ymfm_opna");
}

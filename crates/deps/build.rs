fn main() {
    if let Ok(target) = std::env::var("TARGET") {
        println!("cargo:rustc-env=KORVID_DEPS_TARGET={target}");
    }
    println!("cargo:rerun-if-changed=build.rs");
}

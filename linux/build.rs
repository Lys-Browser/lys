fn main() {
    // The engine is a library next to Lys, wherever the package puts them.
    println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
    println!("cargo:rerun-if-changed=build.rs");
}

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // Building the full clap command tree can exceed the default Windows stack.
        println!("cargo::rustc-link-arg-bin=fgj=/STACK:8388608");
    }
}

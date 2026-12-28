//! Reserve enough main-thread stack for the compiler's bounded parser.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("TARGET").as_deref() == Ok("x86_64-pc-windows-msvc") {
        // Match the usual Linux 8 MiB reserve, including in debug builds.
        // This applies to the compiler CLI only, not generated executables.
        println!("cargo:rustc-link-arg-bin=yom=/STACK:8388608");
    }
}

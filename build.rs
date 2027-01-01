//! Link system libraries based on the target OS.

use std::env;

fn main() {
    let target = env::var("TARGET").expect("TARGET not set");
    let target_os = target
        .split('-')
        .nth(2)
        .expect("could not parse target_os from TARGET triple");

    if matches!(target_os, "illumos" | "solaris") {
        println!("cargo:rustc-link-lib=kstat");
    }
}

// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Compiles the C++ shim and links the Unitree SDK found at UNITREE_SDK2_PATH.
use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=UNITREE_SDK2_PATH");
    println!("cargo:rerun-if-changed=cpp");
    let sdk = PathBuf::from(
        env::var("UNITREE_SDK2_PATH").expect("set UNITREE_SDK2_PATH to a unitree_sdk2 checkout"),
    );
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    let third = sdk.join("thirdparty");
    let dds = third.join("lib").join(&arch);

    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .file("cpp/shim.cpp")
        .include("cpp")
        .include(sdk.join("include"))
        .include(third.join("include"))
        .include(third.join("include/ddscxx"))
        .flag("-isystem")
        .flag(sdk.join("include").to_str().unwrap())
        .warnings(false)
        .compile("g1dds_shim");

    println!(
        "cargo:rustc-link-search=native={}",
        sdk.join("lib").join(&arch).display()
    );
    println!("cargo:rustc-link-search=native={}", dds.display());
    println!("cargo:rustc-link-lib=static=unitree_sdk2");
    println!("cargo:rustc-link-lib=dylib=ddscxx");
    println!("cargo:rustc-link-lib=dylib=ddsc");

    // Put the matching DDS libraries next to the build output so that packaging
    // and local runs use these and never another copy installed on the machine.
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let profile_dir = out
        .ancestors()
        .find(|p| p.ends_with("build"))
        .and_then(|p| p.parent());
    let lib = profile_dir.expect("unexpected OUT_DIR layout").join("lib");
    fs::create_dir_all(&lib).unwrap();
    for name in ["libddsc.so.0", "libddscxx.so.0"] {
        fs::copy(dds.join(name), lib.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
}

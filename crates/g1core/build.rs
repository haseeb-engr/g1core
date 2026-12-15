// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
fn main() {
    println!("cargo:rerun-if-changed=../../web/dist");
    if std::env::var_os("CARGO_FEATURE_SDK").is_some() {
        // Always load the DDS libraries shipped in ./lib, even when
        // LD_LIBRARY_PATH points to another copy (as with ROS installed).
        println!("cargo:rustc-link-arg-bins=-Wl,--disable-new-dtags,-rpath,$ORIGIN/lib");
    }
}

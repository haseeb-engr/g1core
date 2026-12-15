// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Where the data comes from. Every source only writes into the `Store`.
pub mod replay;
#[cfg(feature = "sdk")]
pub mod robot;
pub mod sim;

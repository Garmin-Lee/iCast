// SPDX-License-Identifier: GPL-3.0-only
//! Embeds the SHA-256 of the built `iPhoneMirror.WirelessHost.exe` into `icast-core`
//! so runtime verification remains tamper-resistant across native rebuilds.

use std::fs::File;
use std::io::Read;
use std::path::PathBuf;

use sha2::{Digest, Sha256};

const UPSTREAM_WIRELESS_HOST_SHA256: &str =
    "9d2cb0ffd211abc6175de3a3bcebf3c8c7eea0f3a69ec02996fa8c0359376ca2";

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let host_exe = manifest_dir
        .join("..")
        .join("..")
        .join("build")
        .join("runtime")
        .join("Wireless")
        .join("iPhoneMirror.WirelessHost.exe");
    println!("cargo:rerun-if-changed={}", host_exe.display());

    let hash = File::open(&host_exe)
        .ok()
        .and_then(|mut file| {
            let mut hasher = Sha256::new();
            let mut buf = [0u8; 64 * 1024];
            loop {
                let n = file.read(&mut buf).ok()?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            Some(hex::encode(hasher.finalize()))
        })
        .unwrap_or_else(|| UPSTREAM_WIRELESS_HOST_SHA256.to_string());

    println!("cargo:rustc-env=ICAST_WIRELESS_HOST_SHA256={hash}");
}

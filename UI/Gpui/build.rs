/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

use std::path::Path;
use std::process::Command;

fn main() {
    for input in [
        "message_ids.py",
        "../../Meta/Generators/generate_ipc_definitions.py",
        "../../Services/Hub/HubServer.ipc",
        "../../Services/Hub/HubClient.ipc",
    ] {
        println!("cargo:rerun-if-changed={input}");
    }
    let output = Command::new("python3")
        .args(["-B", "message_ids.py"])
        .output()
        .expect("python3 runs");
    assert!(
        output.status.success(),
        "message_ids.py failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let path = Path::new(&std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("message_ids.rs");
    std::fs::write(path, output.stdout).expect("message_ids.rs is written");
}

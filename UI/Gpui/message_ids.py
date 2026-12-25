#!/usr/bin/env python3
# Copyright (c) 2026-present, the Ladybird developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Writes the endpoint magic and the message IDs of the Hub's endpoints as Rust constants.

IDs follow declaration order, so they are taken from the .ipc files instead of being written down by hand.
"""

import sys
from pathlib import Path

REPOSITORY = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPOSITORY / "Meta"))

from Generators.generate_ipc_definitions import parse  # noqa: E402


def main() -> None:
    for name in ("HubServer", "HubClient"):
        document = parse((REPOSITORY / "Services" / "Hub" / f"{name}.ipc").read_text(encoding="utf-8"))
        (endpoint,) = document.endpoints
        print(f"#[allow(dead_code)]\npub mod {'hub_server' if name == 'HubServer' else 'hub_client'} {{")
        print(f"    pub const MAGIC: u32 = {endpoint.magic};")
        message_id = 0
        for message in endpoint.messages:
            message_id += 1
            print(f"    pub const {message.name.upper()}: i32 = {message_id};")
            if message.has_response():
                message_id += 1
                print(f"    pub const {message.name.upper()}_RESPONSE: i32 = {message_id};")
        if name == "HubClient":
            requests = " | ".join(m.name.upper() for m in endpoint.messages if m.has_response())
            print(f"    pub fn expects_response(id: i32) -> bool {{\n        matches!(id, {requests})\n    }}")
            names = "".join(f'        {m.name.upper()} => "{m.name}",\n' for m in endpoint.messages)
            print(f"    pub fn name(id: i32) -> &'static str {{\n        match id {{\n{names}        _ => \"unknown\",\n        }}\n    }}")
        print("}")


if __name__ == "__main__":
    main()

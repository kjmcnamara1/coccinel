/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

mod hub;
mod input;
mod page_surface;
mod shell;
mod types;

fn main() -> anyhow::Result<()> {
    shell::run()
}

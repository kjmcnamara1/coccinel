/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

mod config;
mod contract;
mod devtools;
mod hub;
mod input;
mod lua_rt;
mod modal;
mod page_bridge;
mod page_surface;
mod types;
mod ui;

fn main() -> anyhow::Result<()> {
    ui::run()
}

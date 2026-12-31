/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Asynchronous process execution (`fret.spawn`), `PATH` lookup (`fret.which`), and keyring secret lookup.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::thread;

/// Result delivered to the callback of `fret.spawn`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpawnResult {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub error: Option<String>,
}

/// Completed background task waiting to be drained by `LuaRuntime::poll_async`.
#[derive(Debug)]
pub enum AsyncCompletion {
    Spawn {
        id: u64,
        result: SpawnResult,
    },
    Secret {
        id: u64,
        value: Option<String>,
        error: Option<String>,
    },
}

/// Splits a command line string into argv elements without invoking a shell.
pub fn split_command_line(input: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            Some('"') => match ch {
                '"' => quote = None,
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    } else {
                        return Err("trailing backslash in double-quoted string".to_owned());
                    }
                }
                other => current.push(other),
            },
            None => match ch {
                c if c.is_whitespace() => {
                    if in_token {
                        args.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                '\'' | '"' => {
                    in_token = true;
                    quote = Some(ch);
                }
                '\\' => {
                    in_token = true;
                    if let Some(next) = chars.next() {
                        current.push(next);
                    } else {
                        return Err("trailing backslash in command line".to_owned());
                    }
                }
                other => {
                    in_token = true;
                    current.push(other);
                }
            },
            Some(_) => unreachable!("quote is only single or double"),
        }
    }

    if let Some(open) = quote {
        return Err(format!("unterminated quote ({open}) in command line"));
    }
    if in_token {
        args.push(current);
    }
    Ok(args)
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    meta.is_file() && (meta.permissions().mode() & 0o111 != 0)
}

/// Resolves a program path directly or through `PATH`.
pub fn which_program(program: &str) -> Option<String> {
    if program.is_empty() {
        return None;
    }
    if program.contains('/') {
        let candidate = PathBuf::from(program);
        return if is_executable_file(&candidate) {
            Some(candidate.to_string_lossy().into_owned())
        } else {
            None
        };
    }

    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(program);
        if is_executable_file(&candidate) {
            return Some(candidate.to_string_lossy().into_owned());
        }
    }
    None
}

pub fn spawn_background(
    id: u64,
    argv: Vec<String>,
    stdin_data: Option<String>,
    cwd: Option<PathBuf>,
    env: BTreeMap<String, String>,
    tx: Sender<AsyncCompletion>,
) {
    thread::spawn(move || {
        let result = run_process(argv, stdin_data, cwd, env);
        let _ = tx.send(AsyncCompletion::Spawn { id, result });
    });
}

const MAX_SPAWN_OUTPUT_BYTES: u64 = 16 * 1024 * 1024;

fn read_capped(mut reader: impl Read) -> String {
    let mut buf = Vec::new();
    let _ = reader.by_ref().take(MAX_SPAWN_OUTPUT_BYTES).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

fn run_process(
    argv: Vec<String>,
    stdin_data: Option<String>,
    cwd: Option<PathBuf>,
    env: BTreeMap<String, String>,
) -> SpawnResult {
    let Some((program, args)) = argv.split_first() else {
        return SpawnResult {
            code: None,
            stdout: String::new(),
            stderr: String::new(),
            error: Some("spawn argv is empty".to_owned()),
        };
    };

    let mut command = Command::new(program);
    command.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_data.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    if !env.is_empty() {
        command.envs(env);
    }

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            return SpawnResult {
                code: None,
                stdout: String::new(),
                stderr: String::new(),
                error: Some(err.to_string()),
            };
        }
    };

    let stdin_writer = stdin_data.and_then(|data| {
        let mut stdin = child.stdin.take()?;
        Some(thread::spawn(move || {
            let _ = stdin.write_all(data.as_bytes());
        }))
    });
    let stderr_reader = child
        .stderr
        .take()
        .map(|stderr| thread::spawn(move || read_capped(stderr)));
    let stdout = child.stdout.take().map(read_capped).unwrap_or_default();
    if let Some(writer) = stdin_writer {
        let _ = writer.join();
    }
    let stderr = stderr_reader.and_then(|reader| reader.join().ok()).unwrap_or_default();

    match child.wait() {
        Ok(status) => SpawnResult {
            code: status.code(),
            stdout,
            stderr,
            error: None,
        },
        Err(err) => SpawnResult {
            code: None,
            stdout,
            stderr,
            error: Some(err.to_string()),
        },
    }
}

pub fn secret_tool_lookup_background(id: u64, scope: String, option: String, tx: Sender<AsyncCompletion>) {
    thread::spawn(move || {
        let output = Command::new("secret-tool")
            .args(["lookup", "application", "fret", "plugin", &scope, "option", &option])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output();

        let completion = match output {
            Ok(out) if out.status.success() => {
                let mut value = String::from_utf8_lossy(&out.stdout).into_owned();
                if value.ends_with('\n') {
                    value.pop();
                }
                AsyncCompletion::Secret {
                    id,
                    value: Some(value),
                    error: None,
                }
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                if out.status.code() == Some(1) && stderr.is_empty() {
                    AsyncCompletion::Secret {
                        id,
                        value: None,
                        error: None,
                    }
                } else {
                    let message = if stderr.is_empty() {
                        format!("secret-tool exited with status {}", out.status)
                    } else {
                        stderr
                    };
                    AsyncCompletion::Secret {
                        id,
                        value: None,
                        error: Some(message),
                    }
                }
            }
            Err(err) => AsyncCompletion::Secret {
                id,
                value: None,
                error: Some(format!("secret-tool lookup failed: {err}")),
            },
        };
        let _ = tx.send(completion);
    });
}

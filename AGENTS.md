# AGENTS.md

This file provides guidance to AI coding agents when working with code in this repository.

## Project Overview

`wafu` is a keyboard-driven dual-pane file manager for Windows, macOS, and Linux, built with Rust and Slint.

## Crate Boundaries

- `wafu-core` does no I/O: no `std::fs`, `std::process`, `std::thread`, `SystemTime::now()`, environment variables, or Slint types. It takes the time and the OS as a `Msg` or an argument. Every result of I/O comes in as `Msg::Io(IoEvent)`, and every request to the outside goes out as an `Effect`.
- `wafu-io` holds no application state, does not know Slint, and does not log. When a decision is needed, it sends an `IoEvent` to the core and waits for the answer.
- `wafu` (the binary) has no logic. It maps `View` to Slint models, turns Slint events into `Msg`s, and routes `Effect`s to `wafu-io` or the Slint API.
- When in doubt, ask whether the test can be written without a tempdir. If it can, the code belongs in the core.

## Coding Style

Within a file, what is more visible comes first.

- Public types come before the main struct and its `impl`, and internal types and private functions after them. Private methods follow the flow, or the order of the variants of `Command`.
- In `mod tests`, the tests come in the order of the methods they cover, and the helper functions come last.
- Write a `///` doc comment only on a `pub` item.
- Pass any name, path, or user-typed text that `View` shows on a single line through `hide_unprintable`, except in an input field.

## Tests

A unit test covers the rules of its function or type. A `Harness` test covers the wiring from a command through those rules to an `Effect` or `view()`, with one representative case per path, and does not repeat the cases of a rule.

## Implementation Rules

Before adding or changing a command, a default key, a setting, a log line, the text of a popup or the info line, or the user documentation, read the matching section of `docs/implementation-rules.md`.

## Changesets

Add a changeset for a change that users can see (behavior, settings, display, supported OSes), and for no other change: `changesette add --<bump> wafu -m "<summary>"`. The only package is `wafu`, and the three crates take its version.

A breaking change is one that breaks a configuration file or a key binding. While the version is 0.x, it is a minor bump.

## Verifying Changes

After editing, run `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`.

In a Linux container, when a change affects rendering or key input, also run `wafu` under Xvfb and check the change on the screen. Install the build dependencies listed in README.md first.

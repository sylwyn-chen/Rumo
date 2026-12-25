# Rumo

English | [简体中文](README.zh-CN.md)

A lightweight, native MongoDB desktop client written in pure Rust.

Rumo is built with `egui`/`eframe` and the official `mongodb` Rust driver—with no Electron, Tauri, WebView, Node.js, or `mongosh` dependencies.

## Screenshot

![Query Editor and Tree View](assets/query-tree-view.png)

## Features

- **Connection Management**: Connect via Host/Port or URI, with TLS, auth source, saved profiles, and log redaction.
- **Database Browser**: Tree sidebar for databases and collections with quick refresh.
- **Query Editor**: Supports MongoDB shell-style queries, JSON, and Extended JSON with highlighting, formatting, and autocomplete.
- **Result Views**: Switch between Tree, Table, and JSON views with pagination and timing info.
- **Document Editing**: Create, view, edit, and delete documents directly with confirmation prompts.
- **Import & Export**: Export to and import from JSON, JSONL, and CSV.
- **Built-in MCP Server**: Embedded HTTP JSON-RPC server (default port `27080`) with scoped authorization and read-only mode by default.
- **Execution Log & UI**: Built-in query/MCP execution log, Light/Dark/System themes, and English/Chinese localization.

## Tech Stack

- **Language:** Rust (2021 edition)
- **GUI:** [`eframe`](https://crates.io/crates/eframe) / [`egui`](https://crates.io/crates/egui) / `egui_extras` `0.31`
- **MongoDB Driver:** [`mongodb`](https://crates.io/crates/mongodb) `3.8.x` (pinned to `>=3.8.0, <3.9.0` to maintain MongoDB 4.2 / wire version 8+ compatibility)
- **Async Runtime:** `tokio`
- **Serialization & Errors:** `serde`, `serde_json`, `anyhow`, `thiserror`
- **Logging & Config:** `tracing`, `tracing-subscriber`, `directories`

## Requirements

- Rust toolchain (with Cargo)
- MongoDB 4.2 or newer (local or remote)

## Getting Started

Run in development mode:

```bash
cargo run
```

Build a release binary (`target/release/Rumo`):

```bash
cargo build --release
```

Run tests:

```bash
cargo test
```

## Project Structure

```text
src/
├── main.rs            # Entry point, icon export CLI flag, window setup
├── app.rs             # Application state and event loop
├── i18n.rs            # English / Chinese localization
├── logging.rs         # Tracing setup and URI/secret redaction
├── uri_util.rs        # Connection URI parsing helpers
├── file_dialog.rs     # Native file dialog integration
├── config/            # Persistent settings, connection profiles, execution log
├── mcp/               # Embedded MCP HTTP server, JSON-RPC protocol, and tools
├── mongo/             # Connection management, queries, shell parser, schema, transfer
└── ui/                # egui views, dialogs, editors, themes, icons, and logo
```

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT License ([LICENSE-MIT](LICENSE-MIT))

at your option.

# Rumo

[English](README.md) | 简体中文

一个使用纯 Rust 编写的轻量级原生 MongoDB 桌面客户端。

Rumo 基于 `egui`/`eframe` 和官方 `mongodb` Rust 驱动构建——无 Electron、Tauri、WebView、Node.js 或 `mongosh` 依赖。

## 界面预览

![查询编辑器与树形结果视图](assets/query-tree-view.png)

## 功能特性

- **连接管理**：支持主机/端口或 URI 连接、TLS、认证源、保存配置及日志脱敏。
- **数据库浏览**：侧边栏树形展示数据库与集合，支持快速刷新。
- **查询编辑器**：支持 MongoDB Shell 风格语句、JSON 与 Extended JSON，提供语法高亮、格式化与自动补全。
- **多种结果视图**：支持 Tree、Table、JSON 三种视图，展示分页与耗时信息。
- **文档编辑**：支持直接新增、查看、编辑和删除文档，删除前二次确认。
- **数据导入导出**：支持 JSON、JSONL 和 CSV 格式的导入与导出。
- **内置 MCP 服务**：内置 HTTP JSON-RPC 服务（默认端口 `27080`），支持细粒度授权，默认只读。
- **执行日志与界面**：内置查询/MCP 执行日志，支持浅色/深色/跟随系统主题及中英文界面。

## 技术栈

- **语言：** Rust（2021 edition）
- **GUI：** [`eframe`](https://crates.io/crates/eframe) / [`egui`](https://crates.io/crates/egui) / `egui_extras` `0.31`
- **MongoDB 驱动：** [`mongodb`](https://crates.io/crates/mongodb) `3.8.x`（锁定为 `>=3.8.0, <3.9.0`，以兼容 MongoDB 4.2 / wire version 8 及以上版本）
- **异步运行时：** `tokio`
- **序列化与错误处理：** `serde`、`serde_json`、`anyhow`、`thiserror`
- **日志与配置：** `tracing`、`tracing-subscriber`、`directories`

## 环境要求

- Rust 工具链（含 Cargo）
- MongoDB 4.2 及以上版本（本地或远程）

## 快速开始

以开发模式运行：

```bash
cargo run
```

构建 Release 可执行文件（`target/release/Rumo`）：

```bash
cargo build --release
```

运行测试：

```bash
cargo test
```

## 项目结构

```text
src/
├── main.rs            # 程序入口、图标导出 CLI 参数与窗口初始化
├── app.rs             # 应用状态与事件循环
├── i18n.rs            # 中英文国际化支持
├── logging.rs         # Tracing 日志初始化与 URI/凭据脱敏
├── uri_util.rs        # 连接 URI 解析辅助工具
├── file_dialog.rs     # 原生文件对话框集成
├── config/            # 持久化配置、连接配置与执行日志
├── mcp/               # 内置 MCP HTTP 服务、JSON-RPC 协议与工具
├── mongo/             # 连接管理、查询、Shell 解析、Schema 与导入导出
└── ui/                # egui 视图、弹窗、编辑器、主题、图标与 Logo
```

## 开源协议

本项目采用双协议开源，你可以任选其一使用：

- Apache License, Version 2.0（[LICENSE-APACHE](LICENSE-APACHE)）
- MIT License（[LICENSE-MIT](LICENSE-MIT)）

# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Stack

- **Shell**: Tauri 2 desktop app, mobile entry point is wired (`#[cfg_attr(mobile, tauri::mobile_entry_point)]` in `src-tauri/src/lib.rs`).
- **Frontend**: Vue 3 (`^3.5.13`) with `<script setup lang="ts">` SFCs, TypeScript `~5.6.2` (strict), Vite `^6.0.3`.
- **Backend**: Rust 2021, crate `office_tool_lib` with `staticlib` / `cdylib` / `rlib` outputs (desktop + mobile reuse the same `run()`).
- **Package manager**: pnpm (`pnpm-lock.yaml` present, no `packageManager` field pinned).
- **No router, no state store, no UI library, no lint/format/test tooling** are wired yet — the repo is the stock `create-tauri-app` template plus the project name.

## Common commands

All frontend commands run from the repo root; Rust-only commands run from `src-tauri/`.

| Command | What it does |
|---|---|
| `pnpm dev` | Vite dev server only (frontend, no Tauri window). |
| `pnpm tauri dev` | **The actual desktop app** — compiles Rust, opens a window loading Vite from `http://localhost:1420`. Use this for development. |
| `pnpm build` | Type-check with `vue-tsc --noEmit`, then `vite build` into `dist/`. |
| `pnpm tauri build` | Builds the frontend and produces a bundled desktop installer. |
| `pnpm preview` | Serves the built `dist/` in a browser (no Rust). |
| `cd src-tauri && cargo check` | Fast Rust type-check (no link). |
| `cd src-tauri && cargo clippy` | Lints. |
| `cd src-tauri && cargo test` | Runs Rust tests (none authored yet). |

Dev server is pinned to **port 1420** with `strictPort: true` (`vite.config.ts`) — `pnpm tauri` expects this exact port. If another process holds it, the dev command will fail rather than silently picking a new one.

## Frontend layout

Today the entire UI lives in 4 files under `src/`:

- `src/main.ts` — entry. `createApp(App).mount("#app")`; no plugins, no router, no Pinia.
- `src/App.vue` — the only real component; currently the demo greet form.
- `src/assets/` — component-local assets (imported by Vite).
- `src/vite-env.d.ts` — Vite + `*.vue` module shim.

Static assets that should be served at root go in `public/` (e.g., `public/tauri.svg`, `public/vite.svg`).

TypeScript is strict with `noUnusedLocals`, `noUnusedParameters`, and `noFallthroughCasesInSwitch` all on (`tsconfig.json`). Don't suppress these without a reason.

## Backend layout

- `src-tauri/src/main.rs` — thin shim; calls `office_tool_lib::run()`.
- `src-tauri/src/lib.rs` — all app logic: commands, plugin registration, `tauri::Builder`. Mobile reuses this same `run()`.
- `src-tauri/tauri.conf.json` — bundle id `com.ren.office-tool`, dev URL `http://localhost:1420`, frontend dist `../dist`, window 800×600, CSP currently `null`.
- `src-tauri/capabilities/default.json` — Tauri 2 capability file listing allowed permissions per window. Currently grants `core:default` and `opener:default`.
- `src-tauri/build.rs` — `tauri_build::build()`.

No `tauri::Builder::manage(...)`, no `emit`, no async commands — fully stateless today.

## IPC surface

Exactly one command is wired:

- `greet(name: &str) -> String` in `src-tauri/src/lib.rs`, registered via `tauri::generate_handler![greet]`. Called from `src/App.vue` with `invoke("greet", { name })` (imported as `invoke` from `@tauri-apps/api/core`).

The only plugin currently registered is `tauri-plugin-opener` (frontend package `@tauri-apps/plugin-opener`, v2). Its `opener:default` permission is granted in `capabilities/default.json`.

## Adding to either side

**To add a Tauri command:**
1. Declare `#[tauri::command] fn my_cmd(...)` in `src-tauri/src/lib.rs`.
2. Add it to `tauri::generate_handler![greet, my_cmd]`.
3. Call from the frontend with `invoke("my_cmd", { ... })` from `@tauri-apps/api/core`.
4. If the command touches filesystem, network, shell, dialog, etc., grant the matching permission in `src-tauri/capabilities/default.json`.

**To add a Tauri plugin:**
1. Add the crate to `src-tauri/Cargo.toml` (`tauri-plugin-<name> = "2"`).
2. Register it in `src-tauri/src/lib.rs` with `.plugin(tauri_plugin_<name>::init())`.
3. Add the matching `@tauri-apps/plugin-<name>` package with `pnpm add`.
4. Grant the plugin's permission in `src-tauri/capabilities/default.json` (e.g., `fs:default`, `dialog:default`).

**To add a frontend dependency:** `pnpm add <pkg>` from the repo root.

## Editor setup

`/.vscode/extensions.json` recommends **Vue Official**, **Tauri**, and **rust-analyzer**. No `.vscode/settings.json` is committed.

# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Stack

- **Shell**: Tauri 2 desktop app, mobile entry point is wired (`#[cfg_attr(mobile, tauri::mobile_entry_point)]` in `src-tauri/src/lib.rs`).
- **Frontend**: Vue 3 (`^3.5.13`) with `<script setup lang="ts">` SFCs, TypeScript `~5.6.2` (strict), Vite `^6.0.3`. **UI: Element Plus `^2.14.3`** (full import via `app.use(ElementPlus)` in `src/main.ts`; CSS imported from `element-plus/dist/index.css`). All `el-*` components are available globally; no icons package installed yet — buttons use text labels only.
- **Backend**: Rust 2021, crate `office_tool_lib` with `staticlib` / `cdylib` / `rlib` outputs (desktop + mobile reuse the same `run()`). xlsx parsing uses `calamine = "0.36.0"` from a `Vec<u8>` reader (no path on disk needed; bytes come over IPC).
- **Package manager**: pnpm (`pnpm-lock.yaml` present, no `packageManager` field pinned).
- **No router, no state store, no lint/format/test tooling** are wired yet.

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

The UI lives in `src/`:

- `src/main.ts` — entry. `createApp(App).use(ElementPlus).mount("#app")`; imports `element-plus/dist/index.css`. No router, no Pinia.
- `src/App.vue` — thin shell that mounts `<XlsxPreview />`. Holds only global CSS reset (font, body margin, prefers-color-scheme dark).
- `src/components/XlsxPreview.vue` — the real feature component: `<el-upload>` file picker (`:auto-upload="false"`) → readonly `<el-input>` for the basename → `<el-button>` 预览 → reads the file as `ArrayBuffer`, sends `number[]` to `invoke("read_xlsx", { bytes })`, renders one `<el-tab-pane>` per sheet with an `<el-table>`. Uses `ElMessage` for warnings/errors.
- `src/assets/` — component-local assets (imported by Vite).
- `src/vite-env.d.ts` — Vite + `*.vue` module shim.

Static assets that should be served at root go in `public/` (e.g., `public/tauri.svg`, `public/vite.svg`).

TypeScript is strict with `noUnusedLocals`, `noUnusedParameters`, and `noFallthroughCasesInSwitch` all on (`tsconfig.json`). Don't suppress these without a reason.

## Backend layout

- `src-tauri/src/main.rs` — thin shim; calls `office_tool_lib::run()`.
- `src-tauri/src/lib.rs` — all app logic: the `read_xlsx` command, `SheetData`/`XlsxData` serde structs, the `cell_to_string` helper for every `calamine::Data` variant, plugin registration, `tauri::Builder`. Mobile reuses this same `run()`.
- `src-tauri/tauri.conf.json` — bundle id `com.ren.office-tool`, dev URL `http://localhost:1420`, frontend dist `../dist`, window 800×600 (cramped for xlsx grids — likely follow-up to bump), CSP currently `null`.
- `src-tauri/capabilities/default.json` — Tauri 2 capability file listing allowed permissions per window. Grants `core:default`, `opener:default`, `fs:default`. **No `dialog:default`** — file selection happens via the webview `<input type="file">` inside `<el-upload>`, and bytes cross IPC natively under `core:default`.
- `src-tauri/build.rs` — `tauri_build::build()`.

No `tauri::Builder::manage(...)`, no `emit`, no async commands — fully stateless today (state lives in the frontend's Vue refs).

## IPC surface

Exactly one command is wired:

- `read_xlsx(bytes: Vec<u8>) -> Result<XlsxData, String>` in `src-tauri/src/lib.rs`, registered via `tauri::generate_handler![read_xlsx]`. Called from `src/components/XlsxPreview.vue` with `invoke("read_xlsx", { bytes })` (imported as `invoke` from `@tauri-apps/api/core`).
  - **Why bytes, not a path**: Tauri 2's webview `File` object (from `<input type="file">`) does not expose `.path`. Sending the raw bytes lets `<el-upload>` be the picker UI without needing `tauri-plugin-dialog`.
  - **Response shape** (TS view):
    ```ts
    interface SheetData { name: string; headers: string[]; rows: string[][] }
    interface XlsxData { sheets: SheetData[] }
    ```
  - **Convention**: row 0 of each sheet is treated as `headers`; every cell (Int / Float / String / Bool / DateTime / DateTimeIso / DurationIso / Error / Empty) is stringified by `cell_to_string` in `lib.rs` — the frontend never sees a typed `Data` enum.
  - **Errors**: backend returns `Err(String)`; the frontend catches and shows via `ElMessage.error`.

Plugins currently registered: `tauri-plugin-opener` (frontend package `@tauri-apps/plugin-opener`, v2) and `tauri-plugin-fs` (frontend package `@tauri-apps/plugin-fs`, v2). Their `opener:default` and `fs:default` permissions are granted in `capabilities/default.json`. `tauri-plugin-fs` is registered but currently unused by any code — keep it for future file ops.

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

# Files MCP Usage Guide

For protocol details, parameter tables, and safety boundaries see the
[Files MCP reference](MCP.zh-CN.md) (Chinese). This page covers day-to-day usage.

## Starting the server

- **Recommended: the DBX MCP bridge**. Enable the `dbx-files` connection in an MCP
  client that supports DBX plugin MCP (e.g. ZCode); calls reuse saved connections,
  approvals, and permission boundaries, and credentials never reach the client.
- **Standalone stdio mode** (for debugging without the host):

```bash
cargo build --release --manifest-path backend/Cargo.toml
backend/target/release/dbx-plugin-files --mcp
```

The stdio frame ceiling defaults to 16 MiB and is tunable via
`DBX_FILES_MCP_STDIO_MAX_LINE` (violations return `-32700` naming the ceiling).

## Host MCP contribution / external `dbx` MCP server (0.1.101+)

Since 0.1.101 `manifest.json` declares the MCP contribution `io.dbx.files.mcp`
(`external_tools: true`). The tools themselves are unchanged; the declaration
makes DBX recognize the plugin as one that provides MCP tools, so besides the
built-in AI the tools can also be exposed — once the user authorizes it — to the
external `dbx` MCP server (for external MCP clients such as Codex or Claude
Code). The tool list below covers only the 13 connection / workbench tools;
together with the 5 `schedule_*` scheduler tools there are 18, mapped in full
below.

| Tool | Toolset | Access | Purpose |
| --- | --- | --- | --- |
| `files_scan_digest` | `browse` | `read` | Scan a directory; returns aggregate counts/distributions/samples plus a paging cursor |
| `files_cursor_next` | `browse` | `read` | Fetch the next batch of locator rows by cursorId without re-sending filters |
| `files_ui_quick_paths` | `browse` | `read` | Quick-jump paths for a connection |
| `files_ui_focus` | `ui` | `read` | Focus a workbench panel |
| `files_ui_search` | `ui` | `read` | Fill the workbench path field and trigger navigation |
| `files_ui_select` | `ui` | `read` | Locate and highlight an entry by path in the file table |
| `files_ui_state` | `ui` | `read` | Read a UI intent result or the latest workbench snapshot |
| `files_write` | `mutate` | `write` | Write a small file (base64, ≤4 MiB) |
| `files_mkdir` | `mutate` | `write` | Create a directory |
| `files_rename` | `mutate` | `full` | Rename/move |
| `files_delete` | `mutate` | `full` | Delete a file (two-phase) |
| `files_purge` | `mutate` | `full` | Purge a directory tree (two-phase) |
| `files_sync` | `mutate` | `full` | Cross-connection directory sync/copy |
| `schedule_list` | `schedule` | `read` | List scheduled tasks |
| `schedule_history` | `schedule` | `read` | Run history of scheduled tasks |
| `schedule_create` | `schedule` | `write` | Create a scheduled task (two-phase) |
| `schedule_run_now` | `schedule` | `full` | Trigger one immediate run (two-phase) |
| `schedule_delete` | `schedule` | `full` | Delete a scheduled task (two-phase) |

Four toolsets: `browse`, `ui`, `mutate` (write, delete & sync), and `schedule`;
access levels total read 9 / write 3 / full 6.

**Authorization**: read-only by default — until the user grants more, only the
9 `read` tools are exposed to the external `dbx` MCP server; the 9 `write` /
`full` tools need the access ceiling raised and per-tool approval on the Files
Studio plugin card under Settings → MCP → Capabilities. The global MCP policy and
the Plugin Center switch still apply on top. The exact path and labels depend on
the host version.

**Host requirement**: DBX ≥ 0.6.59 (the host only understands the `toolsets` /
`tools` fields from v0.6.59; 0.1.100 required only ≥ 0.5.77, so 0.1.101 narrows
the supported range).

**Differences from standalone stdio mode**: the declaration does not change
stdio behavior. `files_sync` is available only through the host bridge (stdio
refuses it explicitly); `files_ui_*` and `schedule_*` return `UNAVAILABLE` over
stdio; the stdio `tools/list` always advertises all 18 tools. See the
[Files MCP reference](MCP.zh-CN.md), section "方式一：宿主内 MCP 贡献点"
(in Chinese).

## Tool list (13 tools, matching the smoke suite)

| Tool | Purpose |
| --- | --- |
| `files_scan_digest` | Scan a directory; returns aggregate counts/distributions/samples plus a paging cursor |
| `files_cursor_next` | Fetch the next batch of locator rows by cursorId without re-sending filters |
| `files_ui_focus` / `files_ui_search` / `files_ui_select` | Drive host workbench panel/navigation/location |
| `files_ui_state` | Read a UI intent result or the latest workbench snapshot |
| `files_ui_quick_paths` | Quick-jump paths for a connection |
| `files_write` | Write a small file (base64, ≤4 MiB; larger payloads use the transfer channel) |
| `files_mkdir` | Create a directory |
| `files_rename` | Rename/move |
| `files_delete` / `files_purge` | Delete a file / purge a directory tree (both two-phase) |
| `files_sync` | Cross-connection directory sync/copy (incremental compare; `sync:true` mirror-deletes target extras — preview with `dryRun:true` first; returns a jobId to poll via `files/transfer/status`) |

## Typical patterns

**Large-directory discovery**: start with `files_scan_digest` (aggregate + samples);
when you need details, page through `files_cursor_next` with the returned `cursorId`.
Cursors expire after 10 minutes — re-run the digest when they do.

**Two-phase deletes** (`files_delete` / `files_purge`):

```text
First call   files_delete {connectionId, path:"…"}   → preview + one-time confirmToken (60s)
Second call  same arguments + confirmToken (hash must match) → execute + audit
```

`files_purge` refuses the connection root and `/` (red line). Every MCP write is
marked `source:"mcp"` in the audit log.

## Offline verification

```bash
cargo build --release --manifest-path backend/Cargo.toml
python3 scripts/smoke_mcp.py --binary backend/target/release/dbx-plugin-files
```

The smoke suite needs no real storage service; cases that require real backends
(S3/WebDAV/FTP/SFTP/SMB etc.) must be enabled explicitly via environment variables
and print `SKIP` when the environment is absent — never treat an offline pass as a
live-connection pass. On Windows the `sftp` quick protocol is unavailable; use
`sftp-native` for the related live cases.

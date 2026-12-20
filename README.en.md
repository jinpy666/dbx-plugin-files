# Files Studio

[![CI](https://github.com/jinpy666/dbx-plugin-files/actions/workflows/ci.yml/badge.svg)](https://github.com/jinpy666/dbx-plugin-files/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/jinpy666/dbx-plugin-files?display_name=tag)](https://github.com/jinpy666/dbx-plugin-files/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

[中文](README.md) · [Product media](docs/MEDIA.en.md) · [Feature comparison](docs/COMPARISON.en.md) · [MCP usage guide](docs/MCP_USAGE.en.md) · [Files MCP reference](docs/MCP.zh-CN.md) · [Repository split notes](docs/REPOSITORY_SPLIT.en.md) · [Release checklist](docs/RELEASE.en.md)

**Local disks and dozens of remote storage backends, in one DBX panel.** Files Studio
(`io.dbx.files`) is a file workbench for day-to-day file operations and cross-storage
migration: dual-pane side-by-side browsing, drag-and-drop transfers between panes,
directory sync, zip archives, and MCP automation all share one workflow — switch
storage, keep your habits.

> Files · Storage · Transfer: fs, S3, OSS, COS, WebDAV, FTP, SFTP, SMB — browsing,
> transfers, archives, and automation in a single DBX workbench panel.

![Files Studio walkthrough](docs/media/dbx-files-demo.mp4)

**85 storage backends · 13 MCP tools · 7 UI languages · 5 release platforms**

## Why it is worth using

| What you need to do | What Files Studio gives you |
| --- | --- |
| FileZilla-style side-by-side moves | Dual pane with local on one side and remote on the other; cross-pane copy, move, and drag ship with conflict pre-checks and overwrite confirmation |
| Move data between local and remote storage | Unified browse, copy, move, and directory sync with transfer jobs: progress, cancel, and history |
| Inspect and organize files across providers | digest-paged browsing for large directories with sorting, stats, and quick paths, consistent across protocols |
| Handle archives and sharing | zip compress/extract/inline browsing and presigned public links for signature-capable object storage |
| Constrain risky operations | Read-only mode, delete protection, root-path locking, and per-connection timeouts |
| Automate repetitive work | 13 MCP tools reuse connections, policies, and permission boundaries: digest→cursor paging, two-phase deletes |

## Supported backends (87)

Powered by a managed rclone rcd engine with one connection form for all: 32 mainstream
backends get dedicated forms, the remaining 55 generic backends plug in through common
fields plus JSON options (unknown options are rejected alongside the list of valid names).

| Category | Backends |
| --- | --- |
| **Local & network filesystems (8)** | Local disk (fs), SMB / CIFS, WebDAV, FTP, SFTP (OpenDAL), SFTP native (russh, password support), HTTP, HDFS |
| **Object storage (31)** | AWS S3 / MinIO, Google Cloud Storage, Azure Blob, Azure Files, Alibaba Cloud OSS, Tencent Cloud COS, Huawei OBS, Qiniu Kodo, Cloudflare R2, Backblaze B2, Wasabi, DigitalOcean Spaces, Scaleway, IDrive e2, UCloud US3, China Mobile EOS, Netease NOS, Baidu BOS, Volcengine TOS, Kingsoft KS3, Oracle Object Storage, QingStor, OpenStack Swift, Storj, Tardigrade, Sia, Internet Archive, Akamai NetStorage, ImageKit, Cloudinary, DOI (S3-compatible vendors such as Autonomys, Cellar, Infomaniak, Neon and RelAix plug in through the S3 form's provider preset) |
| **International cloud drives (23)** | Google Drive, Google Photos (read-only), Dropbox, OneDrive, iCloud Drive, Box, pCloud, Mega, Proton Drive, Yandex Disk, Koofr, Seafile, Jottacloud, Mail.ru Cloud, HiDrive, Filen, Internxt, OpenDrive, SugarSync, Zoho WorkDrive, premiumize.me, Put.io, Drime |
| **China cloud drives (2)** | Alibaba Drive (resource / share / backup), Huawei Drive |
| **File transfer & relay services (8)** | PikPak, Files.com, 1Fichier, FileLu, Gofile, Linkbox, Pixeldrain, Uloz.to |
| **Enterprise & specialized (4)** | Enterprise File Fabric, Citrix ShareFile, Maytech Quatrix, Shade |
| **Combine & utility backends (8)** | Alias, Union, Combine, Archive, Chunker, Crypt (client-side encryption), Compress, Hasher |
| **Testing (1)** | Memory (in-memory rclone test backend, data never persisted) |

> SFTP ships as a dual stack: the `sftp` quick protocol (OpenDAL, keyfile auth) and
> `sftp-native` (russh, password or keyfile); on Windows use `sftp-native`. FTP supports
> display-name conversion for legacy non-UTF-8 encodings (GBK / Big5 / Shift-JIS and
> more). Vendor-specific S3 endpoint formats are hinted in the form — R2 / Wasabi /
> Spaces and friends connect by copy-paste.

## Dual-pane workbench

- The left pane defaults to the local filesystem while the right pane keeps your
  current remote connection; toggle single/dual pane anytime without losing your place.
- Copy, move, and drag across panes; point the left pane at another saved connection
  to transfer cross-connection. A dead connection self-heals on demand and falls back
  gracefully instead of interrupting long-running work.
- Each pane keeps its own sorting and browsing state, consistent across protocols.

## Highlights

- 87 backend options on one engine (full list above): local filesystems, S3/MinIO,
  Alibaba Cloud OSS, Tencent Cloud COS, Huawei OBS, Cloudflare R2, WebDAV, FTP, SFTP,
  SMB/CIFS — 32 mainstream backends get dedicated forms; the remaining 55 generic
  rclone backends plug in through common fields plus JSON options, with unknown
  options rejected alongside the list of valid names.
- Consistent browse, read, upload, download, copy, move, rename, and delete operations.
- Large-file transfers with progress, cancellation, asynchronous jobs, and the DBX
  binary channel; transfer history is per-connection and clearable.
- zip archives: compress, extract, and inline listing (paged archiveList); directory
  synchronization (syncDir), object-storage presigned links, and root-path restrictions.
- S3-compatible backends support a custom public domain bound per bucket (workbench
  context menu "Public link domain…"): for public buckets "Copy public link"
  emits `https://<domain>/<key>`; unbound buckets keep presigned URLs.
- Alibaba Cloud OSS lists large directories in streamed 200-object pages so the
  first entries show up sooner (`list_chunk` in the advanced JSON overrides it).
- The S3 provider presets add Ceph (RGW); the Other / Ceph presets no longer
  sign `accept-encoding`, fixing 403 signature failures in front of Ceph RGW
  behind an nginx / CloudFlare reverse proxy.
- Safety boundaries live in the connection: read-only mode, delete protection,
  Known Hosts policies, and per-connection timeouts; credentials are managed by DBX
  host secret bindings, never written to plugin configuration or logs.
- Simplified Chinese, Traditional Chinese, English, Spanish, Italian, Japanese,
  and Portuguese UI, with light/dark theme following the host.

### Google Cloud Storage authentication

GCS connections support Service Account JSON and Application Default Credentials
(ADC). Service Account JSON remains the default for compatibility with existing
connections and keeps the Base64 credential in the host secret binding. Select
ADC to let rclone use the host's standard ADC environment, such as credentials
created by `gcloud auth application-default login`; the plugin does not read the
ADC file directly.

See [Feature comparison](docs/COMPARISON.en.md) for the full positioning and
[Product media](docs/MEDIA.en.md) for promotional material.

## MCP automation

Prefer the DBX MCP bridge so calls reuse saved connections, approvals, and
permission boundaries. Standalone stdio mode:

```bash
backend/target/release/dbx-plugin-files --mcp
```

There are 13 tools: `files_scan_digest`, `files_cursor_next`,
`files_ui_focus/search/select/state`, `files_ui_quick_paths`, `files_write`,
`files_mkdir`, `files_rename`, `files_delete`, `files_purge`, and `files_sync`. Use digest plus
cursor paging for large directories; delete and purge require two-phase confirmation;
cross-connection directory sync goes through `files_sync` (dryRun first, then sync).
See the [MCP usage guide](docs/MCP_USAGE.en.md) and the
[Files MCP reference](docs/MCP.zh-CN.md).

Since 0.1.101 the manifest declares an MCP contribution (`io.dbx.files.mcp`):
the 13 tools above plus 5 `schedule_*` scheduler tools (18 in total), grouped
into the browse / mutate / schedule / ui toolsets with declared access levels.
Besides the built-in AI, they can be exposed to the external `dbx` MCP server
once the user authorizes it (read-only by default; write / full tools need
per-tool approval; requires DBX ≥ 0.6.59). See the
[Files MCP reference](docs/MCP.zh-CN.md) for the full mapping.

## Security

For production connections, use root-path locking and read-only mode where possible,
and enable deletion only when required. Credentials for S3, OSS, Tencent COS, Qiniu Kodo,
WebDAV, FTP, SFTP, and SMB are managed by the host secret store; the plugin does not write keys,
private keys, or connection exports to logs or local configuration.

## Installation

Download the `.dbxp` package for your platform from
[GitHub Releases](https://github.com/jinpy666/dbx-plugin-files/releases) and install it
locally from the DBX plugin center. Developers can build candidate packages following
the [repository split notes](docs/REPOSITORY_SPLIT.en.md). Since 0.1.101, Files Studio requires
DBX 0.6.59 or newer (the manifest's MCP toolset and access-level declarations are only
recognized by hosts from that version on).

## Development

```bash
pnpm --dir frontend install
pnpm --dir frontend typecheck && pnpm --dir frontend test && pnpm --dir frontend build
cargo test --locked --manifest-path backend/Cargo.toml
python3 scripts/validate_repo.py && node scripts/connection-forms/verify.mjs files
scripts/test.sh
```

Repository contracts (manifest/backend identity/connection forms) are enforced by
`scripts/validate_repo.py` and `scripts/connection-forms/verify.mjs`; CI builds
candidate packages for five targets (linux-x64, linux-arm64, darwin-arm64,
darwin-x64, windows-x64). Provider capabilities and integration details live under `docs/`.

### Local Docker test environment (optional)

CI runs the throwaway all-protocol smoke via `scripts/container_smoke.sh`. For
local manual verification, `scripts/docker_env.sh` starts a persistent set of
test servers (MinIO / OpenSSH / Samba / mod_dav / pyftpdlib; credentials are
generated at runtime, kept in a local state directory, never committed):

```bash
scripts/docker_env.sh up                      # initialize and start (idempotent, auto-restarts with Docker)
python3 scripts/docker_env_connect_dbx.py     # inject the docker-* storage connections into local DBX (quit DBX first)
scripts/docker_env.sh verify                  # real protocol-level health checks
scripts/docker_env.sh down [--purge]          # stop containers; --purge also removes credentials/data
```

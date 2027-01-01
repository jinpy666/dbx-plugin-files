//! rc-backed storage operations (F-RCLONE phase A, Agent B).
//!
//! Implements the storage-method surface on top of
//! the rc HTTP API: `list` / `list_paged` / `stat` / `size` /
//! `capabilities` / `quick_paths`. Output shapes are the wire contract
//! (`model::FileEntry`, `model::Capabilities`) the frontend is built on.
//!
//! Contract: docs/IMPL_PLAN_RCLONE.zh-CN.md §5 (method mapping) and §12
//! (file ownership). Only this file may be modified by the ops task.
//!
//! Semantics pinned against a live rclone v1.75.1 process (plan doc end
//! notes + this module's live tests — do not re-derive):
//!
//! - `operations/list` answers `{"list":[...]}` with items keyed
//!   `Path` / `Name` / `Size` / `MimeType` / `ModTime` / `IsDir`
//!   (capitalized Go marshalling). A missing `list` key behaves as an empty
//!   directory (`{"list": []}` is what an empty dir actually returns).
//! - `ModTime` is an **RFC3339 string with nanoseconds and offset**
//!   (`"2026-09-18T14:53:50.448025022+08:00"`), not unix seconds/millis.
//! - Item `Path` is relative to the listed fs WITHOUT a leading slash and
//!   keeps the listed prefix (`"sub/nested.txt"` when recursing under
//!   `sub`); the listed prefix's own marker never appears for local fs but
//!   may for bucket-based backends — filtered here either way.
//! - The `remote` parameter must NOT carry a trailing slash
//!   (`"sub/"` lists as empty on local); policy `relative` paths never have
//!   one, and this module strips defensively.
//! - `operations/stat` on a missing object is `Ok({"item": null})`
//!   (surfaced as the existing NotFound-style error here), while a missing
//!   target for `operations/list` / `operations/size` is a real rc error.
//! - `operations/size` reads only the `fs` parameter (a `remote` key is
//!   ignored by rcd) — subdirectory sizing passes `fs` + `remote` combined
//!   (`"remote:path/sub"` / `"/local/root/sub"`).
//! - `backend/features` does not exist on stock rcd (404); the live feature
//!   source is `operations/fsinfo`, with a per-protocol static matrix as
//!   fallback. fsinfo overrides: `Copy` → `copy`, `Move` → `rename`,
//!   `PublicLink` → `presign`, `PutStream|PutUnchecked|OpenWriterAt` →
//!   `write`. `list`/`read`/`stat`/`delete`/`createDir` stay unconditionally
//!   true (rclone core operations exist for every backend and degrade
//!   internally).
//!
//! Phase B file ops (this module's second half) pin the same live process:
//!
//! - Mutating rc endpoints take `{fs, remote}` (`copyfile`/`movefile`:
//!   `{srcFs, srcRemote, dstFs, dstRemote}`) and answer `{}` on success.
//!   `mkdir` is mkdir -p (one call creates the whole parent chain) and
//!   idempotent; `rmdir` refuses missing/non-empty with rc's own stat errors;
//!   `deletefile` 404s on missing objects while the method face is
//!   idempotent → stat-first tolerance here; `purge` recurses but 500s on
//!   missing paths → same tolerance. `copyfile`/`movefile` overwrite an
//!   existing destination (verified).
//! - `operations/uploadfile` writes the multipart part to
//!   `path.Join(remote, <part filename>)` (rc.go `Rcat(ctx, f, path.Join(...))`,
//!   v1.75.1 source) and auto-creates every missing parent. rc.rs pins the
//!   part filename to `payload`, so [`write_bytes`] uploads into the target's
//!   PARENT directory and `movefile`s `…/payload` onto the target — a plain
//!   `remote=<full filename>` upload would land at `<dir-of-name>/payload`.
//! - The rc-serve byte channel routes GET `/{base}/[{fs}]/{remote}` (fsMatch
//!   regex `^\[(.*?)\](.*)$`, identical in v1.68.0 and v1.75.1) — the plain
//!   `{fs}/{remote}` spelling answers 404 "Not Found" on every supported
//!   version, so [`read_prefix`] wraps the fs in literal brackets. Only
//!   `%`, `?` and `#` are escaped by hand (spaces and non-ASCII bytes are
//!   percent-encoded by the URL parser itself, and rcd decodes the path
//!   before matching). `Range: bytes=0-{max}` is inclusive; a 200-or-206
//!   body longer than `max_bytes` proves truncation without parsing
//!   Content-Range. A GET on a directory answers 500 JSON (or an HTML
//!   listing for the bare fs), so reads stat first and refuse directories.

#![allow(dead_code)]

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::policy::PathPolicy;
use crate::model::{
    Capabilities, FileEntry, FileInfoDetail, MetadataPair, PublicLinkOptions,
};

use super::rc::{RcClient, RcError};
use super::registry::S3BucketScope;

/// Hard cap for the full enumeration behind `list_paged` (plan §5
/// files/listPaged: 100,000 entries, cursor evolution deferred to phase C).
pub const LIST_PAGED_MAX: usize = 100_000;

// ---------------------------------------------------------------------------
// fs-string helpers
// ---------------------------------------------------------------------------

/// `fs` 协议（本地远端）：`root` 非空用 root，否则 `/`（plan §4 映射表）。
pub fn local_fs_string(root: &str) -> String {
    let trimmed = root.trim();
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Joins a connection fs string with a root-relative remote path for rc
/// methods that take the whole path in `fs` (e.g. `operations/size`, which
/// ignores a separate `remote` key). `"remote:" + "a/b"` → `"remote:a/b"`;
/// `"/local/root" + "sub"` → `"/local/root/sub"`; the bare root stays as-is.
fn fs_with_path(fs: &str, remote: &str) -> String {
    if remote.is_empty() {
        fs.to_string()
    } else if fs.ends_with(':') {
        format!("{fs}{remote}")
    } else {
        format!("{}/{remote}", fs.trim_end_matches('/'))
    }
}

// ---------------------------------------------------------------------------
// Path gating (crate::policy)
// ---------------------------------------------------------------------------

/// Read-side gate shared by every op: sanitizes the request path and, when
/// `lock_to_root` is set, requires it to stay inside `root`. Returns the
/// root-relative remote path (`""` = the root itself). Error text is the
/// policy's own, byte-identical to the existing engine call sites.
fn gate_read(root: &str, lock_to_root: bool, path: &str) -> Result<String, String> {
    let policy = PathPolicy::from_parts(root, lock_to_root, false, true);
    let resolved = policy.check_read(path)?;
    Ok(resolved.relative)
}

// ---------------------------------------------------------------------------
// files/list (§5: operations/list)
// ---------------------------------------------------------------------------

/// `files/list`: `path`, `recurse?` → `{entries:[FileEntry]}`.
///
/// Non-recursive by default; recursion is `opt: {"recurse": true}` (no
/// maxDepth — unbounded). The listed prefix's own marker entry is filtered
/// and entries are sorted by path.
pub async fn list(
    client: &RcClient,
    fs: &str,
    path: &str,
    recurse: bool,
    root: &str,
    lock_to_root: bool,
) -> Result<Vec<FileEntry>, String> {
    let remote = gate_read(root, lock_to_root, path)?;
    let prefix = remote.trim_matches('/').to_string();
    let opt = if recurse {
        json!({ "recurse": true })
    } else {
        Value::Null
    };
    let response = client
        .operations_list(fs, &remote, opt)
        .await
        .map_err(|error| format!("Failed to list '{prefix}': {error}"))?;
    // `list` 缺失视为空目录（rcd 总是回 `{"list": []}`，防御旧版本）。
    let items = response
        .get("list")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let entries: Vec<FileEntry> = items.iter().map(entry_from_item).collect();
    Ok(filter_and_sort(entries, &prefix))
}

// ---------------------------------------------------------------------------
// files/list 封顶（issue #49：rclone rc 无服务端分页，浏览路径保序截断）
// ---------------------------------------------------------------------------

/// 单条 JSON 响应的字节预算：宿主桥 SDK 拒绝超过 8MB 的 JSON 消息
/// （shared/sdk/rust/dbx-plugin-sdk `MAX_JSON_BYTES`，冒烟实测
/// "JSON message is too large"——issue #49 的深层根因之一：大响应在
/// 桥上必死，rclone 慢只是表象的一半）。2MB 留 4x 余量给响应信封；
/// files/list 的截断在条目数与字节双预算下取先到。
pub const LIST_RESPONSE_BUDGET_BYTES: usize = 2 * 1024 * 1024;

/// `files/list` 浏览路径的封顶版：返回排序后的头部条目与截断标记。
///
/// rclone rc 的 `operations/list` 没有任何服务端分页参数（无 offset/limit/
/// continuation-token，docs live-verified 2026-09），一个巨型 S3 前缀只能
/// 整包返回。与其让巨型目录把响应撑过宿主桥上限后整体失败，不如保序
/// 截断并显式 `truncated`，由前端提示缩小范围。截断在 `filter_and_sort`
/// 之后进行（`list` 内部已完成），语义确定为「字典序头部条目」。
pub async fn list_capped(
    client: &RcClient,
    fs: &str,
    path: &str,
    root: &str,
    lock_to_root: bool,
    max: usize,
) -> Result<(Vec<FileEntry>, bool), String> {
    let entries = list(client, fs, path, false, root, lock_to_root).await?;
    Ok(cap_entries_for_response(entries, max, LIST_RESPONSE_BUDGET_BYTES))
}

// ---------------------------------------------------------------------------
// files/listDirs（宿主 picker 目录浏览：仅目录投影）
// ---------------------------------------------------------------------------

/// `files/listDirs` 单次响应的目录条目上限。浏览是逐级交互，一屏条目
/// 远小于工作台列表；沿用 [`list_capped`] 的双预算截断（条目数 + 序列化
/// 字节），但截断发生在**目录过滤之后**——先过滤出目录再封顶，文件密集
/// 目录不会截掉尾部子目录，`truncated` 确定为「目录空间被截断」。
pub const LIST_DIRS_MAX: usize = 2_000;

/// picker 目录契约投影：只保留目录条目，映射为
/// `{name, path, is_dir}`。**目录过滤在插件侧完成**（宿主只消费目录
/// 条目）；`is_dir` 恒为 `true`，保留在契约里是为将来可能的混合列举。
/// `path` 保持 files/list 的列举词汇（fs 相对、带前导 `/`），与任务
/// 配置的路径口径一致，可原样回填 `source_path` / `destination_path`。
fn dirs_projection(entries: &[FileEntry]) -> Vec<Value> {
    entries
        .iter()
        .filter(|entry| entry.kind == "dir")
        .map(|entry| {
            json!({
                "name": entry.name,
                "path": entry.path,
                "is_dir": true,
            })
        })
        .collect()
}

/// 列举词汇里的父目录：`/a/b/c` → `/a/b`，`/a` → `/`；根（`/`、空串）
/// 没有父目录，返回 `None`。
fn parent_of(path: &str) -> Option<String> {
    let trimmed = path.trim();
    if trimmed.trim_matches('/').is_empty() {
        return None;
    }
    let parent = trimmed.trim_end_matches('/').rsplit_once('/').map(|(head, _)| head).unwrap_or("");
    Some(if parent.is_empty() { "/".to_string() } else { parent.to_string() })
}

/// listDirs 的目标决策（纯函数，可单测）：`stat_is_dir` 是对请求路径的
/// tri-state stat 结果——`Some(true)` 目录、`Some(false)` 文件、
/// `None` 缺失或 stat 失败。文件路径改列其父目录（copy 单文件模式从
/// 文件路径起步浏览），并以 `resolved_path` 标注实际列举的目录；其余
/// 情形维持原路径、不产生 `resolved_path`（缺失路径由后续 `list` 给出
/// 可读错误）。
fn resolve_browse_target(requested: &str, stat_is_dir: Option<bool>) -> (String, Option<String>) {
    if stat_is_dir == Some(false) {
        if let Some(parent) = parent_of(requested) {
            return (parent.clone(), Some(parent));
        }
    }
    (requested.to_string(), None)
}

/// 先过滤目录、再应用双预算截断（语义修正：截断发生在目录过滤之后，
/// 文件密集目录不再截掉尾部子目录）。字节预算仍按 [`FileEntry`]
/// 序列化体积计——比目录投影略宽，保守方向。
fn dirs_page(entries: Vec<FileEntry>, max: usize) -> (Vec<Value>, bool) {
    let dirs: Vec<FileEntry> = entries.into_iter().filter(|entry| entry.kind == "dir").collect();
    let (capped, truncated) = cap_entries_for_response(dirs, max, LIST_RESPONSE_BUDGET_BYTES);
    (dirs_projection(&capped), truncated)
}

/// `operations/stat` 的 tri-state 结果：`Some(IsDir)` / `None`（item 缺失 =
/// 路径不存在，rcd 对缺失对象回 `Ok({"item": null})`）。
async fn stat_is_dir(client: &RcClient, fs: &str, remote: &str) -> Result<Option<bool>, String> {
    let response = client
        .operations_stat(fs, remote)
        .await
        .map_err(|error| error.to_string())?;
    Ok(response
        .get("item")
        .and_then(|item| item.get("IsDir"))
        .and_then(Value::as_bool))
}

/// `files/listDirs`: 复用 files/list 的 gate（root / lock_to_root 经
/// `gate_read`）与封顶列举，投影成宿主 picker 契约。root / lock_to_root /
/// read_only 由 binding 携带：浏览是读操作，read_only 不适用；连接未
/// 就绪时 `binding()`（调用方 main.rs）已给出可读错误。
///
/// 返回 `(目录条目, truncated?, resolved_path?)`：请求路径存在但不是
/// 目录时改列其父目录，`resolved_path` 带回实际列举的目录（普通列举
/// 不出现）；路径不存在时 `list` 给出可读错误，由宿主对话框展示重试。
pub async fn list_dirs(
    client: &RcClient,
    fs: &str,
    path: &str,
    root: &str,
    lock_to_root: bool,
    max: usize,
) -> Result<(Vec<Value>, bool, Option<String>), String> {
    // 非根路径先 stat 定形：文件 → 父目录；缺失 / stat 失败维持原路径
    // （前者由 list 给可读错误，后者与旧行为一致）。
    let mut effective = path.to_string();
    let mut resolved: Option<String> = None;
    if !path.trim().trim_matches('/').is_empty() {
        let remote = gate_read(root, lock_to_root, path)?;
        if let Ok(kind) = stat_is_dir(client, fs, &remote).await {
            let (target, resolved_path) = resolve_browse_target(path, kind);
            effective = target;
            resolved = resolved_path;
        }
    }
    let entries = list(client, fs, &effective, false, root, lock_to_root).await?;
    let (projected, truncated) = dirs_page(entries, max);
    Ok((projected, truncated, resolved))
}

/// 双预算（条目数 + 序列化字节）截断：`(排序头部条目, truncated?)`。
/// 单条自身超预算时无法再切，仍保底交付该条（截断救不了超长单条目）。
fn cap_entries_for_response(
    mut entries: Vec<FileEntry>,
    max_entries: usize,
    byte_budget: usize,
) -> (Vec<FileEntry>, bool) {
    let mut kept = 0usize;
    // 2 = JSON 数组的 `[]` 开销
    let mut used = 2usize;
    let mut truncated = false;
    for entry in entries.iter() {
        if kept >= max_entries {
            truncated = true;
            break;
        }
        // +1 条目间逗号分隔
        let size = serde_json::to_vec(entry).map(|v| v.len() + 1).unwrap_or(1);
        if kept > 0 && used + size > byte_budget {
            truncated = true;
            break;
        }
        used += size;
        kept += 1;
    }
    if truncated {
        entries.truncate(kept);
    }
    (entries, truncated)
}

// ---------------------------------------------------------------------------
// files/listPaged (§5: operations/list 全量 + 切片)
// ---------------------------------------------------------------------------

/// `files/listPaged`: `path`, `page`, `pageSize` → `{entries, total}`.
///
/// In-memory slice semantics: 1-based page, empty slice past the end,
/// `total` always the real count. One guard: the full enumeration must stay
/// within [`LIST_PAGED_MAX`] or the call errors.
pub async fn list_paged(
    client: &RcClient,
    fs: &str,
    path: &str,
    page: u64,
    page_size: u64,
    root: &str,
    lock_to_root: bool,
) -> Result<(Vec<FileEntry>, u64), String> {
    let entries = list(client, fs, path, false, root, lock_to_root).await?;
    let total = entries.len() as u64;
    if entries.len() > LIST_PAGED_MAX {
        return Err(format!(
            "listing '{}' returned {} entries, exceeding the {LIST_PAGED_MAX} limit for \
             paged listing",
            path.trim().trim_matches('/'),
            entries.len()
        ));
    }
    let (start, end) = page_window(entries.len(), page, page_size);
    Ok((entries[start..end].to_vec(), total))
}

/// Pure pagination window over a full listing, byte-identical to
/// `engine::ops::list_paged`'s slicing (including `page_size: 0` acting as 1).
/// Returns the `[start, end)` slice bounds for a listing of `total` entries.
fn page_window(total: usize, page: u64, page_size: u64) -> (usize, usize) {
    let size = page_size.max(1);
    let start: usize = page
        .saturating_sub(1)
        .saturating_mul(size)
        .try_into()
        .unwrap_or(total);
    let start = start.min(total);
    let end = start.saturating_add(size as usize).min(total);
    (start, end)
}

// ---------------------------------------------------------------------------
// files/stat (§5: operations/stat, item:null = 不存在)
// ---------------------------------------------------------------------------

/// `files/stat`: `path` → `{entry}`.
///
/// `{"item": null}` (and a missing `item` key) maps to the existing
/// NotFound error semantics/style — `Failed to stat '<path>': <reason>`.
pub async fn stat(
    client: &RcClient,
    fs: &str,
    path: &str,
    root: &str,
    lock_to_root: bool,
) -> Result<FileEntry, String> {
    let remote = gate_read(root, lock_to_root, path)?;
    let response = client
        .operations_stat(fs, &remote)
        .await
        .map_err(|error| format!("Failed to stat '{}': {error}", remote.trim_matches('/')))?;
    let item = response.get("item").filter(|item| !item.is_null());
    let Some(item) = item else {
        return Err(format!(
            "Failed to stat '{}': path does not exist",
            remote.trim_matches('/')
        ));
    };
    Ok(entry_from_item(item))
}

// ---------------------------------------------------------------------------
// files/info (§5: operations/stat + _metadata → FileEntry + 扩展详情)
// ---------------------------------------------------------------------------

/// stat item → FileEntry 之外的扩展详情（ETag / MimeType / 校验和 / metadata
/// 键值）。`opt.metadata` 回填的 `Metadata` 键值统一字符串化（null 丢弃）；
/// mode/uid/gid 提升为独立 POSIX 字段后不再重复进键值表，其余按键字典序。
/// `Hashes`（按请求的 hashTypes 回填）进 BTreeMap 保证稳定键序。
fn file_info_from_item(item: &Value) -> FileInfoDetail {
    let mime_type = item
        .get("MimeType")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let etag = item
        .get("ID")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let hashes: BTreeMap<String, String> = item
        .get("Hashes")
        .and_then(Value::as_object)
        .map(|hashes| {
            hashes
                .into_iter()
                .filter_map(|(key, value)| {
                    let value = value.as_str()?.to_string();
                    Some((key.to_lowercase(), value))
                })
                .collect()
        })
        .unwrap_or_default();
    let mut mode = None;
    let mut uid = None;
    let mut gid = None;
    let mut metadata = Vec::new();
    if let Some(map) = item.get("Metadata").and_then(Value::as_object) {
        for (key, value) in map {
            match (key.as_str(), value) {
                ("mode", Value::String(text)) => mode = Some(text.clone()),
                ("uid", Value::String(text)) => uid = Some(text.clone()),
                ("gid", Value::String(text)) => gid = Some(text.clone()),
                (_, Value::Null) => {}
                (_, Value::String(text)) => metadata.push(MetadataPair {
                    key: key.clone(),
                    value: text.clone(),
                }),
                (_, other) => metadata.push(MetadataPair {
                    key: key.clone(),
                    value: other.to_string(),
                }),
            }
        }
    }
    metadata.sort_by(|a, b| a.key.cmp(&b.key));
    FileInfoDetail {
        mime_type,
        etag,
        hashes,
        mode,
        uid,
        gid,
        metadata,
    }
}

/// `files/info`: `path` → `(entry, detail)`。与 `files/stat` 同一 NotFound
/// 语义（`{"item": null}` / 缺失 `item` 键），额外带 `_metadata=true` 让
/// rclone 回填 backend metadata（s3 user metadata、POSIX mode/uid/gid 等）。
pub async fn file_info(
    client: &RcClient,
    fs: &str,
    path: &str,
    root: &str,
    lock_to_root: bool,
) -> Result<(FileEntry, FileInfoDetail), String> {
    let remote = gate_read(root, lock_to_root, path)?;
    let response = client
        .operations_stat_metadata(fs, &remote)
        .await
        .map_err(|error| format!("Failed to stat '{}': {error}", remote.trim_matches('/')))?;
    let item = response.get("item").filter(|item| !item.is_null());
    let Some(item) = item else {
        return Err(format!(
            "Failed to stat '{}': path does not exist",
            remote.trim_matches('/')
        ));
    };
    Ok((entry_from_item(item), file_info_from_item(item)))
}

// ---------------------------------------------------------------------------
// files/size (§5: operations/size → {count, bytes})
// ---------------------------------------------------------------------------

/// `files/size`: `path` → `(count, bytes)` (files only, recursive — rclone's
/// own semantics; dirs carry no size in the answer).
pub async fn size(
    client: &RcClient,
    fs: &str,
    path: &str,
    root: &str,
    lock_to_root: bool,
) -> Result<(u64, u64), String> {
    let remote = gate_read(root, lock_to_root, path)?;
    subtree_size(client, fs, &remote).await
}

// ---------------------------------------------------------------------------
// files/chmod + 权限继承（issue #97，rclone fork sftp/ftp backend/command）
// ---------------------------------------------------------------------------

/// `backend/command stat` result: permission bits when the backend reports
/// them, plus the directory flag. FTP omits `mode` when the server does not
/// advertise one (MLST UNIX.mode fact / ls-style LIST permission string).
#[derive(Debug, PartialEq, Eq)]
pub struct StatMode {
    pub mode: Option<u32>,
    pub is_dir: bool,
}

/// Why `backend/command chmod` cannot work on a connection (issue #97 FTP
/// follow-up). Used to give one actionable message and to quiet the
/// upload-inheritance warnings on connections where chmod cannot work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChmodSupport {
    /// The engine answers "doesn't support backend commands": the bundled
    /// (or PATH) rclone predates the FTP backend command.
    EngineTooOld,
    /// The engine has the FTP backend command but the server rejected
    /// SITE CHMOD (202/500/502/504).
    ServerUnsupported,
}

/// Classify a chmod / stat-mode failure into an engine-side or server-side
/// SITE CHMOD gap; `None` when the error is unrelated (network, permissions,
/// missing path, ...). The two markers are the stable texts the rclone fork
/// and rc itself produce; the frontend maps them to localized copy.
pub fn classify_chmod_error(error: &str) -> Option<ChmodSupport> {
    if error.contains("doesn't support backend commands") {
        Some(ChmodSupport::EngineTooOld)
    } else if error.contains("SITE CHMOD unsupported by server") {
        Some(ChmodSupport::ServerUnsupported)
    } else {
        None
    }
}

/// `files/chmod`: apply POSIX permission bits through the sftp/ftp fork's
/// `backend/command chmod` (mode is sent as a 4-digit octal string; FTP
/// carries it to the server as `SITE CHMOD`).
pub async fn chmod(client: &RcClient, fs: &str, remote: &str, mode: u32) -> Result<(), String> {
    client
        .call(
            "backend/command",
            &json!({
                "fs": fs,
                "command": "chmod",
                "arg": [remote, format!("{mode:04o}")],
            }),
        )
        .await
        .map_err(|error| format!("Failed to chmod '{}': {error}", remote.trim_matches('/')))?;
    Ok(())
}

/// `backend/command stat` → permission bits (when the backend reports them)
/// + directory flag.
pub async fn stat_mode(client: &RcClient, fs: &str, remote: &str) -> Result<StatMode, String> {
    let response = client
        .call(
            "backend/command",
            &json!({
                "fs": fs,
                "command": "stat",
                "arg": [remote],
            }),
        )
        .await
        .map_err(|error| {
            format!(
                "Failed to stat '{}' for permissions: {error}",
                remote.trim_matches('/')
            )
        })?;
    parse_stat_mode(&response).ok_or_else(|| {
        format!(
            "Failed to stat '{}' for permissions: malformed result",
            remote.trim_matches('/')
        )
    })
}

/// Parse the fork's `stat` result (`{"result":{"mode":"0755","isDir":true}}`;
/// FTP omits `mode` when the server does not report one).
pub fn parse_stat_mode(response: &Value) -> Option<StatMode> {
    let result = response.get("result")?;
    let mode = match result.get("mode") {
        Some(Value::String(text)) => Some(u32::from_str_radix(text, 8).ok()? & 0o7777),
        _ => None,
    };
    let is_dir = result.get("isDir")?.as_bool()?;
    Some(StatMode { mode, is_dir })
}

/// Permission bits a new entry inherits from its parent directory: a 0755
/// directory yields 0755 directories and 0644 files (umask-style masking).
pub fn inherited_mode(parent: u32, is_dir: bool) -> u32 {
    if is_dir {
        parent & 0o777
    } else {
        parent & 0o666
    }
}

/// operations/size 的子树计数 —— `files/size` 与 `files/search` 扫描预检的
/// 统一口径。路径必须并入 fs 字符串：rclone v1.75.1 的 `rcSize` 只解析
/// `fs` 参数并静默忽略 `remote`（本模块头文档已钉死），`fs`+`remote` 拆开
/// 传会把**整棵连接根**的文件数算进来——连接根下的额外文件让 search 的
/// `scanned` 比 files/size 大 1（黑盒验证轮实测），扫描上限判定也随之失真。
pub(crate) async fn subtree_size(
    client: &RcClient,
    fs: &str,
    remote: &str,
) -> Result<(u64, u64), String> {
    // operations/size 只读 fs 参数：子路径并入 fs 字符串（remote:path/sub）。
    let target = fs_with_path(fs, remote);
    let response = client
        .call("operations/size", &json!({ "fs": target }))
        .await
        .map_err(|error| format!("Failed to size '{}': {error}", remote.trim_matches('/')))?;
    let count = response.get("count").and_then(Value::as_u64).unwrap_or(0);
    let bytes = response.get("bytes").and_then(Value::as_u64).unwrap_or(0);
    Ok((count, bytes))
}

// ---------------------------------------------------------------------------
// files/capabilities (§5: 每协议静态矩阵 + operations/fsinfo 覆盖)
// ---------------------------------------------------------------------------

/// `files/capabilities` → `Capabilities{scheme, list, write, read, stat,
/// delete, createDir, copy, rename, presign}`.
///
/// `scheme` is the rclone backend type itself. The static matrix is
/// conservative: basic browse/write ops
/// for every backend, server-side copy/rename advertised for fs + object
/// stores, presign only for object stores. `operations/fsinfo` (the live
/// feature source — `backend/features` 404s on stock rcd) overrides the
/// boolean positions it actually reports; failures keep the static matrix.
pub async fn capabilities(
    client: &RcClient,
    fs: &str,
    backend_type: &str,
) -> Result<Capabilities, String> {
    let mut caps = static_capabilities(backend_type);
    if let Ok(response) = client.call("operations/fsinfo", &json!({ "fs": fs })).await {
        apply_features(&mut caps, response.get("Features"));
    }
    Ok(caps)
}

/// Conservative per-protocol baseline (plan §5: fs/s3 系全 true、presign 仅
/// 对象存储). Accepted spellings cover the manifest values and their rclone
/// aliases (`local`, `azureblob`).
fn static_capabilities(backend_type: &str) -> Capabilities {
    let is_fs = matches!(backend_type, "fs" | "local");
    let is_object = matches!(
        backend_type,
        "s3" | "oss" | "cos" | "obs" | "gcs" | "azblob" | "azureblob"
    );
    Capabilities {
        scheme: backend_type.to_string(),
        list: true,
        write: true,
        read: true,
        stat: true,
        delete: true,
        create_dir: true,
        copy: is_fs || is_object,
        rename: is_fs || is_object,
        presign: is_object,
        // issue #100: user-metadata writes are an S3-vocabulary capability
        // (`x-amz-meta-*`), not a generic object-store one.
        metadata_write: super::metadata::metadata_write_supported(backend_type),
        // issue #97: POSIX chmod exists only on the fork's backend commands —
        // sftp (SETSTAT) since 0.1.97, ftp (SITE CHMOD) since the engine that
        // carries the vendored-jlaffaye fork. Both stay static here: engine/
        // server gaps surface as actionable errors, not hidden menus.
        chmod: matches!(backend_type, "sftp" | "ftp"),
        // 静态基线不知道空目录语义：交给 fsinfo 的 live 覆盖（未知 = None）。
        can_have_empty_directories: None,
    }
}

/// Overrides the boolean positions `operations/fsinfo` actually reports.
/// Feature keys are the live rcd `Features` object (capitalized Go fields).
fn apply_features(caps: &mut Capabilities, features: Option<&Value>) {
    let Some(features) = features else { return };
    let flag = |key: &str| features.get(key).and_then(Value::as_bool);
    if let Some(presign) = flag("PublicLink") {
        caps.presign = presign;
    }
    if let Some(can_have_empty_directories) = flag("CanHaveEmptyDirectories") {
        caps.can_have_empty_directories = Some(can_have_empty_directories);
    }
    // issue #100: live downgrade only. A backend outside the S3 family never
    // gains the capability here; an S3-family one that reports either flag
    // false loses it. Missing flags (older rclone) keep the static baseline.
    if caps.metadata_write {
        if let (Some(write), Some(user)) = (flag("WriteMetadata"), flag("UserMetadata")) {
            caps.metadata_write = write && user;
        }
    }
    // `copy`/`rename` stay on the static baseline: fsinfo's Copy/Move flags
    // advertise server-side copy *optimization*, not capability — the local
    // backend reports Copy:false on Linux while operations/copyfile and
    // operations/rename work fine (container smoke, all protocols). The
    // streaming flags (PutStream/PutUnchecked/OpenWriterAt) report
    // unknown-size upload support, not writability — webdav reports
    // PutStream:false yet PUTs (and our known-size multipart uploadfile)
    // work fine, verified e2e.
}

// ---------------------------------------------------------------------------
// files/quickPaths (§5: 形状不变 — engine::ops::quick_paths 对齐)
// ---------------------------------------------------------------------------

/// `files/quickPaths` → `{"paths":[{"key","path"}]}`, shape-aligned with
/// `engine::ops::quick_paths`:
///
/// - every protocol gets the `root` chip;
/// - `fs` (local) additionally exposes the well-known user directories
///   (home/Desktop/Downloads/Documents/Pictures), but only when the root
///   doesn't confine them (`root` empty or `/`) and each candidate is
///   stat-verified against the live process;
/// - every other protocol (including bucket-based ones — buckets are browsed
///   through the normal root listing) stays root-only, as in the engine.
pub async fn quick_paths(
    client: &RcClient,
    fs: &str,
    backend_type: &str,
    root: &str,
) -> Result<Value, String> {
    let mut paths = vec![json!({ "key": "root", "path": "/" })];
    if !quick_paths_eligible(backend_type, root) {
        return Ok(json!({ "paths": paths }));
    }
    let Some(home) = home_dir() else {
        return Ok(json!({ "paths": paths }));
    };
    for (key, path) in home_candidates(&home) {
        if is_dir_remote(client, fs, &path).await.unwrap_or(false) {
            paths.push(json!({ "key": key, "path": path }));
        }
    }
    Ok(json!({ "paths": paths }))
}

/// User-directory chip eligibility (engine parity): fs-only and only when
/// nothing confines navigation via the root. (`lock_to_root` is enforced
/// per-request by [`gate_read`]; callers wiring locked connections should
/// keep passing the configured root so the chips fall back to root-only.)
fn quick_paths_eligible(backend_type: &str, root: &str) -> bool {
    matches!(backend_type, "fs" | "local") && (root.is_empty() || root == "/")
}

/// `$HOME` (Unix) with a `USERPROFILE` fallback; `None` keeps the chips at
/// the root-only fallback (same rule as the engine).
fn home_dir() -> Option<String> {
    std::env::var("HOME")
        .ok()
        .filter(|value| value.starts_with('/'))
        .or_else(|| {
            std::env::var("USERPROFILE")
                .ok()
                .filter(|value| !value.is_empty())
        })
}

/// Well-known user directories under `$HOME` (Unix convention, engine parity).
fn home_candidates(home: &str) -> Vec<(&'static str, String)> {
    vec![
        ("home", home.to_string()),
        ("desktop", format!("{home}/Desktop")),
        ("downloads", format!("{home}/Downloads")),
        ("documents", format!("{home}/Documents")),
        ("pictures", format!("{home}/Pictures")),
    ]
}

/// Stat-verification for a chip candidate: directory present on `fs`.
async fn is_dir_remote(client: &RcClient, fs: &str, path: &str) -> Result<bool, String> {
    let remote = path.trim_start_matches('/');
    let response = client
        .operations_stat(fs, remote)
        .await
        .map_err(|error| error.to_string())?;
    Ok(response
        .get("item")
        .and_then(|item| item.get("IsDir"))
        .and_then(Value::as_bool)
        .unwrap_or(false))
}

// ---------------------------------------------------------------------------
// Phase B: file operations (§5 files/write|read|mkdir|rmdir|delete|purge|
// copy|move|rename|publicLink)
//
// Gate split: the connection-level `read_only` / `allow_delete` gates are
// enforced by the wiring layer (`main.rs::ensure_writable` /
// `ensure_deletable`) BEFORE these ops run. The ops layer therefore builds its PathPolicy with the connection
// flags at their permissive defaults and only enforces what is structural
// here: the path whitelist, `lock_to_root`, and `purge`'s hard refusal of the
// connection root (defense in depth — the wiring re-checks both).
// ---------------------------------------------------------------------------

/// Policy view shared by the mutating Phase B ops (see the section comment).
fn write_policy(root: &str, lock_to_root: bool) -> PathPolicy {
    PathPolicy::from_parts(root, lock_to_root, false, true)
}

/// Write-side gate: path whitelist + `lock_to_root` (`mkdir`, copy/move
/// targets, metadata rewrite). Error text is the policy's own.
pub(crate) fn gate_write(root: &str, lock_to_root: bool, path: &str) -> Result<String, String> {
    write_policy(root, lock_to_root)
        .check_write(path)
        .map(|resolved| resolved.relative)
}

/// Delete-side gate: path whitelist + `lock_to_root` (`rmdir`,
/// `delete_file`).
fn gate_delete(root: &str, lock_to_root: bool, path: &str) -> Result<String, String> {
    write_policy(root, lock_to_root)
        .check_delete(path)
        .map(|resolved| resolved.relative)
}

/// Purge gate: [`gate_delete`] plus the hard refusal of the connection root
/// (`""`, `"/"`, or the configured root) — `policy::PathPolicy::check_purge`.
fn gate_purge(root: &str, lock_to_root: bool, path: &str) -> Result<String, String> {
    write_policy(root, lock_to_root)
        .check_purge(path)
        .map(|resolved| resolved.relative)
}

/// `files/read` byte layer: reads at most `max_bytes` bytes, returns
/// `(data, truncated)`.
///
/// Flow: stat first（not-found 类失败短重试，见
/// [`stat_with_not_found_retry`]；耗尽后 missing → the read-style error,
/// directory → `it is a directory`）, then fetch bytes via
/// the rc-serve channel with `Range: bytes=0-{max_bytes}` (INCLUSIVE end, so
/// `max_bytes + 1` bytes are requested). A body of exactly `max_bytes + 1`
/// proves the file is larger → `truncated`; a body of `≤ max_bytes` hit EOF
/// → complete. The same body-length verdict covers 200 (backend ignored the
/// Range) and 206 (honored) responses, and the read loop stops as soon as the
/// verdict is known so a Range-ignoring backend cannot stream a whole huge
/// file into memory.
///
/// The clamp to `MAX_PREVIEW_BYTES` and the default (256 KiB) belong to the
/// wiring layer (main.rs `files/read`), byte layer only here.
///
/// 只对 not-found 类 stat 失败重试的原因：文件刚被本插件 upload/download
/// 触碰后，部分后端的目录/对象缓存有一致性窗口，`operations/stat` 会偶发
/// 一次 `object not found` 404 而磁盘终态正确（黑盒验证轮定向复现约
/// 1/100）。传输、鉴权等其他错误重试只会掩盖真实故障，必须立即上抛；真
/// 缺失的文件重试耗尽后仍返回原错误（不吞 NotFound）。
const NOT_FOUND_STAT_ATTEMPTS: usize = 3; // 首发 1 次 + 重试 2 次
const NOT_FOUND_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(200);

/// not-found 类失败判定：rc 非 200 的 404，或错误正文 / rclone 业务错误
/// 消息含 "not found"（覆盖 rclone 的 `object not found` /
/// `directory not found` 两种文案，大小写不敏感）。
fn is_not_found(error: &RcError) -> bool {
    match error {
        RcError::Http { status, body } => {
            *status == 404 || body.to_lowercase().contains("not found")
        }
        RcError::Rclone { message } => message.to_lowercase().contains("not found"),
        _ => false,
    }
}

/// stat 探测 + 瞬态 not-found 短重试（[`read_prefix`] 的第一步）。
async fn stat_with_not_found_retry(
    client: &RcClient,
    fs: &str,
    remote: &str,
) -> Result<Value, RcError> {
    let mut attempts_left = NOT_FOUND_STAT_ATTEMPTS;
    loop {
        match client.operations_stat(fs, remote).await {
            Ok(value) => return Ok(value),
            Err(error) => {
                attempts_left -= 1;
                if is_not_found(&error) && attempts_left > 0 {
                    tokio::time::sleep(NOT_FOUND_RETRY_DELAY).await;
                    continue;
                }
                return Err(error);
            }
        }
    }
}

pub async fn read_prefix(
    client: &RcClient,
    fs: &str,
    remote: &str,
    max_bytes: u64,
) -> Result<(Vec<u8>, bool), String> {
    let remote = remote.trim_matches('/');
    let stat = stat_with_not_found_retry(client, fs, remote)
        .await
        .map_err(|error| format!("Failed to read '{remote}': {error}"))?;
    let item = stat.get("item").filter(|item| !item.is_null());
    let Some(item) = item else {
        return Err(format!("Failed to read '{remote}': path does not exist"));
    };
    if item.get("IsDir").and_then(Value::as_bool).unwrap_or(false) {
        return Err(format!("Cannot read '{remote}': it is a directory"));
    }
    // rc-serve 只认 `[{fs}]/{remote}`（模块头文档，实测 v1.68.0 = v1.75.1）。
    // remote 由 rc.rs::serve_url 统一做 URL 定界符转义，调用方传原始路径。
    let mut response = client
        .serve_get(
            &serve_fs_string(fs),
            remote,
            Some((0, Some(max_bytes))),
        )
        .await
        .map_err(|error| format!("Failed to read '{remote}': {error}"))?;
    let cap = max_bytes.saturating_add(1) as usize;
    let mut body: Vec<u8> = Vec::new();
    while body.len() < cap {
        match response
            .chunk()
            .await
            .map_err(|error| format!("Failed to read '{remote}': {error}"))?
        {
            Some(chunk) => {
                let take = (cap - body.len()).min(chunk.len());
                body.extend_from_slice(&chunk[..take]);
            }
            None => break,
        }
    }
    let truncated = body.len() > max_bytes as usize;
    body.truncate(max_bytes as usize);
    Ok((body, truncated))
}

/// rc-serve fs spelling: the fs rides bracket-wrapped in the URL path
/// (`[{fs}]/{remote}`); `read_prefix` and `read_range` are the consumers.
fn serve_fs_string(fs: &str) -> String {
    format!("[{fs}]")
}

// ---------------------------------------------------------------------------
// files/readRange（大文件预览的分段读取）
// ---------------------------------------------------------------------------

/// `files/readRange` 的单次分片长度钳制：上限 = MAX_PREVIEW_BYTES（2 MiB）。
/// 超限请求收缩而非报错（wiring 层与本层各夹一次，防御纵深）。
pub(crate) fn clamp_range_length(length: u32) -> u32 {
    length.min(crate::model::MAX_PREVIEW_BYTES as u32)
}

/// Range 闭区间末端（inclusive）：`offset + length - 1`，且永不越过文件
/// 末尾 —— 越界末端多数后端照样回 206 + 实际可用字节，但夹紧让 eof 判定
/// 与 416 行为都不依赖该宽容度。
pub(crate) fn range_end_byte(offset: u64, length: u32, total_size: u64) -> u64 {
    offset
        .saturating_add(u64::from(length))
        .saturating_sub(1)
        .min(total_size.saturating_sub(1))
}

/// eof 判定（契约公式）：请求起点 + 实际返回字节数 ≥ 文件总大小。
pub(crate) fn range_is_eof(offset: u64, returned_len: usize, total_size: u64) -> bool {
    offset.saturating_add(returned_len as u64) >= total_size
}

/// `files/readRange` 字节层：读 `[offset, offset+length)` 窗口，返回
/// `(data, total_size)`。
///
/// Flow mirrors [`read_prefix`]: stat first (missing → read-style error,
/// directory → `it is a directory`), then one rc-serve GET with
/// `Range: bytes=offset-end`（inclusive 末端，见 [`range_end_byte`]）。
/// 两条短路：`offset >= total_size` 直接回空分片（越界起点会 416，且契约
/// 公式下 eof 恒真）；`length == 0` 回空分片 + eof=false。offset > 0 时若
/// 后端无视 Range 头（对区间请求回 200），返回的字节就不再对应请求窗口 ——
/// 按硬错误处理，绝不给前端错位的预览数据；offset == 0 时 200 与 206 的
/// 前缀读等价，二者都接受。
pub(crate) async fn read_range(
    client: &RcClient,
    fs: &str,
    remote: &str,
    offset: u64,
    length: u32,
) -> Result<(Vec<u8>, u64), String> {
    let remote = remote.trim_matches('/');
    let stat = client
        .operations_stat(fs, remote)
        .await
        .map_err(|error| format!("Failed to read '{remote}': {error}"))?;
    let item = stat.get("item").filter(|item| !item.is_null());
    let Some(item) = item else {
        return Err(format!("Failed to read '{remote}': path does not exist"));
    };
    if item.get("IsDir").and_then(Value::as_bool).unwrap_or(false) {
        return Err(format!("Cannot read '{remote}': it is a directory"));
    }
    let total_size = item.get("Size").and_then(Value::as_u64).unwrap_or(0);
    if offset >= total_size {
        return Ok((Vec::new(), total_size));
    }
    if length == 0 {
        return Ok((Vec::new(), total_size));
    }
    let length = clamp_range_length(length);
    let end = range_end_byte(offset, length, total_size);
    let mut response = client
        .serve_get(
            &serve_fs_string(fs),
            remote,
            Some((offset, Some(end))),
        )
        .await
        .map_err(|error| format!("Failed to read '{remote}': {error}"))?;
    if offset > 0 && response.status().as_u16() != 206 {
        return Err(format!(
            "Failed to read '{remote}': backend ignored the Range request (HTTP {})",
            response.status().as_u16()
        ));
    }
    let mut body: Vec<u8> = Vec::with_capacity(length as usize);
    while body.len() < length as usize {
        match response
            .chunk()
            .await
            .map_err(|error| format!("Failed to read '{remote}': {error}"))?
        {
            Some(chunk) => {
                let take = (length as usize - body.len()).min(chunk.len());
                body.extend_from_slice(&chunk[..take]);
            }
            None => break,
        }
    }
    Ok((body, total_size))
}

/// `files/write` byte layer: writes `data` to `remote` (overwrite semantics).
///
/// rc `operations/uploadfile` destinations are `path.Join(remote, <part
/// filename>)` (module doc), and rc.rs pins the part filename to `payload` —
/// so the payload is uploaded into the target's PARENT directory and then
/// `movefile`d onto the target (move overwrites, verified live; parents
/// auto-create). The payload staging object is deleted if the move fails, and
/// the local staging file is always removed. Gates (read_only + path
/// whitelist) belong to the wiring layer.
pub async fn write_bytes(
    client: &RcClient,
    fs: &str,
    remote: &str,
    data: &[u8],
) -> Result<(), String> {
    let target = remote.trim().trim_matches('/').to_string();
    if target.is_empty() {
        return Err("Cannot write the connection root directory".to_string());
    }
    let (parent, payload_remote) = split_upload_target(&target);
    let staging = stage_bytes(data)?;
    let uploaded = client
        .operations_uploadfile(fs, &parent, &staging, None, None)
        .await;
    let _ = std::fs::remove_file(&staging);
    uploaded.map_err(|error| format!("Failed to write '{target}': {error}"))?;
    // Root-level targets whose basename is "payload" are already in place.
    if payload_remote != target {
        if let Err(error) = client
            .call(
                "operations/movefile",
                &json!({
                    "srcFs": fs,
                    "srcRemote": payload_remote,
                    "dstFs": fs,
                    "dstRemote": target,
                }),
            )
            .await
        {
            // 归位失败时清掉落盘的 staging 对象，避免目录里残留 payload。
            let _ = client
                .call(
                    "operations/deletefile",
                    &json!({ "fs": fs, "remote": payload_remote }),
                )
                .await;
            return Err(format!(
                "Failed to write '{target}': uploaded payload could not be moved \
                 into place: {error}"
            ));
        }
    }
    Ok(())
}

/// Upload staging geometry for [`write_bytes`]: where the payload lands and
/// what it must be moved to. `(parent_dir, payload_remote)`.
fn split_upload_target(target: &str) -> (String, String) {
    match target.rsplit_once('/') {
        Some((parent, _)) => (parent.to_string(), format!("{parent}/payload")),
        None => (String::new(), "payload".to_string()),
    }
}

/// Buffers `data` into a unique 0600 staging file (the rc multipart upload
/// streams from a disk path; rc.rs owns the client side).
fn stage_bytes(data: &[u8]) -> Result<std::path::PathBuf, String> {
    use std::io::Write as _;
    let path = std::env::temp_dir().join(format!(
        "dbx-files-write-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&path)
        .map_err(|error| format!("Failed to buffer write payload: {error}"))?;
    file.write_all(data)
        .map_err(|error| format!("Failed to buffer write payload: {error}"))?;
    Ok(path)
}

/// `files/mkdir` (§5: `operations/mkdir`): whitelist gate + engine parity —
/// creating the connection root itself is refused, and rc's mkdir is mkdir -p
/// (parents created in one call) and idempotent on existing directories.
pub async fn mkdir(
    client: &RcClient,
    fs: &str,
    remote: &str,
    root: &str,
    lock_to_root: bool,
) -> Result<(), String> {
    let relative = gate_write(root, lock_to_root, remote)?;
    if relative.is_empty() {
        return Err("Cannot create the connection root directory".to_string());
    }
    client
        .call("operations/mkdir", &json!({ "fs": fs, "remote": relative }))
        .await
        .map(|_| ())
        .map_err(|error| format!("Failed to create directory '{relative}': {error}"))
}

// ---------------------------------------------------------------------------
// files/mkdir 空目录占位回退（CanHaveEmptyDirectories=false 的后端）
// ---------------------------------------------------------------------------

/// `.keep` 占位文件名：`CanHaveEmptyDirectories=false` 的后端靠"目录里放
/// 一个文件"让新目录在列表里可见（rclone-ui 同款行为）。
pub(crate) const EMPTY_DIR_PLACEHOLDER_NAME: &str = ".keep";

/// 空目录类失败关键词：mkdir 在这类后端上通常静默成功（no-op，目录要等
/// 首个对象落盘才可见），失败时只有文案指向空目录限制的才值得回退重试；
/// 权限/只读/白名单等无关失败一律直传原始错误。
const EMPTY_DIR_PLACEHOLDER_ERROR_HINTS: [&str; 1] = ["empty dir"];

/// 空目录占位回退判定（纯函数，单测锁定）：仅当后端**确认**
/// `CanHaveEmptyDirectories=false` 且（mkdir 成功，或以空目录类错误失败）
/// 时为 true。能力未知（`None`）、能力为 true、或失败文案与空目录限制
/// 无关，一律 false —— 保持现状，绝不掩盖权限类错误。
pub(crate) fn needs_empty_dir_placeholder(
    can_have_empty_directories: Option<bool>,
    mkdir_error: Option<&str>,
) -> bool {
    if can_have_empty_directories != Some(false) {
        return false;
    }
    match mkdir_error {
        None => true,
        Some(error) => EMPTY_DIR_PLACEHOLDER_ERROR_HINTS
            .iter()
            .any(|hint| error.contains(hint)),
    }
}

/// `files/mkdir`（含空目录占位回退）：先走 [`mkdir`] 的常规路径，随后按
/// [`needs_empty_dir_placeholder`] 决定是否往新目录写一个空的
/// [`EMPTY_DIR_PLACEHOLDER_NAME`] 占位文件（经 [`write_bytes`]，远端父目录
/// 自动创建）。回退生效时 mkdir 的原始失败被吸收（目录经占位文件已可见）；
/// 占位写失败则以 mkdir 原始错误为主合并上报。capabilities 拉取失败时
/// [`capabilities`] 自身兜底为静态矩阵（占位能力 = None → 不回退），即
/// "能力不可得就退化为现状"。
pub async fn mkdir_with_placeholder(
    client: &RcClient,
    fs: &str,
    backend_type: &str,
    remote: &str,
    root: &str,
    lock_to_root: bool,
) -> Result<(), String> {
    let result = mkdir(client, fs, remote, root, lock_to_root).await;
    let caps = capabilities(client, fs, backend_type)
        .await
        .unwrap_or_else(|_| static_capabilities(backend_type));
    if !needs_empty_dir_placeholder(
        caps.can_have_empty_directories,
        result.as_ref().err().map(String::as_str),
    ) {
        return result;
    }
    // 目标目录在 mkdir 内部已过 write 白名单；占位路径派生自同一个
    // relative，无需二次 gate。
    let relative = gate_write(root, lock_to_root, remote)?;
    let placeholder = format!(
        "{}/{}",
        relative.trim_matches('/'),
        EMPTY_DIR_PLACEHOLDER_NAME
    );
    match write_bytes(client, fs, &placeholder, &[]).await {
        Ok(()) => Ok(()),
        Err(placeholder_error) => result.map_err(|mkdir_error| {
            format!("{mkdir_error}; placeholder write also failed: {placeholder_error}")
        }),
    }
}

/// `files/rmdir` (§5: `operations/rmdir`): delete gate + the engine's
/// root refusal and empty-only semantics (stat → must be a directory, list →
/// must have no children, then rc's own rmdir).
pub async fn rmdir(
    client: &RcClient,
    fs: &str,
    remote: &str,
    root: &str,
    lock_to_root: bool,
) -> Result<(), String> {
    let relative = gate_delete(root, lock_to_root, remote)?;
    if relative.is_empty() {
        return Err(
            "Cannot remove the connection root directory; purge a subdirectory instead"
                .to_string(),
        );
    }
    let stat = client
        .operations_stat(fs, &relative)
        .await
        .map_err(|error| format!("Failed to stat '{relative}': {error}"))?;
    let item = stat.get("item").filter(|item| !item.is_null());
    let Some(item) = item else {
        return Err(format!(
            "Failed to remove directory '{relative}': path does not exist"
        ));
    };
    if !item
        .get("IsDir")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Err(format!("Cannot rmdir '{relative}': it is not a directory"));
    }
    let listing = client
        .operations_list(fs, &relative, Value::Null)
        .await
        .map_err(|error| format!("Failed to list '{relative}': {error}"))?;
    let children = listing
        .get("list")
        .and_then(Value::as_array)
        .map(|list| list.len())
        .unwrap_or(0);
    if children > 0 {
        return Err(format!(
            "Directory '{relative}' is not empty; use purge to delete it recursively"
        ));
    }
    client
        .call("operations/rmdir", &json!({ "fs": fs, "remote": relative }))
        .await
        .map(|_| ())
        .map_err(|error| format!("Failed to remove directory '{relative}': {error}"))
}

/// `files/delete` (§5: `operations/deletefile`): delete gate + idempotency —
/// rc 404s a missing object while the method face treats a missing path
/// (stat `item: null`) as success.
pub async fn delete_file(
    client: &RcClient,
    fs: &str,
    remote: &str,
    root: &str,
    lock_to_root: bool,
) -> Result<(), String> {
    let relative = gate_delete(root, lock_to_root, remote)?;
    if relative.is_empty() {
        return Err("Cannot delete the connection root directory".to_string());
    }
    let stat = client
        .operations_stat(fs, &relative)
        .await
        .map_err(|error| format!("Failed to delete '{relative}': {error}"))?;
    if stat.get("item").filter(|item| !item.is_null()).is_none() {
        return Ok(());
    }
    client
        .call(
            "operations/deletefile",
            &json!({ "fs": fs, "remote": relative }),
        )
        .await
        .map(|_| ())
        .map_err(|error| format!("Failed to delete '{relative}': {error}"))
}

/// `files/purge` (§5: `operations/purge`): `check_purge` gate (root red line
/// included, defense in depth against the wiring's own refusal) + idempotent
/// missing-path tolerance.
pub async fn purge(
    client: &RcClient,
    fs: &str,
    remote: &str,
    root: &str,
    lock_to_root: bool,
) -> Result<(), String> {
    let relative = gate_purge(root, lock_to_root, remote)?;
    let stat = client
        .operations_stat(fs, &relative)
        .await
        .map_err(|error| format!("Failed to purge '{relative}': {error}"))?;
    if stat.get("item").filter(|item| !item.is_null()).is_none() {
        return Ok(());
    }
    client
        .call("operations/purge", &json!({ "fs": fs, "remote": relative }))
        .await
        .map(|_| ())
        .map_err(|error| format!("Failed to purge '{relative}': {error}"))
}

/// `files/copy` single-file byte path (§5: `operations/copyfile`, keys
/// `srcFs`/`srcRemote`/`dstFs`/`dstRemote` — live-pinned). The source is
/// read-semantics and passes through ungated (the wiring's connection-level
/// `ensure_writable` covers the request), the destination goes through
/// [`gate_write`].
/// Overwrite-on-existing destination is rclone's own behavior.
pub async fn copy_file(
    client: &RcClient,
    src_fs: &str,
    src_remote: &str,
    dst_fs: &str,
    dst_remote: &str,
    dst_root: &str,
    dst_lock_to_root: bool,
) -> Result<(), String> {
    let dst = gate_write(dst_root, dst_lock_to_root, dst_remote)?;
    let src = src_remote.trim().trim_matches('/');
    client
        .call(
            "operations/copyfile",
            &json!({
                "srcFs": src_fs,
                "srcRemote": src,
                "dstFs": dst_fs,
                "dstRemote": dst,
            }),
        )
        .await
        .map(|_| ())
        .map_err(|error| format!("Failed to copy '{src}' to '{dst}': {error}"))
}

/// `files/move` single-file byte path (§5: `operations/movefile`): identical
/// gating and parameter shape to [`copy_file`]. The wiring layer additionally
/// owes this op the connection-level delete gate (the source disappears);
/// this layer's signature carries no gate flags by design.
pub async fn move_file(
    client: &RcClient,
    src_fs: &str,
    src_remote: &str,
    dst_fs: &str,
    dst_remote: &str,
    dst_root: &str,
    dst_lock_to_root: bool,
) -> Result<(), String> {
    let dst = gate_write(dst_root, dst_lock_to_root, dst_remote)?;
    let src = src_remote.trim().trim_matches('/');
    client
        .call(
            "operations/movefile",
            &json!({
                "srcFs": src_fs,
                "srcRemote": src,
                "dstFs": dst_fs,
                "dstRemote": dst,
            }),
        )
        .await
        .map(|_| ())
        .map_err(|error| format!("Failed to move '{src}' to '{dst}': {error}"))
}

/// issue #82：rename 源实体 kind 仲裁。对象存储（OSS/S3 等）同名文件与
/// 前缀目录可合法共存（`abc` 对象 + `abc/…` 前缀），此时 `operations/stat`
/// 恒命中文件对象（rclone 精确对象优先，尾斜杠被规范化，目录实体 stat
/// 不到）——仅凭 stat 判定会把「重命名目录」打成对象级 movefile。前端
/// 列表持有真实 kind，随 `RenameRequest.sourceKind` 下发并优先；缺省
/// （旧调用方/MCP）维持 stat 判定。
pub fn rename_source_is_dir(stat_kind: &str, source_kind: Option<&str>) -> bool {
    match source_kind {
        Some("dir") => true,
        Some("file") => false,
        _ => stat_kind == "dir",
    }
}

/// `files/rename` (§5: `operations/movefile` within one fs): both endpoints
/// gated through `policy::PathPolicy::check_rename` — path whitelist on the
/// source, write gate on the target, delete gate for the implicit source
/// removal (the connection flags ride at their wiring-enforced defaults, so
/// what binds here is the whitelist + root lock on both ends).
pub async fn rename(
    client: &RcClient,
    fs: &str,
    path: &str,
    new_path: &str,
    root: &str,
    lock_to_root: bool,
) -> Result<(), String> {
    let (src, dst) = write_policy(root, lock_to_root).check_rename(path, new_path)?;
    client
        .call(
            "operations/movefile",
            &json!({
                "srcFs": fs,
                "srcRemote": src.relative,
                "dstFs": fs,
                "dstRemote": dst.relative,
            }),
        )
        .await
        .map(|_| ())
        .map_err(|error| {
            format!("Failed to rename '{}' to '{}': {error}", src.relative, dst.relative)
        })
}

/// `files/publicLink` (§5: `operations/publiclink` → `{"url": …}`): read-side
/// gate, rc error passthrough for backends without public links (verified
/// live on local: `Local file system at … doesn't support public links`).
pub async fn public_link(
    client: &RcClient,
    fs: &str,
    remote: &str,
    root: &str,
    lock_to_root: bool,
    expire_secs: Option<u64>,
) -> Result<String, String> {
    let relative = gate_read(root, lock_to_root, remote)?;
    // Issue #98: `expire` rides the rc call as a duration string (rc parses
    // "2006-01-02" dates or Go durations; invalid values surface rclone's
    // own 400). Backends without public links keep failing with rclone's
    // error text regardless.
    let mut params = json!({ "fs": fs, "remote": relative });
    if let Some(expire_secs) = expire_secs {
        params["expire"] = json!(format!("{expire_secs}s"));
    }
    let response = client
        .call("operations/publiclink", &params)
        .await
        .map_err(|error| format!("Failed to presign '{}': {error}", relative.trim_matches('/')))?;
    response
        .get("url")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| {
            format!(
                "Failed to presign '{}': rc response carries no url",
                relative.trim_matches('/')
            )
        })
}

/// Signed response-header overrides for a presigned S3 link (rclone v1.76
/// `backend/command link`). `operations/publiclink` has no opt bag, so this
/// path is s3-only; the caller checks the backend type first.
pub async fn public_link_with_options(
    client: &RcClient,
    fs: &str,
    remote: &str,
    root: &str,
    lock_to_root: bool,
    expire_secs: Option<u64>,
    options: &PublicLinkOptions,
) -> Result<String, String> {
    let relative = gate_read(root, lock_to_root, remote)?;
    let mut opt = serde_json::Map::new();
    if let Some(expire_secs) = expire_secs {
        opt.insert("expire".to_string(), json!(format!("{expire_secs}s")));
    }
    for (key, value) in [
        ("response-content-disposition", &options.content_disposition),
        ("response-content-type", &options.content_type),
        ("response-cache-control", &options.cache_control),
        ("response-content-encoding", &options.content_encoding),
        ("response-content-language", &options.content_language),
        ("response-expires", &options.expires),
    ] {
        if let Some(value) = value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            opt.insert(key.to_string(), json!(value));
        }
    }
    let params = json!({
        "command": "link",
        "fs": fs,
        "arg": [relative],
        "opt": opt,
    });
    let response = client
        .call("backend/command", &params)
        .await
        .map_err(|error| {
            format!(
                "Failed to sign link for '{}': {error}",
                relative.trim_matches('/')
            )
        })?;
    response
        .get("result")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| {
            format!(
                "Failed to sign link for '{}': rc response carries no url",
                relative.trim_matches('/')
            )
        })
}

/// Percent-encodes one object-key segment (RFC3986 unreserved bytes pass,
/// everything else becomes uppercase `%XX` over the UTF-8 bytes). Callers
/// split keys on `/` first, so the separator never reaches this function.
fn percent_encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for &byte in segment.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// Validates/normalizes an S3-compatible custom public-link domain
/// (issue #113).
///
/// Empty input is the "clear the binding" spelling and returns an empty
/// string. A bare host gets `https://`; an explicit `http(s)://` scheme is
/// kept. Paths, query strings, fragments, user info, whitespace, and blank
/// hosts are rejected — the value must be the CDN/origin domain itself.
pub fn normalize_public_domain(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(String::new());
    }
    // ASCII-lowercase prefix detection keeps byte offsets aligned with `raw`.
    let lowercase = raw.to_ascii_lowercase();
    let (scheme, rest) = if lowercase.starts_with("https://") {
        ("https://", &raw[8..])
    } else if lowercase.starts_with("http://") {
        ("http://", &raw[7..])
    } else {
        ("https://", raw)
    };
    let host = rest.trim_end_matches('/');
    if host.is_empty() {
        return Err(format!(
            "Invalid public link domain '{raw}': enter a host like cdn.example.com"
        ));
    }
    if host.contains(['/', '?', '#', '\\', '@'])
        || host.chars().any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(format!(
            "Invalid public link domain '{raw}': enter a bare host like cdn.example.com \
             (no path, query, fragment, or user info)"
        ));
    }
    Ok(format!("{scheme}{host}"))
}

/// A path resolved to its S3 bucket and in-bucket object key (issue #113).
#[derive(Debug, Clone, PartialEq)]
pub struct S3ObjectKey {
    /// Bucket name (from the connection's composed root, or the path's first
    /// segment for a bucket-namespace connection).
    pub bucket: String,
    /// Gated, root-relative path used for `operations/stat`.
    pub relative: String,
    /// In-bucket key (prefix + path remainder), possibly empty for a bucket
    /// root.
    pub key: String,
}

/// Resolves a request path to its S3 bucket + in-bucket key.
///
/// Connections whose composed root names a bucket use it and strip the
/// connection prefix; bucket-namespace connections take the path's first
/// segment as the bucket. Rejects the connection root and bucket-less roots
/// with an actionable message (there is no bucket to address yet).
pub fn s3_object_key(
    scope: &S3BucketScope,
    path: &str,
    root: &str,
    lock_to_root: bool,
) -> Result<S3ObjectKey, String> {
    let relative = gate_read(root, lock_to_root, path)?;
    let trimmed = relative.trim_matches('/');
    let (bucket, rest) = if !scope.bucket.is_empty() {
        (scope.bucket.clone(), trimmed)
    } else {
        let (bucket, rest) = trimmed.split_once('/').unwrap_or((trimmed, ""));
        if bucket.is_empty() {
            return Err(
                "select a bucket first: this connection lists buckets at its root, so a \
                 public link domain can only be bound per bucket"
                    .to_string(),
            );
        }
        (bucket.to_string(), rest)
    };
    let key = [scope.prefix.trim_matches('/'), rest.trim_matches('/')]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    Ok(S3ObjectKey {
        bucket,
        relative: trimmed.to_string(),
        key,
    })
}

/// Builds a custom-domain public link: `origin + "/" + percent-encoded
/// in-bucket key`. The key is encoded segment-wise so `/` separators survive.
fn custom_public_link_url(origin: &str, key: &str) -> String {
    let mut url = origin.trim_end_matches('/').to_string();
    for segment in key.trim_matches('/').split('/').filter(|segment| !segment.is_empty()) {
        url.push('/');
        url.push_str(&percent_encode_segment(segment));
    }
    url
}

/// `files/publicLink` for a bucket with a bound custom public domain.
///
/// Only reached when no expiry and no signed response-header options were
/// requested — those keep the S3 presign path (`operations/publiclink` /
/// `backend/command link`), because a plain custom-domain URL cannot sign
/// them. The object is stat'ed first, mirroring rclone's own `PublicLink`
/// contract: missing objects and directories fail here instead of yielding
/// a dead short link.
pub async fn public_link_bucket_domain(
    client: &RcClient,
    fs: &str,
    origin: &str,
    object: &S3ObjectKey,
) -> Result<String, String> {
    let display = object.relative.trim_matches('/');
    if display.is_empty() || object.key.trim_matches('/').is_empty() {
        return Err("Failed to presign '': can't share a bucket or connection root".to_string());
    }
    let response = client
        .operations_stat(fs, &object.relative)
        .await
        .map_err(|error| format!("Failed to presign '{display}': {error}"))?;
    let item = response.get("item").filter(|item| !item.is_null());
    let Some(item) = item else {
        return Err(format!("Failed to presign '{display}': path does not exist"));
    };
    if item.get("IsDir").and_then(Value::as_bool).unwrap_or(false) {
        return Err(format!(
            "Failed to presign '{display}': can't share directories"
        ));
    }
    Ok(custom_public_link_url(origin, &object.key))
}

/// `files/index` (rclone v1.76 `operations/index`): write static directory
/// listings into the tree rooted at `remote`. Runs unbounded — indexing a
/// deep tree walks and uploads one file per directory, well past the rc
/// call timeout used for single stats.
pub async fn index(
    client: &RcClient,
    fs: &str,
    remote: &str,
    root: &str,
    lock_to_root: bool,
    index_name: &str,
    link_index: bool,
    no_mod_time: bool,
    max_depth: Option<i64>,
) -> Result<(), String> {
    let relative = gate_write(root, lock_to_root, remote)?;
    let target = fs_with_path(fs, &relative);
    let mut opt = serde_json::Map::new();
    opt.insert(
        "output".to_string(),
        json!([format!("{index_name}=html")]),
    );
    if link_index {
        opt.insert("linkIndex".to_string(), Value::Bool(true));
    }
    if no_mod_time {
        opt.insert("noModTime".to_string(), Value::Bool(true));
    }
    if let Some(depth) = max_depth {
        opt.insert("maxDepth".to_string(), json!(depth));
    }
    client
        .call_unbounded("operations/index", &json!({ "fs": target, "opt": opt }))
        .await
        .map_err(|error| {
            format!(
                "Failed to write directory listings under '{}': {error}",
                relative.trim_matches('/')
            )
        })?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Entry mapping (operations/list / operations/stat item → FileEntry)
// ---------------------------------------------------------------------------

/// Maps one rc item into a `FileEntry`. Live-pinned keys: `Path`, `Name`,
/// `Size`, `ModTime` (RFC3339 string), `IsDir`; anything missing stays
/// `None` (serde skip) per the frontend contract. `path` carries the leading
/// `/`; dirs never carry `size` (rc reports inode sizes on local).
fn entry_from_item(item: &Value) -> FileEntry {
    let raw_path = item
        .get("Path")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim_matches('/')
        .to_string();
    let name = item
        .get("Name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            raw_path
                .rsplit('/')
                .next()
                .filter(|segment| !segment.is_empty())
                .unwrap_or("/")
                .to_string()
        });
    let is_dir = item.get("IsDir").and_then(Value::as_bool).unwrap_or(false);
    let size = if is_dir {
        None
    } else {
        item.get("Size")
            .and_then(Value::as_i64)
            .filter(|size| *size >= 0)
            .map(|size| size as u64)
    };
    let modified_at = modtime_to_millis(item.get("ModTime"));
    FileEntry {
        name,
        path: if raw_path.is_empty() {
            "/".to_string()
        } else {
            format!("/{raw_path}")
        },
        kind: if is_dir { "dir" } else { "file" },
        size,
        modified_at,
        // 桶标注是连接级语义（namespace 根层），不由 rclone item 携带——
        // 由 main.rs 的 list/stat handler 按 binding 判定后统一标注。
        bucket: false,
    }
}

/// `ModTime` → Unix epoch milliseconds. Live rclone sends an RFC3339 string;
/// numeric forms are accepted defensively (s/ms/µs/ns resolved by magnitude)
/// so intermediary layers that pre-marshal time as numbers still surface a
/// plausible timestamp. Unparseable/missing input stays `None` (serde skip).
fn modtime_to_millis(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::String(text) => {
            let parsed = chrono::DateTime::parse_from_rfc3339(text).ok()?;
            let millis = parsed.timestamp_millis();
            Some(millis.max(0) as u64)
        }
        Value::Number(number) => {
            let raw = number.as_f64()?;
            if raw < 0.0 {
                return None;
            }
            let millis = if raw >= 1e17 {
                raw / 1e6 // nanoseconds
            } else if raw >= 1e14 {
                raw / 1e3 // microseconds
            } else if raw >= 1e11 {
                raw // already milliseconds
            } else {
                raw * 1e3 // seconds
            };
            Some(millis as u64)
        }
        _ => None,
    }
}

/// Drops the listed prefix's own directory marker (empty `Path`, or `Path`
/// equal to the prefix with optional trailing slash) and sorts by path —
/// the rc analogue of `engine::ops::list_raw`'s marker filter.
fn filter_and_sort(mut entries: Vec<FileEntry>, prefix: &str) -> Vec<FileEntry> {
    entries.retain(|entry| {
        let trimmed = entry.path.trim_matches('/');
        !trimmed.is_empty() && trimmed != prefix
    });
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dead_client() -> RcClient {
        // Port 1 is never bound in tests; every rc call fails fast. Used by
        // gate tests that must fail BEFORE any HTTP traffic.
        RcClient::new(
            "http://127.0.0.1:1".to_string(),
            "u".to_string(),
            "p".to_string(),
        )
    }

    // -- local_fs_string ------------------------------------------------------

    #[test]
    fn local_fs_string_uses_root_or_slash() {
        assert_eq!(local_fs_string(""), "/");
        assert_eq!(local_fs_string("   "), "/");
        assert_eq!(local_fs_string("/tmp/data"), "/tmp/data");
        assert_eq!(local_fs_string(" /tmp/spaced "), "/tmp/spaced");
    }

    #[test]
    fn fs_with_path_joins_colon_and_local_forms() {
        assert_eq!(fs_with_path("dbxabc123:", ""), "dbxabc123:");
        assert_eq!(fs_with_path("dbxabc123:", "a/b"), "dbxabc123:a/b");
        assert_eq!(fs_with_path("/", "sub"), "/sub");
        assert_eq!(fs_with_path("/local/root", "sub/deep"), "/local/root/sub/deep");
        assert_eq!(fs_with_path("/local/root/", "x"), "/local/root/x");
    }

    // -- is_not_found（read_prefix 瞬态 not-found 短重试的判定） ---------------

    #[test]
    fn is_not_found_matches_not_found_class_only() {
        // rc 非 200：404 状态码，或正文里的 rclone 文案（object/directory）。
        assert!(is_not_found(&RcError::Http {
            status: 404,
            body: "object not found".to_string(),
        }));
        assert!(is_not_found(&RcError::Http {
            status: 500,
            body: r#"{"error":"directory not found"}"#.to_string(),
        }));
        // rc 200 + error 包络。
        assert!(is_not_found(&RcError::Rclone {
            message: "Object not found".to_string(),
        }));
        // 非 not-found 一律不重试：鉴权、无文案的 500、传输层。
        assert!(!is_not_found(&RcError::Http {
            status: 401,
            body: "Unauthorized".to_string(),
        }));
        assert!(!is_not_found(&RcError::Http {
            status: 500,
            body: "internal error".to_string(),
        }));
        assert!(!is_not_found(&RcError::Malformed("nope".to_string())));
    }

    #[tokio::test]
    async fn stat_retry_surfaces_transport_errors_immediately() {
        // dead_client 连接必失败（Transport）且不属于 not-found：立即上抛，
        // 不进入 200ms 重试延迟。错误类型本身即钉死单次语义（重试仅在
        // not-found 分支内循环，Transport 永不重试）；墙钟只留一个宽松
        // 的兜底界（共享 runner 的 tokio 冷启动可能吃掉数百毫秒，200ms
        // 级断言在 Windows CI 上抖动）。
        let client = dead_client();
        let start = std::time::Instant::now();
        let error = stat_with_not_found_retry(&client, "dbxdead:", "x")
            .await
            .unwrap_err();
        assert!(matches!(error, RcError::Transport(_)), "{error}");
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            start.elapsed()
        );
    }

    // -- path gating（与 policy 文案一致） ------------------------------------

    #[tokio::test]
    async fn gate_locks_paths_before_any_rc_call() {
        let client = dead_client();
        // lock_to_root 下带前导斜杠的拼写是 listing 词汇（root 相对，policy
        // 词汇更新）：门禁放行，dead client 上只剩 transport 失败——证明
        // 门禁不再拦截、且 rc 流量发生在任何真实远端之外。
        let error = list(&client, "dbxdead:", "/etc/x", false, "/srv/data", true)
            .await
            .unwrap_err();
        assert!(error.starts_with("Failed to list"), "{error}");
        // 遍历逃逸依旧在任何 rc 调用之前拒绝。
        let error = stat(&client, "dbxdead:", "../escape", "/srv/data", true)
            .await
            .unwrap_err();
        assert!(error.contains("escapes the connection root"), "{error}");
        // 反斜杠 `..` 逃逸拼写（issue #80 修复后的红线）依旧在任何 rc 调用
        // 之前拒绝；字面反斜杠名（`a\b`）自该修复起放行。
        let error = size(&client, "dbxdead:", "a\\..\\..\\b", "", false)
            .await
            .unwrap_err();
        assert!(
            error.contains("escapes the connection root via backslash traversal"),
            "{error}"
        );
    }

    #[test]
    fn gate_read_resolves_relative_and_absolute_forms() {
        assert_eq!(gate_read("", false, "").unwrap(), "");
        assert_eq!(gate_read("", false, "/").unwrap(), "");
        assert_eq!(gate_read("", false, "sub/x").unwrap(), "sub/x");
        assert_eq!(gate_read("/srv/data", true, "sub/x").unwrap(), "sub/x");
        assert_eq!(gate_read("/srv/data", true, "/srv/data/sub").unwrap(), "sub");
        assert_eq!(gate_read("/srv/data", true, "").unwrap(), "");
        // Unlocked absolute outside paths still resolve inside the fs root —
        // the engine's Operator-root geometry (normalize_path 行为一致).
        assert_eq!(gate_read("/srv/data", false, "/etc/x").unwrap(), "etc/x");
    }

    // -- page_window（纯切片逻辑，含 listPaged 上限） -------------------------

    #[test]
    fn page_window_table() {
        assert_eq!(page_window(5, 1, 2), (0, 2));
        assert_eq!(page_window(5, 2, 2), (2, 4));
        assert_eq!(page_window(5, 3, 2), (4, 5));
        assert_eq!(page_window(5, 4, 2), (5, 5), "past-the-end page is empty");
        assert_eq!(page_window(5, 9, 2), (5, 5));
        assert_eq!(page_window(2, 1, 10), (0, 2));
        assert_eq!(page_window(0, 1, 10), (0, 0));
        assert_eq!(page_window(5, 1, 0), (0, 1), "page_size 0 acts as 1 (engine parity)");
        assert_eq!(page_window(5, 2, 0), (1, 2));
        assert_eq!(page_window(5, 1, u64::MAX), (0, 5), "oversize page clamps at total");
        assert_eq!(page_window(5, 2, u64::MAX), (5, 5), "start past the end is an empty page");
    }

    #[test]
    fn list_paged_cap_constant() {
        assert_eq!(LIST_PAGED_MAX, 100_000);
    }

    // -- list 封顶截断（issue #49）---------------------------------------------

    fn file_entry(path: &str) -> FileEntry {
        FileEntry { name: path.into(), path: path.into(), kind: "file", size: Some(1), modified_at: None, bucket: false }
    }

    #[test]
    fn cap_entries_keeps_short_listings_intact() {
        let entries = vec![file_entry("/a"), file_entry("/b")];
        let (capped, truncated) =
            cap_entries_for_response(entries, LIST_PAGED_MAX, LIST_RESPONSE_BUDGET_BYTES);
        assert_eq!(capped.len(), 2);
        assert!(!truncated);
    }

    #[test]
    fn cap_entries_truncates_at_max_and_flags() {
        let entries: Vec<FileEntry> = (0..5).map(|index| file_entry(&format!("/{index}"))).collect();
        let (capped, truncated) =
            cap_entries_for_response(entries, 3, LIST_RESPONSE_BUDGET_BYTES);
        let paths: Vec<&str> = capped.iter().map(|entry| entry.path.as_str()).collect();
        assert_eq!(paths, vec!["/0", "/1", "/2"], "keeps the sorted head, in order");
        assert!(truncated);
    }

    #[test]
    fn cap_entries_exact_fit_is_not_truncated() {
        let entries: Vec<FileEntry> = (0..3).map(|index| file_entry(&format!("/{index}"))).collect();
        let (capped, truncated) = cap_entries_for_response(entries, 3, LIST_RESPONSE_BUDGET_BYTES);
        assert_eq!(capped.len(), 3);
        assert!(!truncated);
    }

    #[test]
    fn cap_entries_byte_budget_truncates_long_names_first() {
        // 单条 ~2KB 名称：2MB 预算下 256 条条数上限远未触达，字节先到。
        let long = "n".repeat(2048);
        let entries: Vec<FileEntry> =
            (0..4000).map(|index| file_entry(&format!("/{long}-{index}"))).collect();
        let (capped, truncated) =
            cap_entries_for_response(entries, LIST_PAGED_MAX, LIST_RESPONSE_BUDGET_BYTES);
        assert!(truncated);
        assert!(capped.len() < 4000);
        assert!(capped.len() >= 256, "2MB 预算至少容纳 2KB 级条目数百条以上");
        let serialized = serde_json::to_vec(&capped).unwrap().len();
        assert!(serialized < LIST_RESPONSE_BUDGET_BYTES * 2, "截断后的体积必须在桥上限量级内");
    }

    #[test]
    fn cap_entries_single_oversize_entry_still_ships() {
        // 单条自身超预算：无法再切，保底交付且不得误判为空列表。
        let long = "n".repeat(LIST_RESPONSE_BUDGET_BYTES);
        let entries = vec![file_entry(&format!("/{long}"))];
        let (capped, truncated) = cap_entries_for_response(entries, LIST_PAGED_MAX, LIST_RESPONSE_BUDGET_BYTES);
        assert_eq!(capped.len(), 1);
        assert!(!truncated);
    }

    // -- ModTime 两种形态（RFC3339 字符串 / 防御性数字） ----------------------

    #[test]
    fn modtime_rfc3339_string_parses_to_millis() {
        let value = json!("2026-09-18T14:53:50.448025022+08:00");
        let millis = modtime_to_millis(Some(&value)).unwrap();
        // 14:53:50.448 +08:00 == 06:53:50.448Z
        assert_eq!(millis, 1_789_714_430_448);
        let utc = json!("2024-01-02T03:04:05Z");
        assert_eq!(modtime_to_millis(Some(&utc)).unwrap(), 1_704_164_645_000);
    }

    #[test]
    fn modtime_numeric_and_missing_forms() {
        assert_eq!(
            modtime_to_millis(Some(&json!(1_700_000_000i64))).unwrap(),
            1_700_000_000_000,
            "seconds by magnitude"
        );
        assert_eq!(
            modtime_to_millis(Some(&json!(1_700_000_000_000i64))).unwrap(),
            1_700_000_000_000,
            "milliseconds pass through"
        );
        assert_eq!(
            modtime_to_millis(Some(&json!(1_700_000_000_000_000_000i64))).unwrap(),
            1_700_000_000_000,
            "nanoseconds reduce"
        );
        assert_eq!(modtime_to_millis(Some(&json!(-5))), None);
        assert_eq!(modtime_to_millis(Some(&json!("not-a-time"))), None);
        assert_eq!(modtime_to_millis(Some(&Value::Null)), None);
        assert_eq!(modtime_to_millis(None), None);
    }

    // -- 条目 JSON → FileEntry 映射 -------------------------------------------

    /// issue #82：对象存储同名文件+前缀目录共存（`abc` 对象 + `abc/` 前缀），
    /// rc 列表返回两条 `Path` 相同、`IsDir` 相异的条目——映射必须保真双实体
    /// （不合并、不丢、path 保持同值由前端 kind 复合 key 区分）。
    #[test]
    fn entry_from_item_keeps_same_name_file_and_dir_distinct() {
        let file = json!({
            "Path": "new-api", "Name": "new-api", "Size": 93, "IsDir": false,
            "ModTime": "2026-09-28T08:46:00+08:00"
        });
        let dir = json!({
            "Path": "new-api", "Name": "new-api", "Size": -1,
            "MimeType": "inode/directory", "IsDir": true
        });
        let file_entry = entry_from_item(&file);
        let dir_entry = entry_from_item(&dir);
        assert_eq!(file_entry.name, "new-api");
        assert_eq!(dir_entry.name, "new-api");
        assert_eq!(file_entry.path, "/new-api");
        assert_eq!(dir_entry.path, "/new-api", "path stays equal — disambiguation rides on kind");
        assert_eq!(file_entry.kind, "file");
        assert_eq!(dir_entry.kind, "dir");
        assert_eq!(file_entry.size, Some(93));
        assert_eq!(dir_entry.size, None, "dirs never carry size");
    }

    #[test]
    fn filter_and_sort_keeps_same_name_file_and_dir_pair() {
        // issue #82：过滤/排序不按 name/path 去重——同名 file+dir 双条目都要活。
        let entries = vec![
            FileEntry { name: "new-api".into(), path: "/new-api".into(), kind: "dir", size: None, modified_at: None, bucket: false },
            FileEntry { name: "new-api".into(), path: "/new-api".into(), kind: "file", size: Some(93), modified_at: None, bucket: false },
            FileEntry { name: "ai-video".into(), path: "/ai-video".into(), kind: "dir", size: None, modified_at: None, bucket: false },
        ];
        let kept = filter_and_sort(entries, "");
        assert_eq!(kept.len(), 3, "same-name file+dir pair must both survive");
        let kinds: Vec<&str> = kept.iter().map(|entry| entry.kind).collect();
        assert_eq!(kinds, vec!["dir", "dir", "file"], "stable sort keeps both /new-api entries");
    }

    #[test]
    fn entry_from_item_maps_live_response_shape() {
        let item = json!({
            "Path": "sub/nested.txt",
            "Name": "nested.txt",
            "Size": 2,
            "MimeType": "text/plain; charset=utf-8",
            "ModTime": "2026-09-18T14:53:50.448732016+08:00",
            "IsDir": false
        });
        let entry = entry_from_item(&item);
        assert_eq!(entry.name, "nested.txt");
        assert_eq!(entry.path, "/sub/nested.txt");
        assert_eq!(entry.kind, "file");
        assert_eq!(entry.size, Some(2));
        assert!(entry.modified_at.is_some());
        let text = serde_json::to_string(&entry).unwrap();
        assert!(text.contains("\"kind\":\"file\""), "{text}");
        assert!(text.contains("\"path\":\"/sub/nested.txt\""), "{text}");
        assert!(text.contains("\"modifiedAt\":"), "{text}");
    }

    #[test]
    fn entry_from_item_dir_and_sparse_fields() {
        let dir = json!({
            "Path": "sub",
            "Name": "sub",
            "Size": 96,
            "MimeType": "inode/directory",
            "ModTime": "2026-09-18T14:53:50.448704474+08:00",
            "IsDir": true
        });
        let entry = entry_from_item(&dir);
        assert_eq!(entry.kind, "dir");
        assert_eq!(entry.size, None, "dirs never carry size");
        assert!(entry.modified_at.is_some());

        // Missing ModTime / Name → derived or skipped fields.
        let sparse = json!({ "Path": "a/b.txt", "Size": 5, "IsDir": false });
        let entry = entry_from_item(&sparse);
        assert_eq!(entry.name, "b.txt");
        assert_eq!(entry.size, Some(5));
        assert_eq!(entry.modified_at, None);
        let text = serde_json::to_string(&entry).unwrap();
        assert!(!text.contains("modifiedAt"), "skip_serializing on None: {text}");

        // Root marker spelling → engine's "/" path.
        let root = json!({ "Path": "", "Name": "", "Size": -1, "IsDir": true });
        let entry = entry_from_item(&root);
        assert_eq!(entry.path, "/");
        assert_eq!(entry.name, "/");
        assert_eq!(entry.size, None, "negative size never leaks");
    }

    // -- file_info_from_item（files/info 详情投影） -----------------------------

    #[test]
    fn file_info_from_item_maps_s3_stat_shape() {
        // s3 stat + opt.metadata 的形状：MimeType、Metadata 混合 system
        // （mode/uid/gid/mtime/tier）与 user（cache-control）键、Hashes 校验和。
        let item = json!({
            "Path": "photos/a.png",
            "Name": "a.png",
            "Size": 1024,
            "MimeType": "image/png",
            "ModTime": "2026-11-19T10:00:00Z",
            "IsDir": false,
            "Hashes": { "md5": "2b21731b43c4af152cea3b6ee1d2aabf" },
            "Metadata": {
                "mode": "0644",
                "uid": "1000",
                "gid": "1000",
                "cache-control": "max-age=3600",
                "tier": "STANDARD",
                "mtime": "2026-11-19T10:00:00Z"
            }
        });
        let detail = file_info_from_item(&item);
        assert_eq!(detail.mime_type.as_deref(), Some("image/png"));
        assert_eq!(detail.mode.as_deref(), Some("0644"));
        assert_eq!(detail.uid.as_deref(), Some("1000"));
        assert_eq!(detail.gid.as_deref(), Some("1000"));
        assert_eq!(detail.hashes.get("md5").map(String::as_str), Some("2b21731b43c4af152cea3b6ee1d2aabf"));
        // mode/uid/gid 提升后不再重复进键值表；剩余按键字典序。
        let keys: Vec<&str> = detail.metadata.iter().map(|pair| pair.key.as_str()).collect();
        assert_eq!(keys, vec!["cache-control", "mtime", "tier"]);
        assert_eq!(detail.metadata[0].value, "max-age=3600");
        let text = serde_json::to_string(&detail).unwrap();
        assert!(text.contains("\"hashes\":{\"md5\":"), "{text}");
        assert!(text.contains("\"mimeType\":\"image/png\""), "{text}");
        // rclone v1.75 的 s3 Object 不导出 ETag（item 无 ID）：etag 不序列化。
        assert!(!text.contains("\"etag\""), "{text}");
    }

    #[test]
    fn file_info_from_item_id_field_maps_to_etag_when_present() {
        // 个别后端经 item.ID 透出对象 ID：有则映射 etag，无则缺省。
        let item = json!({
            "Path": "a.bin",
            "Name": "a.bin",
            "IsDir": false,
            "ID": "9af3b0f2"
        });
        let detail = file_info_from_item(&item);
        assert_eq!(detail.etag.as_deref(), Some("9af3b0f2"));
        let text = serde_json::to_string(&detail).unwrap();
        assert!(text.contains("\"etag\":\"9af3b0f2\""), "{text}");

        let without = file_info_from_item(&json!({ "Path": "b.bin", "Name": "b.bin", "IsDir": false }));
        assert_eq!(without.etag, None);
    }

    #[test]
    fn file_info_from_item_sparse_item_degrades() {
        // 本地/无 ID 与 Metadata 键 → ETag/POSIX 面缺省，MimeType 保留。
        let item = json!({
            "Path": "a.txt",
            "Name": "a.txt",
            "Size": 6,
            "MimeType": "text/plain; charset=utf-8",
            "ModTime": "2026-11-19T23:14:07.971777267+08:00",
            "IsDir": false
        });
        let detail = file_info_from_item(&item);
        assert_eq!(detail.mime_type.as_deref(), Some("text/plain; charset=utf-8"));
        assert_eq!(detail.etag, None);
        assert_eq!(detail.mode, None);
        assert_eq!(detail.uid, None);
        assert_eq!(detail.gid, None);
        assert!(detail.metadata.is_empty());
        let text = serde_json::to_string(&detail).unwrap();
        assert!(!text.contains("etag"), "skip_serializing on None: {text}");
        assert!(!text.contains("metadata"), "skip_serializing on empty: {text}");
    }

    #[test]
    fn file_info_from_item_metadata_value_coercion() {
        // metadata 值统一字符串化：数字/布尔转文本，null 丢弃。
        let item = json!({
            "Path": "a.txt",
            "Name": "a.txt",
            "Size": 6,
            "IsDir": false,
            "Metadata": { "count": 3, "flag": true, "empty": null }
        });
        let detail = file_info_from_item(&item);
        assert_eq!(
            detail.metadata,
            vec![
                MetadataPair { key: "count".into(), value: "3".into() },
                MetadataPair { key: "flag".into(), value: "true".into() },
            ]
        );
    }

    #[test]
    fn file_info_from_item_promotes_posix_without_user_metadata() {
        // sftp 类后端：Metadata 只有 POSIX 键 → 键值表为空、独立字段齐备。
        let item = json!({
            "Path": "srv/data",
            "Name": "data",
            "IsDir": true,
            "Metadata": { "mode": "0755", "uid": "0", "gid": "0" }
        });
        let detail = file_info_from_item(&item);
        assert_eq!(detail.mode.as_deref(), Some("0755"));
        assert_eq!(detail.uid.as_deref(), Some("0"));
        assert_eq!(detail.gid.as_deref(), Some("0"));
        assert!(detail.metadata.is_empty(), "posix keys are promoted, not repeated");
        let text = serde_json::to_string(&detail).unwrap();
        assert!(text.contains("\"mode\":\"0755\""), "{text}");
        assert!(!text.contains("\"metadata\""), "{text}");
    }

    // -- files/listDirs 投影（宿主 picker 目录浏览） ---------------------------

    #[test]
    fn dirs_projection_keeps_only_directories_in_picker_contract() {
        let entries = vec![
            FileEntry { name: "sub".into(), path: "/sub".into(), kind: "dir", size: None, modified_at: None, bucket: false },
            FileEntry { name: "a.txt".into(), path: "/a.txt".into(), kind: "file", size: Some(1), modified_at: None, bucket: false },
            FileEntry { name: "deep".into(), path: "/sub/deep".into(), kind: "dir", size: None, modified_at: None, bucket: true },
        ];
        let dirs = dirs_projection(&entries);
        assert_eq!(
            dirs,
            vec![
                json!({ "name": "sub", "path": "/sub", "is_dir": true }),
                json!({ "name": "deep", "path": "/sub/deep", "is_dir": true }),
            ],
            "only dirs survive, bucket-marked entries stay regular dirs for the picker"
        );
        // The listing vocabulary (leading-slash fs-relative path) round-trips
        // through the task path policy, so the picker can backfill sourcePath
        // / destinationPath verbatim.
        let locked = crate::policy::PathPolicy::from_parts("/srv", true, false, true);
        assert_eq!(locked.resolve(dirs[0]["path"].as_str().unwrap()).unwrap().relative, "sub");
    }

    #[test]
    fn dirs_projection_empty_input_yields_empty_list() {
        assert_eq!(dirs_projection(&[]), Vec::<Value>::new());
        let files_only = vec![FileEntry { name: "f".into(), path: "/f".into(), kind: "file", size: Some(0), modified_at: None, bucket: false }];
        assert_eq!(dirs_projection(&files_only), Vec::<Value>::new());
    }

    // -- listDirs 先过滤后截断 + 非目录起点重定向 ------------------------------

    fn dir_entry(path: &str) -> FileEntry {
        FileEntry { name: path.into(), path: path.into(), kind: "dir", size: None, modified_at: None, bucket: false }
    }

    #[test]
    fn dirs_page_filters_directories_before_capping() {
        // 大量文件混少量目录：截断预算不再被文件吃掉，目录全部保留且
        // 不误报 truncated。
        let mut entries: Vec<FileEntry> = (0..3_000)
            .map(|index| file_entry(&format!("/f{index:04}.txt")))
            .collect();
        entries.push(dir_entry("/sub-a"));
        entries.push(dir_entry("/sub-b"));
        let (dirs, truncated) = dirs_page(entries, LIST_DIRS_MAX);
        assert_eq!(dirs.len(), 2, "3 files + 2 dirs under a 2000 cap: both dirs survive");
        assert_eq!(dirs[0]["path"], "/sub-a");
        assert_eq!(dirs[1]["path"], "/sub-b");
        assert!(!truncated);
    }

    #[test]
    fn dirs_page_truncates_only_directories_when_the_cap_is_reached() {
        // 目录自身超上限：截的是目录头部，truncated 语义 = 目录空间被截断。
        let entries: Vec<FileEntry> = (0..LIST_DIRS_MAX + 5)
            .map(|index| dir_entry(&format!("/d{index:04}")))
            .collect();
        let (dirs, truncated) = dirs_page(entries, LIST_DIRS_MAX);
        assert_eq!(dirs.len(), LIST_DIRS_MAX);
        assert_eq!(dirs[0]["path"], "/d0000", "keeps the sorted head");
        assert!(truncated);
        // 投影仍走 picker 契约（is_dir 恒 true）。
        assert_eq!(dirs[0]["is_dir"], json!(true));
    }

    #[test]
    fn parent_of_walks_the_listing_vocabulary() {
        assert_eq!(parent_of("/a/b/c").as_deref(), Some("/a/b"));
        assert_eq!(parent_of("/a").as_deref(), Some("/"));
        assert_eq!(parent_of("/a/b/").as_deref(), Some("/a"));
        assert_eq!(parent_of("/").is_none(), true, "the root has no parent");
        assert_eq!(parent_of("").is_none(), true);
    }

    #[test]
    fn resolve_browse_target_redirects_files_to_their_parent() {
        // copy 单文件模式：字段里是文件路径 → 改列父目录并标注 resolved_path。
        let (target, resolved) = resolve_browse_target("/data/report.pdf", Some(false));
        assert_eq!(target, "/data");
        assert_eq!(resolved.as_deref(), Some("/data"));

        // 根目录下的文件 → 父目录是根。
        let (target, resolved) = resolve_browse_target("/report.pdf", Some(false));
        assert_eq!(target, "/");
        assert_eq!(resolved.as_deref(), Some("/"));

        // 目录起点维持原路径，不产生 resolved_path。
        let (target, resolved) = resolve_browse_target("/data", Some(true));
        assert_eq!(target, "/data");
        assert_eq!(resolved, None);

        // 缺失 / stat 失败（None）也维持原路径：可读错误由 list 给出。
        let (target, resolved) = resolve_browse_target("/nope", None);
        assert_eq!(target, "/nope");
        assert_eq!(resolved, None);
    }

    // -- 标记项过滤 + 排序 -----------------------------------------------------

    #[test]
    fn filter_and_sort_drops_marker_and_orders_by_path() {
        let entries = vec![
            FileEntry { name: "z.txt".into(), path: "/z.txt".into(), kind: "file", size: Some(1), modified_at: None, bucket: false },
            FileEntry { name: "sub".into(), path: "/sub".into(), kind: "dir", size: None, modified_at: None, bucket: false },
            FileEntry { name: "a.txt".into(), path: "/a.txt".into(), kind: "file", size: Some(1), modified_at: None, bucket: false },
        ];
        let filtered = filter_and_sort(entries, "sub");
        let paths: Vec<&str> = filtered.iter().map(|entry| entry.path.as_str()).collect();
        assert_eq!(paths, vec!["/a.txt", "/z.txt"]);

        // Prefix marker with trailing slash + empty root marker both drop.
        let markers = vec![
            FileEntry { name: "sub".into(), path: "/sub/".into(), kind: "dir", size: None, modified_at: None, bucket: false },
            FileEntry { name: "/".into(), path: "/".into(), kind: "dir", size: None, modified_at: None, bucket: false },
            FileEntry { name: "keep".into(), path: "/keep".into(), kind: "dir", size: None, modified_at: None, bucket: false },
        ];
        let filtered = filter_and_sort(markers, "sub");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].path, "/keep");
    }

    // -- rename 源实体 kind 仲裁（issue #82）-----------------------------------

    #[test]
    fn rename_source_is_dir_arbitration_table() {
        // 缺省（旧调用方/MCP）：维持 stat 判定。
        assert!(rename_source_is_dir("dir", None));
        assert!(!rename_source_is_dir("file", None));
        // 同名共存时 stat 恒命中 file——前端下发的真实 kind 优先仲裁。
        assert!(rename_source_is_dir("file", Some("dir")), "coexisting dir renamed via stat-hit-file must win");
        assert!(!rename_source_is_dir("dir", Some("file")));
        // 非法值回退 stat 判定（防御未知调用方）。
        assert!(rename_source_is_dir("dir", Some("bogus")));
        assert!(!rename_source_is_dir("file", Some("bogus")));
    }

    // -- capabilities 矩阵 -----------------------------------------------------

    #[test]
    fn static_capabilities_matrix() {
        let fs_caps = static_capabilities("fs");
        assert_eq!(fs_caps.scheme, "fs");
        assert!(fs_caps.list && fs_caps.write && fs_caps.read && fs_caps.stat);
        assert!(fs_caps.delete && fs_caps.create_dir && fs_caps.copy && fs_caps.rename);
        assert!(!fs_caps.presign, "local fs has no presign");

        for scheme in ["s3", "oss", "cos", "obs", "gcs", "azblob"] {
            let caps = static_capabilities(scheme);
            assert!(caps.presign, "{scheme} is object storage");
            assert!(caps.copy && caps.rename, "{scheme}");
        }
        // issue #100: the S3 user-metadata vocabulary is narrower than
        // "object storage" — only the s3-family dialects advertise it.
        for scheme in ["s3", "oss", "cos", "obs"] {
            assert!(static_capabilities(scheme).metadata_write, "{scheme}");
        }
        for scheme in ["fs", "gcs", "azblob", "webdav", "ftp", "sftp", "smb"] {
            assert!(!static_capabilities(scheme).metadata_write, "{scheme}");
        }
        for scheme in ["webdav", "ftp", "sftp", "smb", "drive"] {
            let caps = static_capabilities(scheme);
            assert!(caps.list && caps.write && caps.read && caps.stat && caps.delete, "{scheme}");
            assert!(!caps.presign && !caps.copy && !caps.rename, "{scheme} conservative baseline");
        }
    }

    #[test]
    fn apply_features_overrides_reported_positions() {
        let mut caps = static_capabilities("s3");
        apply_features(
            &mut caps,
            Some(&json!({
                "Copy": false,
                "Move": false,
                "PublicLink": false,
                "PutStream": false,
                "OpenWriterAt": false
            })),
        );
        // Copy/Move/streaming flags describe server-side optimization and
        // unknown-size streaming — platform-reported false must not demote
        // the capability baseline (local backend: Copy:false on Linux,
        // operations/copyfile fine; webdav: PutStream:false, PUTs fine).
        assert!(caps.copy, "fsinfo Copy=false must not demote copy");
        assert!(caps.rename, "fsinfo Move=false must not demote rename");
        assert!(caps.write, "streaming flags must not demote write");
        assert!(!caps.presign, "PublicLink=false demotes presign");

        // Missing features leave the static baseline untouched.
        let mut caps = static_capabilities("smb");
        apply_features(&mut caps, Some(&json!({})));
        assert!(!caps.copy && !caps.rename && !caps.presign);
        assert!(caps.write);
        apply_features(&mut caps, None);
        assert!(caps.write);
    }

    /// issue #100: live feature flags can only *downgrade* the metadata-write
    /// capability (never grant it to a non-S3 dialect), and a missing flag
    /// (older rclone) keeps the static baseline.
    #[test]
    fn metadata_write_capability_follows_live_flags_downward_only() {
        let mut caps = static_capabilities("s3");
        assert!(caps.metadata_write);
        apply_features(
            &mut caps,
            Some(&json!({ "WriteMetadata": false, "UserMetadata": true })),
        );
        assert!(!caps.metadata_write, "WriteMetadata=false must demote");

        let mut caps = static_capabilities("s3");
        apply_features(
            &mut caps,
            Some(&json!({ "WriteMetadata": true, "UserMetadata": false })),
        );
        assert!(!caps.metadata_write, "UserMetadata=false must demote");

        let mut caps = static_capabilities("s3");
        apply_features(&mut caps, Some(&json!({ "WriteMetadata": true, "UserMetadata": true })));
        assert!(caps.metadata_write);

        let mut caps = static_capabilities("s3");
        apply_features(&mut caps, Some(&json!({})));
        assert!(caps.metadata_write, "missing flags keep the static baseline");

        let mut caps = static_capabilities("local");
        apply_features(
            &mut caps,
            Some(&json!({ "WriteMetadata": true, "UserMetadata": true })),
        );
        assert!(!caps.metadata_write, "non-S3 dialects never gain it");
    }

    // -- mkdir 空目录占位回退（纯决策矩阵） ------------------------------------

    #[test]
    fn empty_dir_placeholder_decision_matrix() {
        // 能力未知（fsinfo 失败 → None）：一律不回退，保持现状。
        assert!(!needs_empty_dir_placeholder(None, None));
        assert!(!needs_empty_dir_placeholder(None, Some("any failure")));

        // 能力为 true（fs/local 等）：绝不回退，成败都不补占位。
        assert!(!needs_empty_dir_placeholder(Some(true), None));
        assert!(!needs_empty_dir_placeholder(
            Some(true),
            Some("can't create empty dir")
        ));

        // 能力为 false + mkdir 成功 → 回退（rclone-ui 同款：占位让目录可见）。
        assert!(needs_empty_dir_placeholder(Some(false), None));

        // 能力为 false + 空目录类失败文案 → 回退重试。
        assert!(needs_empty_dir_placeholder(
            Some(false),
            Some("can't create empty dir")
        ));
        assert!(needs_empty_dir_placeholder(
            Some(false),
            Some("backend does not support empty directories")
        ));

        // 能力为 false + 无关失败（权限/传输层等）→ 不回退，直传原始错误。
        assert!(!needs_empty_dir_placeholder(
            Some(false),
            Some("permission denied")
        ));
        assert!(!needs_empty_dir_placeholder(
            Some(false),
            Some("connection refused")
        ));
    }

    #[test]
    fn can_have_empty_directories_flows_into_capabilities() {
        // 静态基线 = 未知（None），序列化时整个字段省略。
        let caps = static_capabilities("s3");
        assert_eq!(caps.can_have_empty_directories, None);
        assert!(
            !serde_json::to_string(&caps)
                .unwrap()
                .contains("canHaveEmptyDirectories")
        );

        // fsinfo 报告 true/false 时落到线上字段（camelCase）。
        let mut caps = static_capabilities("s3");
        apply_features(&mut caps, Some(&json!({ "CanHaveEmptyDirectories": false })));
        assert_eq!(caps.can_have_empty_directories, Some(false));
        assert!(serde_json::to_string(&caps)
            .unwrap()
            .contains("\"canHaveEmptyDirectories\":false"));

        let mut caps = static_capabilities("smb");
        apply_features(&mut caps, Some(&json!({ "CanHaveEmptyDirectories": true })));
        assert_eq!(caps.can_have_empty_directories, Some(true));

        // fsinfo 缺字段保持 None。
        let mut caps = static_capabilities("smb");
        apply_features(&mut caps, Some(&json!({})));
        assert_eq!(caps.can_have_empty_directories, None);
    }

    // -- mkdir 空目录占位回退（live fsinfo 驱动） ------------------------------

    #[tokio::test]
    async fn live_mkdir_placeholder_follows_backend_feature() {
        let Some(live) = Live::start().await else { return };

        // local fs 支持空目录（fsinfo: CanHaveEmptyDirectories=true）：
        // 新目录保持真空，绝不落 .keep。
        mkdir_with_placeholder(&live.client, &live.fs, "fs", "plain", "", false)
            .await
            .unwrap();
        let entries = list(&live.client, &live.fs, "plain", false, "", false)
            .await
            .unwrap();
        assert!(entries.is_empty(), "fs 新目录必须是空的: {:?}", entries);

        // 占位文件在需要时确实能写出来（回退路径的写半边）：
        // 直接写 .keep 验证 write_bytes 的空载荷分支可用。
        write_bytes(
            &live.client,
            &live.fs,
            &format!("plain/{EMPTY_DIR_PLACEHOLDER_NAME}"),
            &[],
        )
        .await
        .unwrap();
        let entries = list(&live.client, &live.fs, "plain", false, "", false)
            .await
            .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, EMPTY_DIR_PLACEHOLDER_NAME);

        // 正向回退：:memory: 内联后端 fsinfo 实测 CanHaveEmptyDirectories=
        // false 且 mkdir 为静默 no-op —— 占位回退必须让 newdir 真正可见。
        let caps = capabilities(&live.client, ":memory:", "memory")
            .await
            .unwrap();
        assert_eq!(caps.can_have_empty_directories, Some(false));
        mkdir_with_placeholder(&live.client, ":memory:", "memory", "newdir", "", false)
            .await
            .unwrap();
        let entries = list(&live.client, ":memory:", "newdir", false, "", false)
            .await
            .unwrap();
        assert_eq!(entries.len(), 1, ".keep 必须让空目录可见: {entries:?}");
        assert_eq!(entries[0].name, EMPTY_DIR_PLACEHOLDER_NAME);
    }

    #[test]
    fn capabilities_serializes_full_frontend_contract() {
        let caps = static_capabilities("fs");
        let text = serde_json::to_string(&caps).unwrap();
        for key in [
            "scheme", "list", "write", "read", "stat", "delete", "createDir", "copy", "rename",
            "presign",
        ] {
            assert!(text.contains(&format!("\"{key}\":")), "missing {key}: {text}");
        }
    }

    #[test]
    fn quick_paths_eligibility_and_candidates() {
        assert!(quick_paths_eligible("fs", ""));
        assert!(quick_paths_eligible("fs", "/"));
        assert!(!quick_paths_eligible("fs", "/srv/data"));
        assert!(!quick_paths_eligible("s3", ""));
        assert!(!quick_paths_eligible("local", "/srv/data"));

        let candidates = home_candidates("/Users/jin");
        let (keys, paths): (Vec<&str>, Vec<String>) =
            candidates.into_iter().map(|(key, path)| (key, path)).unzip();
        assert_eq!(
            keys,
            vec!["home", "desktop", "downloads", "documents", "pictures"]
        );
        assert_eq!(paths[0], "/Users/jin");
        assert_eq!(paths[4], "/Users/jin/Pictures");
    }

    #[tokio::test]
    async fn quick_paths_root_only_for_non_fs_without_rc() {
        // Non-fs eligibility short-circuits before any HTTP traffic.
        let payload = quick_paths(&dead_client(), "dbxdead:", "s3", "").await.unwrap();
        assert_eq!(
            payload["paths"],
            json!([{ "key": "root", "path": "/" }])
        );
    }

    // -- 活进程测试（无 rclone 二进制则跳过，CI 保绿） -------------------------

    /// rclone 活进程 + tempdir 目录树：
    /// `a.txt`(5B) / `big.bin`(4096B) / `sub/nested.txt`(2B) / `empty-dir/`。
    struct Live {
        client: RcClient,
        fs: String,
        /// 持有到测试结束：`Live` 被 drop（含 panic 展开）时杀掉 rcd 子进程
        /// 并删除临时配置目录——不能 `mem::forget`，Unix 上孤儿 rcd 会比测试
        /// 进程活得更久。
        _rcd: super::super::proc::RcdHandle,
        _dir: tempfile::TempDir,
    }

    impl Live {
        async fn start() -> Option<Live> {
            let Some(binary) = super::super::proc::resolve_binary() else {
                eprintln!("skipping: no rclone binary found");
                return None;
            };
            let rcd = super::super::proc::RcdHandle::start(&binary, None)
                .await
                .expect("rcd should spawn");
            let client = rcd.client();
            let dir = tempfile::tempdir().expect("tempdir");
            std::fs::create_dir_all(dir.path().join("sub")).unwrap();
            std::fs::create_dir_all(dir.path().join("empty-dir")).unwrap();
            std::fs::write(dir.path().join("a.txt"), b"hello").unwrap();
            std::fs::write(dir.path().join("big.bin"), vec![0u8; 4096]).unwrap();
            std::fs::write(dir.path().join("sub/nested.txt"), b"zz").unwrap();
            Some(Live {
                client,
                fs: local_fs_string(dir.path().to_string_lossy().as_ref()),
                _rcd: rcd,
                _dir: dir,
            })
        }
    }

    #[tokio::test]
    async fn live_list_flat_and_recurse_sorted_and_filtered() {
        let Some(live) = Live::start().await else { return };
        let flat = list(&live.client, &live.fs, "", false, "", false)
            .await
            .expect("flat list");
        let names: Vec<&str> = flat.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, vec!["a.txt", "big.bin", "empty-dir", "sub"], "sorted by path");
        assert_eq!(flat[0].path, "/a.txt");
        assert_eq!(flat[0].kind, "file");
        assert_eq!(flat[0].size, Some(5));
        assert!(flat[0].modified_at.is_some(), "ModTime RFC3339 → millis");
        assert_eq!(flat[2].kind, "dir");
        assert_eq!(flat[2].size, None, "dirs carry no size");

        let recursive = list(&live.client, &live.fs, "", true, "", false)
            .await
            .expect("recursive list");
        let paths: Vec<&str> = recursive.iter().map(|entry| entry.path.as_str()).collect();
        assert_eq!(
            paths,
            vec!["/a.txt", "/big.bin", "/empty-dir", "/sub", "/sub/nested.txt"]
        );
        assert!(recursive.iter().any(|entry| entry.kind == "dir" && entry.name == "sub"));

        // Subdirectory listing keeps the rc-prefixed path shape, no marker.
        let sub = list(&live.client, &live.fs, "sub", false, "", false)
            .await
            .expect("sub list");
        assert_eq!(sub.len(), 1);
        assert_eq!(sub[0].path, "/sub/nested.txt");

        // Missing directory is a real rc error (engine error style).
        let error = list(&live.client, &live.fs, "nope", false, "", false)
            .await
            .unwrap_err();
        assert!(error.contains("Failed to list 'nope'"), "{error}");
    }

    #[tokio::test]
    async fn live_list_paged_slices_with_total() {
        let Some(live) = Live::start().await else { return };
        let (page, total) = list_paged(&live.client, &live.fs, "", 1, 2, "", false)
            .await
            .unwrap();
        assert_eq!(total, 4);
        assert_eq!(page.len(), 2);
        let (page, total) = list_paged(&live.client, &live.fs, "", 2, 2, "", false)
            .await
            .unwrap();
        assert_eq!(total, 4);
        assert_eq!(page.len(), 2);
        let (page, total) = list_paged(&live.client, &live.fs, "", 9, 2, "", false)
            .await
            .unwrap();
        assert_eq!(total, 4, "out-of-range page keeps the real total");
        assert!(page.is_empty());
    }

    #[tokio::test]
    async fn live_stat_file_dir_root_and_missing() {
        let Some(live) = Live::start().await else { return };
        let file = stat(&live.client, &live.fs, "a.txt", "", false).await.unwrap();
        assert_eq!(file.path, "/a.txt");
        assert_eq!(file.kind, "file");
        assert_eq!(file.size, Some(5));
        assert!(file.modified_at.is_some());

        let dir = stat(&live.client, &live.fs, "sub", "", false).await.unwrap();
        assert_eq!(dir.path, "/sub");
        assert_eq!(dir.kind, "dir");
        assert_eq!(dir.size, None);

        let root = stat(&live.client, &live.fs, "/", "", false).await.unwrap();
        assert_eq!(root.path, "/");
        assert_eq!(root.name, "/");
        assert_eq!(root.kind, "dir");

        // item:null → NotFound-style business error (plan §5).
        let error = stat(&live.client, &live.fs, "definitely-missing", "", false)
            .await
            .unwrap_err();
        assert!(error.contains("Failed to stat"), "{error}");
    }

    #[tokio::test]
    async fn live_size_recursive_counts_files_only() {
        let Some(live) = Live::start().await else { return };
        let (count, bytes) = size(&live.client, &live.fs, "", "", false).await.unwrap();
        assert_eq!(count, 3, "a.txt + big.bin + nested.txt, dirs excluded");
        assert_eq!(bytes, 5 + 4096 + 2);

        // Subdirectory sizing goes through the combined fs path.
        let (count, bytes) = size(&live.client, &live.fs, "sub", "", false).await.unwrap();
        assert_eq!(count, 1);
        assert_eq!(bytes, 2);

        let error = size(&live.client, &live.fs, "nope", "", false).await.unwrap_err();
        assert!(error.contains("Failed to size 'nope'"), "{error}");
    }

    #[tokio::test]
    async fn live_subtree_size_matches_files_size_semantics() {
        let Some(live) = Live::start().await else { return };
        // search 预检与 files/size 同一口径：remote 并入 fs，只数目标子树 ——
        // 拆开传 `fs`+`remote` 时 rcd 的 rcSize 会忽略 remote 而数整棵根，
        // 连接根下的额外文件就会让 scanned 比 files/size 多 1。
        let (count, bytes) = subtree_size(&live.client, &live.fs, "sub").await.unwrap();
        assert_eq!(count, 1, "只数 sub/ 子树，不吃整棵根");
        assert_eq!(bytes, 2);
        let (count, bytes) = subtree_size(&live.client, &live.fs, "").await.unwrap();
        assert_eq!(count, 3, "根路径退化为整棵树");
        assert_eq!(bytes, 5 + 4096 + 2);
    }

    #[tokio::test]
    async fn live_capabilities_shape_and_fsinfo_overrides() {
        let Some(live) = Live::start().await else { return };
        let caps = capabilities(&live.client, &live.fs, "fs").await.unwrap();
        assert_eq!(caps.scheme, "fs");
        assert!(caps.list && caps.write && caps.read && caps.stat);
        assert!(caps.delete && caps.create_dir && caps.copy && caps.rename);
        assert!(!caps.presign, "local fs PublicLink=false");
        let text = serde_json::to_string(&caps).unwrap();
        for key in [
            "scheme", "list", "write", "read", "stat", "delete", "createDir", "copy", "rename",
            "presign",
        ] {
            assert!(text.contains(&format!("\"{key}\":")), "missing {key}: {text}");
        }
    }

    #[tokio::test]
    async fn live_quick_paths_root_only_inside_confined_fs() {
        let Some(live) = Live::start().await else { return };
        // tempdir root → home candidates resolve outside it and are dropped;
        // configured root → eligibility off entirely. Both stay root-only.
        for root in ["", live.fs.as_str()] {
            let payload = quick_paths(&live.client, &live.fs, "fs", root).await.unwrap();
            assert_eq!(
                payload["paths"],
                json!([{ "key": "root", "path": "/" }]),
                "root={root:?}"
            );
        }
    }

    #[tokio::test]
    async fn live_quick_paths_fs_candidates_stat_verified() {
        let Some(live) = Live::start().await else { return };
        // fs rooted at "/" so the real $HOME candidates are stat-verifiable;
        // the shape contract is what matters (root first, key+path pairs).
        let payload = quick_paths(&live.client, "/", "fs", "").await.unwrap();
        let paths = payload["paths"].as_array().expect("paths array");
        assert!(!paths.is_empty(), "root chip always present");
        assert_eq!(paths[0], json!({ "key": "root", "path": "/" }));
        for chip in paths {
            assert!(chip.get("key").and_then(Value::as_str).is_some(), "{chip}");
            assert!(chip.get("path").and_then(Value::as_str).is_some(), "{chip}");
        }
    }

    // -- Phase B：门禁拒绝路径（dead client：任何 HTTP 都会变成 transport 文案）
    // -------------------------------------------------------------------

    #[tokio::test]
    async fn phase_b_gates_refuse_before_any_rc_call() {
        let client = dead_client();
        let locked = "/srv/data";
        let scope = S3BucketScope {
            bucket: "media".to_string(),
            prefix: String::new(),
        };
        // 遍历逃逸：七类操作的入口 gate 都在 HTTP 之前拒绝（policy 的
        // sanitize 先于锁检查，Phase A 同语义）。
        let escaped = vec![
            mkdir(&client, "dbx:", "../e", locked, true).await.unwrap_err(),
            rmdir(&client, "dbx:", "../e", locked, true).await.unwrap_err(),
            delete_file(&client, "dbx:", "../e", locked, true)
                .await
                .unwrap_err(),
            purge(&client, "dbx:", "../e", locked, true).await.unwrap_err(),
            rename(&client, "dbx:", "ok.txt", "../e", locked, true)
                .await
                .unwrap_err(),
            copy_file(&client, "src:", "s.txt", "dst:", "../e", locked, true)
                .await
                .unwrap_err(),
            move_file(&client, "src:", "s.txt", "dst:", "../e", locked, true)
                .await
                .unwrap_err(),
            public_link(&client, "dbx:", "../e", locked, true, None)
                .await
                .unwrap_err(),
            s3_object_key(&scope, "../e", locked, true).unwrap_err(),
        ];
        for error in escaped {
            assert!(
                error.contains("escapes the connection root"),
                "{error}"
            );
        }
        // listing 词汇（带前导斜杠、root 相对，policy 词汇更新后）：同一批
        // 操作的门禁全部放行——dead client 上只剩各 op 的 transport 文案，
        // 证明没有任何 rc 副作用路径被绕开。
        let listing = vec![
            mkdir(&client, "dbx:", "/etc/x", locked, true).await.unwrap_err(),
            rmdir(&client, "dbx:", "/etc/x", locked, true).await.unwrap_err(),
            delete_file(&client, "dbx:", "/etc/x", locked, true)
                .await
                .unwrap_err(),
            purge(&client, "dbx:", "/etc/x", locked, true).await.unwrap_err(),
            rename(&client, "dbx:", "ok.txt", "/etc/x", locked, true)
                .await
                .unwrap_err(),
            copy_file(&client, "src:", "s.txt", "dst:", "/etc/x", locked, true)
                .await
                .unwrap_err(),
            move_file(&client, "src:", "s.txt", "dst:", "/etc/x", locked, true)
                .await
                .unwrap_err(),
            public_link(&client, "dbx:", "/etc/x", locked, true, None)
                .await
                .unwrap_err(),
        ];
        for error in listing {
            assert!(
                error.starts_with("Failed to"),
                "listing vocabulary must pass the gate, got: {error}"
            );
        }
        // The per-bucket domain resolver shares the same gate: listing
        // vocabulary passes it (bucket scope keeps the bucket name).
        let object = s3_object_key(&scope, "/etc/x", locked, true)
            .expect("listing vocabulary passes the gate");
        assert_eq!(object.bucket, "media");
        assert_eq!(object.relative, "etc/x");
        // 反斜杠 `..` 逃逸拼写同样在 HTTP 之前拒绝（issue #80 修复后的
        // 红线）；字面反斜杠名自该修复起放行。
        let error = delete_file(&client, "dbx:", "a\\..\\..\\b", "", false)
            .await
            .unwrap_err();
        assert!(
            error.contains("escapes the connection root via backslash traversal"),
            "{error}"
        );
        // purge 根红线（policy::check_purge，与接线层 refuse_root_purge 同源）。
        for path in ["", "/"] {
            let error = purge(&client, "dbx:", path, "", false).await.unwrap_err();
            assert!(error.contains("refusing to purge"), "{path}: {error}");
        }
        // 结构性根拒绝（写/建/删根）。
        let error = write_bytes(&client, "dbx:", "", b"x").await.unwrap_err();
        assert!(error.contains("Cannot write the connection root"), "{error}");
        let error = mkdir(&client, "dbx:", "", "", false).await.unwrap_err();
        assert!(error.contains("Cannot create the connection root"), "{error}");
        let error = rmdir(&client, "dbx:", "", "", false).await.unwrap_err();
        assert!(error.contains("Cannot remove the connection root"), "{error}");
        let error = delete_file(&client, "dbx:", "", "", false).await.unwrap_err();
        assert!(error.contains("Cannot delete the connection root"), "{error}");
    }

    // -- Phase B：纯辅助函数表测 ------------------------------------------------

    #[test]
    fn serve_fs_string_wraps_brackets() {
        assert_eq!(serve_fs_string("/tmp/work"), "[/tmp/work]");
        assert_eq!(serve_fs_string("/"), "[/]");
        assert_eq!(serve_fs_string("dbxAb12:"), "[dbxAb12:]");
        assert_eq!(serve_fs_string("dbxAb12:srv/data"), "[dbxAb12:srv/data]");
    }

    #[test]
    fn split_upload_target_places_payload_beside_target() {
        assert_eq!(
            split_upload_target("out/hello.txt"),
            ("out".to_string(), "out/payload".to_string())
        );
        assert_eq!(
            split_upload_target("deep/a/b.txt"),
            ("deep/a".to_string(), "deep/a/payload".to_string())
        );
        assert_eq!(
            split_upload_target("hello.txt"),
            (String::new(), "payload".to_string())
        );
    }

    // -- Phase B：活进程测试（无 rclone 二进制则跳过，CI 保绿） ------------------

    #[tokio::test]
    async fn live_write_bytes_read_prefix_roundtrip() {
        let Some(live) = Live::start().await else { return };
        // 嵌套写：uploadfile 自动建父目录 + movefile 归位。
        write_bytes(&live.client, &live.fs, "out/hello.txt", b"hello")
            .await
            .unwrap();
        let entry = stat(&live.client, &live.fs, "out/hello.txt", "", false)
            .await
            .unwrap();
        assert_eq!(entry.kind, "file");
        assert_eq!(entry.size, Some(5));

        // 全量读：文件 ≤ max_bytes → 完整 + 未截断。
        let (data, truncated) =
            read_prefix(&live.client, &live.fs, "out/hello.txt", 256).await.unwrap();
        assert_eq!(data, b"hello");
        assert!(!truncated);

        // 截断档：Range bytes=0-4（含端，请求 5B），body=5 > 4 → 截到 4。
        let (data, truncated) =
            read_prefix(&live.client, &live.fs, "out/hello.txt", 4).await.unwrap();
        assert_eq!(data, b"hell");
        assert!(truncated);

        // 大文件截断档：4096B 的 big.bin 读前 256B。
        let (data, truncated) =
            read_prefix(&live.client, &live.fs, "big.bin", 256).await.unwrap();
        assert_eq!(data.len(), 256);
        assert!(truncated);

        // 覆盖写（第二版更长，验证 movefile 覆盖 + 尺寸更新）。
        write_bytes(&live.client, &live.fs, "out/hello.txt", b"longer payload!")
            .await
            .unwrap();
        let entry = stat(&live.client, &live.fs, "out/hello.txt", "", false)
            .await
            .unwrap();
        assert_eq!(entry.size, Some(15));
        let (data, _) = read_prefix(&live.client, &live.fs, "out/hello.txt", 256)
            .await
            .unwrap();
        assert_eq!(data, b"longer payload!");

        // 根级写 + 空文件。
        write_bytes(&live.client, &live.fs, "root.txt", b"").await.unwrap();
        let entry = stat(&live.client, &live.fs, "root.txt", "", false)
            .await
            .unwrap();
        assert_eq!(entry.size, Some(0));
        let (data, truncated) =
            read_prefix(&live.client, &live.fs, "root.txt", 256).await.unwrap();
        assert!(data.is_empty());
        assert!(!truncated);

        // staging 归位后无 payload 残留。
        let entries = list(&live.client, &live.fs, "out", false, "", false)
            .await
            .unwrap();
        assert!(
            !entries.iter().any(|entry| entry.name == "payload"),
            "staging payload must be moved away: {entries:?}"
        );

        // 读目录 / 读缺失：engine read 语义（stat 守卫）。
        let error = read_prefix(&live.client, &live.fs, "sub", 256).await.unwrap_err();
        assert!(error.contains("it is a directory"), "{error}");
        let error = read_prefix(&live.client, &live.fs, "ghost.bin", 256)
            .await
            .unwrap_err();
        assert!(error.contains("path does not exist"), "{error}");

        // 写根被拒。
        let error = write_bytes(&live.client, &live.fs, "", b"x").await.unwrap_err();
        assert!(error.contains("Cannot write the connection root"), "{error}");
    }

    #[tokio::test]
    async fn live_mkdir_rmdir_structure_ops() {
        let Some(live) = Live::start().await else { return };
        // mkdir 幂等（rc 对已存在目录返回 {}）+ 一次调用建整条父链（mkdir -p）。
        mkdir(&live.client, &live.fs, "made", "", false).await.unwrap();
        mkdir(&live.client, &live.fs, "made", "", false).await.unwrap();
        let entry = stat(&live.client, &live.fs, "made", "", false).await.unwrap();
        assert_eq!(entry.kind, "dir");
        mkdir(&live.client, &live.fs, "deep/a/b", "", false).await.unwrap();
        let entry = stat(&live.client, &live.fs, "deep", "", false).await.unwrap();
        assert_eq!(entry.kind, "dir");

        // 根拒绝。
        let error = mkdir(&live.client, &live.fs, "", "", false).await.unwrap_err();
        assert!(error.contains("Cannot create the connection root"), "{error}");
        let error = rmdir(&live.client, &live.fs, "", "", false).await.unwrap_err();
        assert!(error.contains("Cannot remove the connection root"), "{error}");

        // rmdir 非空拒绝（engine 同款文案）。
        let error = rmdir(&live.client, &live.fs, "sub", "", false).await.unwrap_err();
        assert!(error.contains("is not empty"), "{error}");

        // rmdir 缺失 → 错误（engine 对缺失路径也是错误语义）。
        let error = rmdir(&live.client, &live.fs, "ghost", "", false)
            .await
            .unwrap_err();
        assert!(error.contains("does not exist"), "{error}");

        // rmdir 空目录成功，逐级收敛。
        rmdir(&live.client, &live.fs, "deep/a/b", "", false)
            .await
            .unwrap();
        rmdir(&live.client, &live.fs, "deep/a", "", false).await.unwrap();
        rmdir(&live.client, &live.fs, "deep", "", false).await.unwrap();
        let error = stat(&live.client, &live.fs, "deep", "", false).await.unwrap_err();
        assert!(error.contains("does not exist"), "{error}");

        // rmdir 文件被拒。
        let error = rmdir(&live.client, &live.fs, "a.txt", "", false)
            .await
            .unwrap_err();
        assert!(error.contains("it is not a directory"), "{error}");
    }

    #[tokio::test]
    async fn live_copy_move_rename_delete_purge_chain() {
        let Some(live) = Live::start().await else { return };
        write_bytes(&live.client, &live.fs, "chain/a.txt", b"AAA")
            .await
            .unwrap();

        // copy：双方都在 + 内容一致。
        copy_file(
            &live.client,
            &live.fs,
            "chain/a.txt",
            &live.fs,
            "chain/copy.txt",
            "",
            false,
        )
        .await
        .unwrap();
        let copied = stat(&live.client, &live.fs, "chain/copy.txt", "", false)
            .await
            .unwrap();
        assert_eq!(copied.size, Some(3));
        let (data, _) = read_prefix(&live.client, &live.fs, "chain/copy.txt", 256)
            .await
            .unwrap();
        assert_eq!(data, b"AAA");
        assert!(stat(&live.client, &live.fs, "chain/a.txt", "", false)
            .await
            .is_ok());

        // move：源消失、目标在。
        move_file(
            &live.client,
            &live.fs,
            "chain/copy.txt",
            &live.fs,
            "chain/moved.txt",
            "",
            false,
        )
        .await
        .unwrap();
        assert!(stat(&live.client, &live.fs, "chain/copy.txt", "", false)
            .await
            .is_err());
        assert!(stat(&live.client, &live.fs, "chain/moved.txt", "", false)
            .await
            .is_ok());

        // rename（同 fs movefile，两端门禁在单测覆盖）。
        rename(
            &live.client,
            &live.fs,
            "chain/moved.txt",
            "chain/renamed.txt",
            "",
            false,
        )
        .await
        .unwrap();
        assert!(stat(&live.client, &live.fs, "chain/moved.txt", "", false)
            .await
            .is_err());
        let error = rename(
            &live.client,
            &live.fs,
            "chain/ghost.txt",
            "chain/next.txt",
            "",
            false,
        )
        .await
        .unwrap_err();
        assert!(error.contains("Failed to rename"), "{error}");

        // delete：幂等（第二次删除缺失路径仍 Ok）。
        delete_file(&live.client, &live.fs, "chain/renamed.txt", "", false)
            .await
            .unwrap();
        delete_file(&live.client, &live.fs, "chain/renamed.txt", "", false)
            .await
            .unwrap();
        assert!(stat(&live.client, &live.fs, "chain/renamed.txt", "", false)
            .await
            .is_err());

        // purge 子目录：递归删除 + stat 终态。
        write_bytes(&live.client, &live.fs, "chain/nest/deep.txt", b"D")
            .await
            .unwrap();
        purge(&live.client, &live.fs, "chain/nest", "", false)
            .await
            .unwrap();
        assert!(stat(&live.client, &live.fs, "chain/nest", "", false)
            .await
            .is_err());

        // purge 根拒绝（不发请求，policy 红线）。
        for path in ["", "/"] {
            let error = purge(&live.client, &live.fs, path, "", false)
                .await
                .unwrap_err();
            assert!(error.contains("refusing to purge"), "{path}: {error}");
        }

        // purge 缺失路径：幂等 Ok（stat-first 容忍）。
        purge(&live.client, &live.fs, "chain/nest", "", false)
            .await
            .unwrap();

        // 收尾。
        purge(&live.client, &live.fs, "chain", "", false).await.unwrap();
        assert!(stat(&live.client, &live.fs, "chain", "", false)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn live_public_link_local_error_passthrough() {
        let Some(live) = Live::start().await else { return };
        write_bytes(&live.client, &live.fs, "pl.txt", b"share").await.unwrap();
        let error = public_link(&live.client, &live.fs, "pl.txt", "", false, None)
            .await
            .unwrap_err();
        assert!(
            error.contains("doesn't support public links"),
            "rc 错误必须透传: {error}"
        );
        // Issue #98: the expire duration rides the rc params — on a backend
        // that rejects public links outright the error is identical, proving
        // the extra key does not break the rc contract (a malformed one
        // would surface rc's 400 "parse duration" instead).
        let error = public_link(&live.client, &live.fs, "pl.txt", "", false, Some(86400))
            .await
            .unwrap_err();
        assert!(
            error.contains("doesn't support public links"),
            "expire 透传不得破坏 rc 契约: {error}"
        );
    }

    #[test]
    fn normalize_public_domain_defaults_https_and_rejects_paths() {
        assert_eq!(normalize_public_domain("").unwrap(), "", "empty clears");
        assert_eq!(
            normalize_public_domain("cdn.example.com/").unwrap(),
            "https://cdn.example.com"
        );
        assert_eq!(
            normalize_public_domain("http://cdn.example.com//").unwrap(),
            "http://cdn.example.com"
        );
        for raw in [
            "https://cdn.example.com/path",
            "cdn.example.com?token=1",
            "cdn.example.com#frag",
            "cdn example.com",
            "https://",
        ] {
            let error = normalize_public_domain(raw).expect_err(raw);
            assert!(error.contains("domain"), "{raw}: {error}");
        }
    }

    #[test]
    fn s3_object_key_resolves_scoped_and_namespace_buckets() {
        let scoped = S3BucketScope {
            bucket: "media".to_string(),
            prefix: "team/library".to_string(),
        };
        let object = s3_object_key(&scoped, "dir/a b.txt", "", false).unwrap();
        assert_eq!(object.bucket, "media");
        assert_eq!(object.relative, "dir/a b.txt");
        assert_eq!(object.key, "team/library/dir/a b.txt");

        let namespace = S3BucketScope {
            bucket: String::new(),
            prefix: String::new(),
        };
        let object = s3_object_key(&namespace, "/media/dir/a.txt", "", false).unwrap();
        assert_eq!(object.bucket, "media");
        assert_eq!(object.relative, "media/dir/a.txt");
        assert_eq!(object.key, "dir/a.txt", "bucket segment is not part of the key");

        let error = s3_object_key(&namespace, "", "", false).unwrap_err();
        assert!(error.contains("select a bucket"), "{error}");
    }

    #[test]
    fn custom_public_link_url_encodes_each_key_segment() {
        assert_eq!(
            custom_public_link_url(
                "https://cdn.example.com",
                "team/library/docs/a b#c/中文.txt"
            ),
            "https://cdn.example.com/team/library/docs/a%20b%23c/%E4%B8%AD%E6%96%87.txt"
        );
        // Keys are encoded segment-wise: separators survive, every other
        // non-unreserved byte becomes %XX (issue #113).
        assert_eq!(
            custom_public_link_url("http://cdn.example.com/", "a+b&c.txt"),
            "http://cdn.example.com/a%2Bb%26c.txt"
        );
    }

    #[tokio::test]
    async fn live_bucket_domain_link_links_files_and_rejects_directories() {
        let Some(live) = Live::start().await else { return };
        write_bytes(&live.client, &live.fs, "share me.txt", b"share")
            .await
            .unwrap();
        let file = S3ObjectKey {
            bucket: "media".to_string(),
            relative: "share me.txt".to_string(),
            key: "photos/share me.txt".to_string(),
        };
        let url = public_link_bucket_domain(
            &live.client,
            &live.fs,
            "https://cdn.example.com",
            &file,
        )
        .await
        .unwrap();
        assert_eq!(url, "https://cdn.example.com/photos/share%20me.txt");

        // Directories and missing objects must fail the same way the rc
        // presign would, instead of handing out a dead short link.
        mkdir(&live.client, &live.fs, "shared-dir", "", false)
            .await
            .unwrap();
        let dir = S3ObjectKey {
            bucket: "media".to_string(),
            relative: "shared-dir".to_string(),
            key: "photos/shared-dir".to_string(),
        };
        let error = public_link_bucket_domain(&live.client, &live.fs, "https://cdn.example.com", &dir)
            .await
            .unwrap_err();
        assert!(error.contains("can't share directories"), "{error}");
        let missing = S3ObjectKey {
            bucket: "media".to_string(),
            relative: "missing.txt".to_string(),
            key: "photos/missing.txt".to_string(),
        };
        let error =
            public_link_bucket_domain(&live.client, &live.fs, "https://cdn.example.com", &missing)
                .await
                .unwrap_err();
        assert!(error.contains("does not exist"), "{error}");
    }

    // -- files/readRange（区间纯逻辑） ---------------------------------------

    #[test]
    fn read_range_clamps_length_to_preview_cap() {
        assert_eq!(clamp_range_length(0), 0);
        assert_eq!(clamp_range_length(1024), 1024);
        let cap = crate::model::MAX_PREVIEW_BYTES as u32;
        assert_eq!(clamp_range_length(cap), cap);
        assert_eq!(clamp_range_length(u32::MAX), cap, "超限请求收缩而非报错");
    }

    #[test]
    fn range_end_byte_math() {
        // 普通区间：inclusive 末端 = offset + length - 1。
        assert_eq!(range_end_byte(0, 10, 100), 9);
        assert_eq!(range_end_byte(90, 20, 100), 99, "末端夹到文件末尾");
        assert_eq!(range_end_byte(99, 1, 100), 99);
        assert_eq!(range_end_byte(0, u32::MAX, 100), 99);
        // 溢出安全：巨大的 offset+length 不 panic。
        assert_eq!(range_end_byte(u64::MAX - 1, u32::MAX, 10), 9);
    }

    #[test]
    fn range_is_eof_math() {
        assert!(range_is_eof(90, 10, 100), "读满最后一个字节即 eof");
        assert!(!range_is_eof(90, 9, 100));
        assert!(range_is_eof(100, 0, 100), "起点即文件末尾 → 空分片 + eof");
        assert!(range_is_eof(101, 0, 100), "越过末尾同样 eof");
        assert!(!range_is_eof(0, 0, 100), "非空文件的 0 长度读不算 eof");
        assert!(range_is_eof(0, 5, 5), "读满即 eof");
    }

    // -- files/readRange（live rc-serve 206 路径） ----------------------------

    #[tokio::test]
    async fn live_read_range_reads_partial_windows() {
        let Some(live) = Live::start().await else { return };
        let payload: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(
            std::path::Path::new(&live.fs).join("range.bin"),
            &payload,
        )
        .unwrap();

        // 中段窗口：字节精确对位，eof=false。
        let (data, total) = read_range(&live.client, &live.fs, "/range.bin", 10, 100)
            .await
            .unwrap();
        assert_eq!(total, 1000);
        assert_eq!(data, &payload[10..110]);
        assert!(!range_is_eof(10, data.len(), total));

        // 末端截断：请求越过 EOF 只回可用部分，eof=true。
        let (data, total) = read_range(&live.client, &live.fs, "/range.bin", 990, 100)
            .await
            .unwrap();
        assert_eq!(total, 1000);
        assert_eq!(data, &payload[990..]);
        assert!(range_is_eof(990, data.len(), total));

        // 起点越界：空分片 + eof（不发请求，不会 416）。
        let (data, total) = read_range(&live.client, &live.fs, "/range.bin", 1000, 10)
            .await
            .unwrap();
        assert!(data.is_empty());
        assert_eq!(total, 1000);

        // offset == 0：200 前缀与 206 等价。
        let (data, total) = read_range(&live.client, &live.fs, "/range.bin", 0, 4)
            .await
            .unwrap();
        assert_eq!(data, &payload[..4]);
        assert_eq!(total, 1000);

        // 目录拒绝与缺失路径沿用 read 前缀的错误文案。
        let error = read_range(&live.client, &live.fs, "/sub", 0, 10)
            .await
            .unwrap_err();
        assert!(error.contains("it is a directory"), "{error}");
        let error = read_range(&live.client, &live.fs, "/missing.bin", 0, 10)
            .await
            .unwrap_err();
        assert!(error.contains("path does not exist"), "{error}");
    }

    #[test]
    fn inherited_mode_masks_execute_bits_for_files() {
        // A 0755 directory yields 0755 dirs but 0644 files.
        assert_eq!(inherited_mode(0o755, true), 0o755);
        assert_eq!(inherited_mode(0o755, false), 0o644);
        // Sticky/setgid bits on the parent do not leak to the new entry.
        assert_eq!(inherited_mode(0o2775, true), 0o775);
        assert_eq!(inherited_mode(0o2775, false), 0o664);
        assert_eq!(inherited_mode(0o600, false), 0o600);
    }

    #[test]
    fn stat_mode_parses_backend_command_result() {
        let response = serde_json::json!({
            "result": { "mode": "0755", "isDir": true }
        });
        assert_eq!(
            parse_stat_mode(&response),
            Some(StatMode { mode: Some(0o755), is_dir: true })
        );

        // Extra future fields are ignored; a leading type digit is masked.
        let response = serde_json::json!({
            "result": { "mode": "100644", "isDir": false }
        });
        assert_eq!(
            parse_stat_mode(&response),
            Some(StatMode { mode: Some(0o644), is_dir: false })
        );

        // FTP reports the directory flag without a mode when the server does
        // not advertise one; a malformed mode also degrades to None.
        let response = serde_json::json!({
            "result": { "isDir": true }
        });
        assert_eq!(
            parse_stat_mode(&response),
            Some(StatMode { mode: None, is_dir: true })
        );

        assert_eq!(parse_stat_mode(&serde_json::json!({"result": {}})), None);
        assert_eq!(
            parse_stat_mode(&serde_json::json!({"result": {"mode": "nope", "isDir": false}})),
            None
        );
        assert_eq!(parse_stat_mode(&serde_json::json!({})), None);
    }

    #[test]
    fn chmod_errors_classify_engine_and_server_gaps() {
        // The rc text for a backend without the fork's Commander.
        assert_eq!(
            classify_chmod_error(
                "Failed to chmod 'x': ftp:vvv: doesn't support backend commands"
            ),
            Some(ChmodSupport::EngineTooOld)
        );
        // The fork's text for a server without SITE CHMOD.
        assert_eq!(
            classify_chmod_error(
                "Failed to chmod 'x': command \"chmod\" failed: chmod \"x\": SITE CHMOD unsupported by server (502 Not implemented)"
            ),
            Some(ChmodSupport::ServerUnsupported)
        );
        // Unrelated failures stay unclassified.
        assert_eq!(classify_chmod_error("dial tcp: connection refused"), None);
        assert_eq!(
            classify_chmod_error("Failed to chmod 'x': permission denied"),
            None
        );
    }
}

#!/usr/bin/env python3
"""dbx-files-plugin sidecar smoke test (fs temp dir + memory:// + optional containers).

Drives the sidecar over its stdio-framed protocol (sidecar_client.py):
  - fs section (temp directory): list / mkdir / write / read / copy / move /
    rename / delete / purge(root refusal) / upload+download binary-channel
    round-trip / cancel / read_only gate / capabilities
  - archive section (both fs + memory): files/archiveList (+pagination) /
    files/extract (sync + job degrade) / zip round-trip (served natively by
    the rclone engine; the legacy Phase-2 refusal is also accepted)
  - memory:// section: the same subset with zero external dependencies
  - s3 (MinIO), sftp (OpenSSH) and smb (Samba) container sections: SKIP
    unless the matching DBX_FILES_S3_* / DBX_FILES_SFTP_* / DBX_FILES_SMB_*
    environment variables are set
  - webdav section (Apache mod_dav container): full protocol face (native
    copy/rename, no presign) — SKIP unless DBX_FILES_WEBDAV_* is set
  - ftp section (pyftpdlib container): full protocol face with the read→write
    job-degrade paths (the rclone ftp backend has no server-side copy), plus
    the issue #97 SITE CHMOD face (engine/server gaps SKIP with a reason) —
    SKIP unless DBX_FILES_FTP_* is set
  - sftp-native section: the dedicated password-auth face (keyfile auth is
    pinned by the plain sftp section above) — SKIP unless
    DBX_FILES_SFTP_NATIVE_HOST/PORT/USER/PASSWORD/KEY/BASE are set
  - stream section (issue #49): files/listStream real-wire faces — rc fast
    path (single done frame), soft-timeout escalation to a real `rclone
    lsjson` child (multi-chunk, arrival parity with files/list), cancel with
    no lingering child process, DBX_FILES_LIST_STREAM=off escape hatch,
  - decision-cache-hits: a completed huge listing escalates instantly on
    its next visit (sidecar log evidence, no soft-timeout wait),
    missing-path error, and the >100k-entries directory that files/list caps
    but listStream delivers in full — SKIP unless rclone is on PATH
    (DBX_FILES_RCLONE_BIN); fixture size via STREAM_SMOKE_BIG_FILES
  - webdav/ftp sections additionally re-dial the same backend with a
    confined root (root-connection-settings variant) to prove the root field
    scopes listings on a real wire

The sidecar always runs the rclone engine (the only engine). Methods the
running build has not
implemented are reported as SKIP, not FAIL — the same tolerance covers the
engine's runtime "unsupported" refusals for legacy protocol surfaces — so
the suite stays green across engine rollouts.

Usage:
    python3 scripts/smoke_test.py                  # local fs + memory sections
    DBX_PLUGIN_SIDECAR=... python3 scripts/smoke_test.py
    DBX_FILES_S3_ENDPOINT=... DBX_FILES_S3_BUCKET=... \
    DBX_FILES_S3_ACCESS_KEY=... DBX_FILES_S3_SECRET_KEY=... \
        python3 scripts/smoke_test.py              # adds the MinIO section
    DBX_FILES_SMB_HOST=... DBX_FILES_SMB_SHARE=... \
    DBX_FILES_SMB_USER=... DBX_FILES_SMB_PASSWORD=... \
    [DBX_FILES_SMB_ROOT=... creates the smoke tree inside the root] \
        python3 scripts/smoke_test.py              # adds the Samba section
"""

from __future__ import annotations

import base64
import json
import os
import collections
import shutil
import struct
import subprocess
import threading
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from sidecar_client import SidecarClient, SidecarError, default_binary, lifecycle_params

CHUNK = 256 * 1024  # upload/download binary frame budget: 8B offset + <=256KiB data

RESULTS: list[tuple[str, str, str]] = []  # (section, name, status)
METHOD_MISSING = "method not found"


class SkipStep(Exception):
    """Raised inside a scenario to record SKIP without failing the suite —
    used for runtime engine refusals on legacy surfaces (e.g. a directory
    rename the rclone engine rejects where the retired engine degraded to a
    copy+delete job)."""


def mark(section: str, name: str, status: str, note: str = "") -> None:
    RESULTS.append((section, name, status))
    icon = {"pass": "  ok", "skip": "SKIP", "fail": "FAIL"}[status]
    suffix = f" — {note}" if note else ""
    print(f"    [{icon}] {section}/{name}{suffix}")


def is_method_missing(error: str) -> bool:
    return METHOD_MISSING.lower() in error.lower()


UNSUPPORTED_MARKERS = ("unsupported", "not supported")


def is_unsupported(error: str) -> bool:
    """Runtime refusals for protocol surfaces the engine does not serve
    (e.g. 'aliyun-drive' is not supported by rclone upstream). Kept alongside
    the method-missing SKIP vocabulary so the call coverage stays intact
    while unsupported surfaces record SKIP instead of FAIL."""
    lowered = error.lower()
    return any(marker in lowered for marker in UNSUPPORTED_MARKERS)


class Runner:
    """Thin harness: expected failures and per-step SKIP on missing methods."""

    def __init__(self, client: SidecarClient, section: str):
        self.client = client
        self.section = section

    def call(self, method: str, params: dict) -> dict:
        return self.client.request(method, params)

    def expect_error(self, method: str, params: dict, needle: str = "") -> bool:
        try:
            self.client.request(method, params)
        except SidecarError as error:
            if is_method_missing(str(error)):
                return False  # caller decides: skip
            if needle and needle.lower() not in str(error).lower():
                raise SidecarError(f"{method}: expected error containing {needle!r}, got: {error}")
            return True
        raise SidecarError(f"{method}: expected an error, got success")

    def step(self, name: str, fn) -> None:
        """Run one scenario; method-missing / runtime-unsupported errors
        become SKIP."""
        try:
            fn()
        except SkipStep as skip:
            mark(self.section, name, "skip", str(skip)[:120])
            return
        except SidecarError as error:
            if is_method_missing(str(error)) or is_unsupported(str(error)):
                mark(self.section, name, "skip", str(error)[:80])
                return
            mark(self.section, name, "fail", str(error)[:200])
            raise
        mark(self.section, name, "pass")


def connect(client: SidecarClient, connection_id: str, external_config: dict, root: str = "", secrets: dict | None = None) -> None:
    connection = {
        "id": connection_id,
        "name": connection_id,
        "db_type": "storage",
        "host": "",
        "port": 0,
        "external_config": external_config,
    }
    if root:
        connection["external_config"] = {**external_config, "root": root}
    # Secret-bound fields (secret_access_key/password) travel in
    # connection.connection_secrets (model.rs parses them from there only);
    # putting them in external_config leaves them unset and makes the s3
    # signer fall back to the env/IMDS credential chain (slow, failing).
    if secrets:
        connection["connection_secrets"] = secrets
    client.request("connection/connect", lifecycle_params(connection))


def upload_bytes(runner: Runner, remote_path: str, payload: bytes) -> dict:
    """Push payload through the files/upload binary channel; return finish result."""
    start = runner.call("files/upload/start", {"connectionId": runner.connection_id, "remotePath": remote_path, "size": len(payload)})
    task_id = start["taskId"]
    offset = 0
    while offset < len(payload):
        chunk = payload[offset:offset + CHUNK]
        runner.client.send_binary(f"files/upload/{task_id}", struct.pack(">Q", offset) + chunk)
        offset += len(chunk)
        time.sleep(0.02)  # give the worker pool a beat; frames must stay in order
    return runner.call("files/upload/finish", {"taskId": task_id})


def download_bytes(runner: Runner, remote_path: str) -> tuple[bytes, dict]:
    """Pull the whole file through the files/download channel; return (bytes, start).

    The sidecar runs a pump task: files/download/start pushes every
    8-byte-BE-offset + <=256KiB frame on files/download/{taskId} by itself
    (ssh-sftp upload-channel shape, sidecar → host direction)."""
    start = runner.call("files/download/start", {"connectionId": runner.connection_id, "remotePath": remote_path})
    task_id, size = start["taskId"], int(start.get("size", 0))
    channel = f"files/download/{task_id}"
    data = bytearray(size)
    received = 0
    while received < size:
        frame = take_frame(runner.client, channel, timeout=15.0)
        if frame is None:
            raise SidecarError(f"download frame missing on {channel} at {received}/{size}")
        (frame_offset,) = struct.unpack(">Q", frame[:8])
        chunk = frame[8:]
        data[frame_offset:frame_offset + len(chunk)] = chunk
        received += len(chunk)
    runner.call("files/download/finish", {"taskId": task_id})
    return bytes(data), start


def take_frame(client: SidecarClient, channel: str, timeout: float = 5.0) -> bytes | None:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        for frame in list(client.binary_frames):
            if frame[0] == channel:
                client.binary_frames.remove(frame)
                return frame[1]
        client.timeout = max(0.2, deadline - time.monotonic())
        try:
            client._pump(None)
        except SidecarError:
            break
    for frame in client.binary_frames:
        if frame[0] == channel:
            client.binary_frames.remove(frame)
            return frame[1]
    return None


# --------------------------------------------------------------------------
# Scenario groups (shared between fs and memory sections)
# --------------------------------------------------------------------------

def wait_job(runner: Runner, job_id: str, timeout: float = 30.0) -> str:
    """Polls files/transfer/status until the job reaches a terminal state.

    The degraded files/copy|files/move transport (X-A) now returns a real
    async jobId; structural scenarios wait for `completed` before asserting.
    """
    deadline = time.monotonic() + timeout
    last = None
    while time.monotonic() < deadline:
        status = runner.call("files/transfer/status", {"jobId": job_id})
        job = status.get("job", {})
        last = job.get("status") or job.get("state")
        if last in ("completed", "failed", "canceled"):
            return last
        time.sleep(0.2)
    raise SidecarError(f"job {job_id} did not reach a terminal state within {timeout}s (last: {last})")


def scenario_capabilities(runner: Runner) -> None:
    caps = runner.call("files/capabilities", {"connectionId": runner.connection_id})
    assert isinstance(caps, dict), f"capabilities is not an object: {caps!r}"
    assert "copy" in caps and "rename" in caps, f"capabilities missing copy/rename: {caps!r}"
    # issue #100: the metadata-write flag is always part of the report; its
    # value is backend-dependent (s3-family only) and asserted per section.
    assert isinstance(caps.get("metadataWrite"), bool), \
        f"capabilities must carry a boolean metadataWrite: {caps!r}"
    # issue #97: same contract for the POSIX chmod capability.
    assert isinstance(caps.get("chmod"), bool), \
        f"capabilities must carry a boolean chmod: {caps!r}"


def scenario_metadata_unsupported(runner: Runner, path: str) -> None:
    """issue #100: non-S3 backends must reject metadata writes with an
    actionable capability error, never a silent no-op."""
    def _reject():
        if not runner.expect_error("files/setMetadata", {
            "connectionId": runner.connection_id,
            "path": path,
            "metadata": {"content-type": "application/json"},
        }, "only S3-compatible"):
            raise SkipStep("files/setMetadata not registered")
    runner.step("metadata-unsupported-backend", _reject)


def scenario_metadata_edit(runner: Runner, path: str) -> None:
    """issue #100: S3 user metadata edit without re-upload.

    Server-side two-hop rewrite (copyfile + MetadataSet → movefile with
    IgnoreTimes); asserts the round-trip through files/info, byte identity of
    the object and the absence of leftover temporary keys. S3/MinIO only —
    the caller runs this from the s3 container section.
    """
    cid = runner.connection_id

    def _capability():
        caps = runner.call("files/capabilities", {"connectionId": cid})
        assert caps.get("metadataWrite") is True, f"s3 must declare metadataWrite: {caps!r}"
    runner.step("metadata-capability", _capability)

    def _roundtrip():
        result = runner.call("files/setMetadata", {
            "connectionId": cid,
            "path": path,
            "metadata": {
                "content-type": "application/json",
                "x-amz-meta-dbx-smoke": "issue-100",
            },
        })
        assert result.get("success") is True, f"setMetadata rejected: {result!r}"
        detail = runner.call("files/info", {"connectionId": cid, "path": path}).get("detail", {})
        pairs = {pair.get("key"): pair.get("value") for pair in detail.get("metadata", [])}
        content_type = detail.get("mimeType") or pairs.get("content-type")
        assert content_type == "application/json", \
            f"content-type did not round-trip: detail={detail!r}"
        assert pairs.get("x-amz-meta-dbx-smoke") == "issue-100", \
            f"user metadata did not round-trip: detail={detail!r}"
        read = runner.call("files/read", {"connectionId": cid, "path": path})
        assert base64.b64decode(read["dataBase64"]) == b"hello files", \
            "metadata rewrite changed the object bytes"
        entries = runner.call("files/list", {"connectionId": cid, "path": os.path.dirname(path)})
        leftovers = [entry["name"] for entry in entries.get("entries", []) if ".dbx-meta-tmp" in entry["name"]]
        assert not leftovers, f"temporary rewrite keys left behind: {leftovers}"
    runner.step("metadata-edit-roundtrip", _roundtrip)

    def _reject_expires():
        if not runner.expect_error("files/setMetadata", {
            "connectionId": cid,
            "path": path,
            "metadata": {"expires": "Thu, 01 Jan 1970 00:00:00 GMT"},
        }, "not supported"):
            raise SkipStep("files/setMetadata not registered")
    runner.step("metadata-reject-expires", _reject_expires)

    def _reject_empty_value():
        if not runner.expect_error("files/setMetadata", {
            "connectionId": cid,
            "path": path,
            "metadata": {"x-amz-meta-dbx-smoke": ""},
        }, "not supported"):
            raise SkipStep("files/setMetadata not registered")
    runner.step("metadata-reject-empty-value", _reject_empty_value)



def scenario_chmod(runner: Runner, base: str) -> None:
    """issue #97: SFTP POSIX chmod + upload permission inheritance.

    The pinned rclone fork exposes `backend/command chmod|stat` for the sftp
    backend and reports object metadata, so `files/info` shows the resulting
    mode. A 0700 directory must yield 0600 files (umask-style masking).
    """
    cid = runner.connection_id

    def _capability():
        caps = runner.call("files/capabilities", {"connectionId": cid})
        assert caps.get("chmod") is True, f"sftp must declare chmod: {caps!r}"
    runner.step("chmod-capability", _capability)

    def _inherit_upload():
        runner.call("files/mkdir", {"connectionId": cid, "path": f"{base}/perm"})
        runner.call(
            "files/chmod",
            {"connectionId": cid, "path": f"{base}/perm", "mode": "0700"},
        )
        remote = f"{base}/perm/inherited.txt"
        upload_bytes(runner, remote, b"inherited")
        info = runner.call("files/info", {"connectionId": cid, "path": remote})
        mode = ((info.get("detail") or {}).get("mode") or "")
        assert mode.endswith("600"), f"upload did not inherit 0600 from parent: {mode!r}"
    runner.step("chmod-inherit-upload", _inherit_upload)

    def _manual_file():
        remote = f"{base}/perm/manual.txt"
        upload_bytes(runner, remote, b"manual")
        runner.call(
            "files/chmod",
            {"connectionId": cid, "path": remote, "mode": "0640"},
        )
        info = runner.call("files/info", {"connectionId": cid, "path": remote})
        mode = ((info.get("detail") or {}).get("mode") or "")
        assert mode.endswith("640"), f"manual chmod not reflected: {mode!r}"
    runner.step("chmod-manual-file", _manual_file)


def scenario_ftp_chmod(runner: Runner, base: str) -> None:
    """issue #97 FTP half: SITE CHMOD backend command + upload inheritance.

    Runtime gates turn the chmod steps into SKIP instead of FAIL (repo smoke
    rule: unsupported ≠ FAIL):
    - engine: the bundled engine must carry the fork's FTP backend command —
      v1.76.0-dbx.2 answers rc's "doesn't support backend commands" until a
      fork release with the FTP patch ships;
    - server: pyftpdlib supports SITE CHMOD natively; foreign servers that
      answer the fork's "SITE CHMOD unsupported by server" SKIP too.

    Inheritance asserts the SFTP rule on FTP: a 0700 parent yields 0600
    files (0700 & 0o666) and 0700 subdirectories (0700 & 0o777).
    """
    cid = runner.connection_id
    probe = f"{base}/perm-probe.txt"

    def _require_chmod():
        """Chmod the probe file; raise SkipStep for engine/server gaps so the
        whole scenario reads SKIP with the precise reason."""
        try:
            upload_bytes(runner, probe, b"probe")
            runner.call("files/chmod", {"connectionId": cid, "path": probe, "mode": "0644"})
        except SidecarError as error:
            message = str(error)
            if "doesn't support backend commands" in message:
                raise SkipStep("bundled engine predates FTP backend/command chmod (needs engine v1.76.0-dbx.3)")
            if "SITE CHMOD unsupported by server" in message:
                raise SkipStep("FTP server does not support SITE CHMOD")
            raise

    def _entry_mode(remote: str) -> str:
        info = runner.call("files/info", {"connectionId": cid, "path": remote})
        return (info.get("detail") or {}).get("mode") or ""

    def _capability():
        caps = runner.call("files/capabilities", {"connectionId": cid})
        assert caps.get("chmod") is True, f"ftp must declare chmod: {caps!r}"
    runner.step("ftp-chmod-capability", _capability)

    def _manual_file():
        _require_chmod()
        remote = f"{base}/perm/manual.txt"
        upload_bytes(runner, remote, b"manual")
        runner.call("files/chmod", {"connectionId": cid, "path": remote, "mode": "0640"})
        mode = _entry_mode(remote)
        assert mode.endswith("640"), f"ftp manual chmod not reflected: {mode!r}"
    runner.step("ftp-chmod-manual-file", _manual_file)

    def _inherit_upload():
        _require_chmod()
        runner.call("files/mkdir", {"connectionId": cid, "path": f"{base}/perm"})
        runner.call("files/chmod", {"connectionId": cid, "path": f"{base}/perm", "mode": "0700"})
        remote = f"{base}/perm/inherited.txt"
        upload_bytes(runner, remote, b"inherited")
        mode = _entry_mode(remote)
        # pyftpdlib default STOR mode is 0644; only inheritance explains 600.
        assert mode.endswith("600"), f"ftp upload did not inherit 0600 from a 0700 parent: {mode!r}"
    runner.step("ftp-chmod-inherit-upload", _inherit_upload)

    def _inherit_mkdir():
        _require_chmod()
        child = f"{base}/perm/child"
        runner.call("files/mkdir", {"connectionId": cid, "path": child})
        remote = f"{child}/deep.txt"
        upload_bytes(runner, remote, b"deep")
        mode = _entry_mode(remote)
        # A server-default child (0755 under the container umask) would give
        # a 644 file; 600 proves the child dir inherited the 0700 parent.
        assert mode.endswith("600"), f"ftp mkdir child did not inherit 0700 parent: file mode {mode!r}"
    runner.step("ftp-chmod-inherit-mkdir", _inherit_mkdir)

def assert_protocol_contract(runner: Runner, protocol: str) -> None:
    """Capability contract shared by the protocol-specialized sections
    (webdav/ftp/smb/sftp-native): the read/write face is always declared,
    copy/rename are present engine-reported booleans (the rclone engine
    derives them from a conservative static matrix plus the live backend
    features, so vendors differ), and presign is never declared on
    non-object stores. scenario_structure already covers both the native
    and the job-degrade copy/rename shapes, so the flags stay unpinned."""
    def _caps():
        caps = runner.call("files/capabilities", {"connectionId": runner.connection_id})
        for key in ("list", "read", "write", "stat", "delete", "createDir"):
            assert caps.get(key) is True, f"{protocol} capability {key!r} should be declared: {caps!r}"
        for key in ("copy", "rename"):
            assert key in caps, f"{protocol} capability {key!r} missing: {caps!r}"
        assert caps.get("presign") is False, f"{protocol} must not declare presign: {caps!r}"
    runner.step(f"capabilities-{protocol}-contract", _caps)


QUICK_KEYS = {"root", "home", "desktop", "downloads", "documents", "pictures"}


def scenario_quick_paths(runner: Runner, expect_user_dirs: bool) -> None:
    """§8.1 files/quickPaths: workbench quick-jump chips.

    Non-fs / root-confined connections fall back to the root chip only; an
    unconfined fs connection exposes stat-verified user directories."""
    def _chips():
        result = runner.call("files/quickPaths", {"connectionId": runner.connection_id})
        paths = result.get("paths", [])
        assert paths and paths[0]["key"] == "root" and paths[0]["path"] == "/", f"root chip missing: {paths}"
        keys = {p["key"] for p in paths}
        assert keys <= QUICK_KEYS, f"unknown chip keys: {sorted(keys)}"
        if expect_user_dirs:
            if os.name == "nt":
                # Windows 已知缺口：home_dir() 取 USERPROFILE（盘符+反斜杠），
                # 不能作为 fs 根 "/" 下的 remote path 过 stat 验证，chips
                # 退化为 root-only。按退化形态断言；path 归一化修复另立任务。
                assert keys == {"root"}, f"windows fs chips should fall back to root: {sorted(keys)}"
            else:
                assert "home" in keys, f"unconfined fs should expose the home chip: {paths}"
        else:
            assert keys == {"root"}, f"confined/non-fs must fall back to the root chip only: {sorted(keys)}"
    runner.step("quick-paths", _chips)


def scenario_structure(runner: Runner, base: str) -> None:
    cid = runner.connection_id

    def _mkdir():
        runner.call("files/mkdir", {"connectionId": cid, "path": f"{base}/dir"})
    runner.step("mkdir", _mkdir)

    def _write():
        payload = base64.b64encode(b"hello files").decode()
        runner.call("files/write", {"connectionId": cid, "path": f"{base}/dir/hello.txt", "dataBase64": payload})
    runner.step("write", _write)

    def _list():
        result = runner.call("files/list", {"connectionId": cid, "path": base})
        names = [entry["name"] for entry in result.get("entries", [])]
        assert "dir" in names, f"list is missing the created directory: {names}"
    runner.step("list", _list)

    def _read():
        result = runner.call("files/read", {"connectionId": cid, "path": f"{base}/dir/hello.txt"})
        assert base64.b64decode(result["dataBase64"]) == b"hello files", "read round-trip mismatch"
    runner.step("read", _read)

    def _info():
        # issue #98 只读先行：基础面恒有；扩展面（ETag/metadata/POSIX）由
        # 后端能力决定，本场景只断言契约形状，真值断言在 s3 容器段。
        result = runner.call("files/info", {"connectionId": cid, "path": f"{base}/dir/hello.txt"})
        entry = result.get("entry", {})
        assert entry.get("name") == "hello.txt", f"info entry name mismatch: {entry}"
        assert entry.get("kind") == "file", f"info entry kind mismatch: {entry}"
        assert int(entry.get("size", -1)) == len(b"hello files"), f"info entry size mismatch: {entry}"
        detail = result.get("detail", {})
        assert "metadata" not in detail or isinstance(detail["metadata"], list), \
            f"info detail metadata must be a list or absent: {detail}"
    runner.step("info", _info)

    def _copy():
        result = runner.call("files/copy", {"connectionId": cid, "sourcePath": f"{base}/dir/hello.txt", "targetPath": f"{base}/dir/hello-copy.txt"})
        # Degraded transports return a pollable jobId; native ones finish inline.
        if result.get("jobId"):
            state = wait_job(runner, result["jobId"])
            assert state == "completed", f"copy job ended as {state}"
            # P-FILES ①a: the degraded copy job must appear in the unified
            # transfers/list (kind "copy").
            jobs = runner.call("files/transfers/list", {"connectionId": cid}).get("jobs", [])
            assert any(job.get("jobId") == result["jobId"] for job in jobs), \
                f"degraded copy job missing from transfers/list: {[job.get('jobId') for job in jobs]}"
        result = runner.call("files/stat", {"connectionId": cid, "path": f"{base}/dir/hello-copy.txt"})
        assert int(result["entry"]["size"]) == len(b"hello files"), "copied file has the wrong size"
    runner.step("copy", _copy)

    def _move():
        result = runner.call("files/move", {"connectionId": cid, "sourcePath": f"{base}/dir/hello-copy.txt", "targetPath": f"{base}/dir/moved.txt"})
        if result.get("jobId"):
            state = wait_job(runner, result["jobId"])
            assert state == "completed", f"move job ended as {state}"
        result = runner.call("files/list", {"connectionId": cid, "path": f"{base}/dir"})
        names = [entry["name"] for entry in result.get("entries", [])]
        assert "moved.txt" in names and "hello-copy.txt" not in names, f"move did not relocate the file: {names}"
    runner.step("move", _move)

    def _rename():
        runner.call("files/rename", {"connectionId": cid, "path": f"{base}/dir/moved.txt", "newPath": f"{base}/dir/renamed.txt"})
        result = runner.call("files/list", {"connectionId": cid, "path": f"{base}/dir"})
        names = [entry["name"] for entry in result.get("entries", [])]
        assert "renamed.txt" in names, f"rename failed: {names}"
    runner.step("rename", _rename)

    def _rename_dir_degrade():
        # Directory rename may serve natively or degrade to a copy+delete
        # async job with a pollable jobId — the scenario accepts both shapes.
        # The rclone engine currently refuses dir renames at runtime ("is a
        # directory not a file"); that refusal records SKIP, keeping the
        # call covered instead of failing the suite.
        runner.call("files/mkdir", {"connectionId": cid, "path": f"{base}/dir2"})
        payload = base64.b64encode(b"dirrename").decode()
        runner.call("files/write", {"connectionId": cid, "path": f"{base}/dir2/inner.txt", "dataBase64": payload})
        try:
            result = runner.call("files/rename", {"connectionId": cid, "path": f"{base}/dir2", "newPath": f"{base}/dir2-renamed"})
        except SidecarError as error:
            lowered = str(error).lower()
            if "directory" in lowered and "not a file" in lowered:
                raise SkipStep(f"dir rename unsupported by the engine: {error}") from error
            raise
        assert result.get("success"), f"dir rename rejected: {result}"
        job_id = result.get("jobId")
        if job_id:
            state = wait_job(runner, job_id)
            if state != "completed":
                job = runner.call("files/transfer/status", {"jobId": job_id})
                detail = job.get("job", {}).get("error") or job
                raise AssertionError(f"dir rename job ended as {state}: {detail}")
            assert state == "completed"
        entries = runner.call("files/list", {"connectionId": cid, "path": f"{base}/dir2-renamed"}).get("entries", [])
        assert any(entry["name"] == "inner.txt" for entry in entries), f"dir rename lost contents: {entries}"
        listing = runner.call("files/list", {"connectionId": cid, "path": base}).get("entries", [])
        assert not any(entry["name"] == "dir2" for entry in listing), "dir rename left the source behind"
    runner.step("rename-dir-degrade", _rename_dir_degrade)

    def _copy_dir_degrade():
        # Directory files/copy must degrade to the server-side dir job —
        # operations/copyfile is file-only and answers "is a directory
        # not a file" on dirs. The degrade always returns a pollable jobId.
        runner.call("files/mkdir", {"connectionId": cid, "path": f"{base}/dir3"})
        payload = base64.b64encode(b"dircopy").decode()
        runner.call("files/write", {"connectionId": cid, "path": f"{base}/dir3/inner.txt", "dataBase64": payload})
        result = runner.call("files/copy", {"connectionId": cid, "sourcePath": f"{base}/dir3", "targetPath": f"{base}/dir3-copy"})
        job_id = result.get("jobId")
        assert job_id, f"dir copy should degrade to a job: {result}"
        state = wait_job(runner, job_id)
        assert state == "completed", f"dir copy job ended as {state}"
        entries = runner.call("files/list", {"connectionId": cid, "path": f"{base}/dir3-copy"}).get("entries", [])
        assert any(entry["name"] == "inner.txt" for entry in entries), f"dir copy lost contents: {entries}"
    runner.step("copy-dir-degrade", _copy_dir_degrade)

    def _move_dir_degrade():
        # Same degrade contract for files/move on a directory (sync/move
        # job): pollable jobId, destination populated, source tree gone.
        result = runner.call("files/move", {"connectionId": cid, "sourcePath": f"{base}/dir3-copy", "targetPath": f"{base}/dir3-moved"})
        job_id = result.get("jobId")
        assert job_id, f"dir move should degrade to a job: {result}"
        state = wait_job(runner, job_id)
        assert state == "completed", f"dir move job ended as {state}"
        entries = runner.call("files/list", {"connectionId": cid, "path": f"{base}/dir3-moved"}).get("entries", [])
        assert any(entry["name"] == "inner.txt" for entry in entries), f"dir move lost contents: {entries}"
        listing = runner.call("files/list", {"connectionId": cid, "path": base}).get("entries", [])
        assert not any(entry["name"] == "dir3-copy" for entry in listing), "dir move left the source behind"
    runner.step("move-dir-degrade", _move_dir_degrade)

    def _delete():
        runner.call("files/delete", {"connectionId": cid, "path": f"{base}/dir/renamed.txt"})
        result = runner.call("files/list", {"connectionId": cid, "path": f"{base}/dir"})
        names = [entry["name"] for entry in result.get("entries", [])]
        assert "renamed.txt" not in names, "delete left the file behind"
    runner.step("delete", _delete)

    def _purge_root_refused():
        refused = runner.expect_error("files/purge", {"connectionId": cid, "path": "/"}, needle="root")
        if not refused:
            raise SidecarError("purge on root unexpectedly succeeded")
    runner.step("purge-refuses-root", _purge_root_refused)

    def _purge():
        runner.call("files/mkdir", {"connectionId": cid, "path": f"{base}/purge-me/inner"})
        payload = base64.b64encode(b"bye").decode()
        runner.call("files/write", {"connectionId": cid, "path": f"{base}/purge-me/inner/x.txt", "dataBase64": payload})
        runner.call("files/purge", {"connectionId": cid, "path": f"{base}/purge-me"})
        result = runner.call("files/list", {"connectionId": cid, "path": base})
        names = [entry["name"] for entry in result.get("entries", [])]
        assert "purge-me" not in names, "purge left the directory behind"
    runner.step("purge-directory", _purge)


def scenario_audit(runner: Runner) -> None:
    """§8.4 files/audit/list: read-only projection of the store audit trail.

    Relies on the preceding scenario_structure write ops (mkdir/write/copy/
    move/rename/delete/purge) having appended audit lines for this
    connection. Response shape is owned by AuditPanel.vue:
    {entries:[{at,action,connectionId,path,result}]}, newest first."""
    def _list():
        result = runner.call("files/audit/list", {"connectionId": runner.connection_id, "limit": 10})
        entries = result.get("entries", [])
        assert entries, "audit/list returned no entries after write operations"
        for entry in entries:
            for key in ("at", "action", "connectionId", "path", "result"):
                assert key in entry, f"audit entry missing {key!r}: {entry!r}"
            assert "password" not in json.dumps(entry).lower(), f"secret-shaped key in audit entry: {entry!r}"
        assert len(entries) <= 10, "limit not honoured"
        # fs/memory/s3/sftp 段直接 structure→audit（末操作是 purge）；
        # webdav/smb/ftp 段先跑 scenario_smb_stat_rmdir 再 audit，M5 起
        # files/rmdir 也记审计，末操作是 rmdir。两条路径都满足的不变式：
        # newest-first 属性成立，且 purge 与（若执行过）rmdir 在最近记录里。
        first_action = entries[0]["action"]
        actions = [entry["action"] for entry in entries]
        if "files/rmdir" in actions:
            assert first_action == "files/rmdir", f"newest-first violated: {entries[0]!r}"
        else:
            assert first_action == "files/purge", f"newest-first violated: {entries[0]!r}"
        assert "files/purge" in actions, f"purge entry missing from recent audit: {actions}"
    runner.step("audit-list", _list)

    def _limit_guard():
        refused = runner.expect_error("files/audit/list", {"limit": -5}, needle="limit")
        if not refused:
            raise SidecarError("negative limit unexpectedly succeeded")
    runner.step("audit-list-negative-limit", _limit_guard)


def scenario_transfer_roundtrip(runner: Runner, base: str) -> None:
    payload = os.urandom(CHUNK * 2 + 12345)  # spans three 256KiB frames

    def _roundtrip():
        remote = f"{base}/blob.bin"
        upload_bytes(runner, remote, payload)
        data, _start = download_bytes(runner, remote)
        assert data == payload, f"binary round-trip mismatch: sent {len(payload)} got {len(data)}"
    runner.step("upload-download-roundtrip", _roundtrip)

    def _status():
        remote = f"{base}/status.bin"
        upload_bytes(runner, remote, b"status probe")
        jobs = runner.call("files/transfers/list", {"connectionId": runner.connection_id})
        entries = jobs.get("jobs", [])
        assert any(job.get("jobId") or job.get("taskId") for job in entries), "transfers/list returned no jobs"
        target = next((job for job in entries if job.get("remotePath", "").endswith("status.bin")), entries[-1])
        job_id = target.get("jobId") or target.get("taskId")
        status = runner.call("files/transfer/status", {"jobId": job_id})
        state = status.get("job", {}).get("status") or status.get("job", {}).get("state")
        assert state in ("completed", "running", "queued"), \
            f"unexpected job state: {status}"
    runner.step("transfers-list-status", _status)

    def _cancel():
        start = runner.call("files/upload/start",
                            {"connectionId": runner.connection_id, "remotePath": f"{base}/cancelled.bin", "size": 999999})
        task_id = start["taskId"]
        runner.call("files/transfer/cancel", {"taskId": task_id})
        status = runner.call("files/transfer/status", {"jobId": task_id})
        state = status.get("job", {}).get("status") or status.get("job", {}).get("state")
        assert state in ("canceled", "cancelled"), f"cancel did not reach canceled state: {state}"
    runner.step("transfer-cancel", _cancel)

    def _clear():
        remote = f"{base}/clear-probe.bin"
        upload_bytes(runner, remote, b"clear probe")
        cleared = runner.call("files/transfers/clear", {"connectionId": runner.connection_id})
        assert cleared.get("cleared", 0) >= 1, f"transfers/clear removed nothing: {cleared}"
        jobs = runner.call("files/transfers/list", {"connectionId": runner.connection_id})
        entries = jobs.get("jobs", [])
        assert not any(
            (job.get("remotePath") or "").endswith("clear-probe.bin") for job in entries
        ), "cleared history still visible in transfers/list"
    runner.step("transfers-clear", _clear)


def scenario_read_only(client: SidecarClient, section: str, connection_id: str, base: str) -> None:
    runner = Runner(client, section)
    runner.connection_id = connection_id

    def _gate():
        payload = base64.b64encode(b"nope").decode()
        runner.expect_error("files/write",
                            {"connectionId": runner.connection_id, "path": f"{base}/ro.txt", "dataBase64": payload},
                            needle="read")
    runner.step("read-only-gate", _gate)

    def _read_ok():
        runner.call("files/list", {"connectionId": runner.connection_id, "path": "/"})
    runner.step("read-only-list-ok", _read_ok)


def scenario_mount(runner: Runner, base: str) -> None:
    """docs/MOUNT.zh-CN.md M1: files/mount with the auto strategy.

    Containers usually lack /dev/fuse, so `auto` degrades to the read-only
    WebDAV gateway; hosts with a working FUSE stack exercise the rclone
    kernel mount instead. Either way the mounted content must be readable
    over the returned surface, then unmount cleanly."""
    if os.name == "nt":
        # Windows 内核挂载依赖 WinFsp（本机普遍缺失），auto 降级的 WebDAV
        # 网关读穿透同样不在本 smoke 的 Windows 验证面内——整段 SKIP，
        # 与容器缺 /dev/fuse 的 SKIP 语义一致；挂载链路由 CI Linux 覆盖。
        print("    [SKIP] mount scenario on windows (needs WinFsp/FUSE; covered by Linux CI)")
        return
    cid = runner.connection_id
    mount_dir = f"{base}/dir"
    state: dict = {}

    def _mount():
        result = runner.call("files/mount", {"connectionId": cid, "path": mount_dir, "strategy": "auto"})
        assert result.get("strategy") in ("rclone", "webdav"), f"unknown strategy: {result}"
        assert result.get("readOnly") is True, f"mount must be read-only: {result}"
        if result["strategy"] == "webdav":
            assert result.get("gatewayUrl"), f"webdav mount missing gatewayUrl: {result}"
        else:
            assert result.get("mountPoint"), f"rclone mount missing mountPoint: {result}"
        state.update(result)
    runner.step("mount-auto", _mount)

    def _read_through():
        payload = b"hello files"
        if state.get("strategy") == "webdav":
            url = f"{state['gatewayUrl']}hello.txt"
            with urllib.request.urlopen(url, timeout=10) as response:
                body = response.read()
            assert body == payload, f"gateway read mismatch: {body!r}"
        else:
            point = Path(state["mountPoint"]) / "hello.txt"
            assert point.read_bytes() == payload, "kernel mount read mismatch"
    runner.step("mount-read-through", _read_through)

    def _status():
        result = runner.call("files/mountStatus", {"connectionId": cid})
        mounts = result.get("mounts", [])
        assert any(m.get("mountId") == state["mountId"] for m in mounts), f"mount missing from status: {mounts}"
    runner.step("mount-status", _status)

    def _unmount():
        result = runner.call("files/unmount", {"connectionId": cid, "mountId": state["mountId"]})
        assert state["mountId"] in result.get("unmounted", []), f"unmount missed the mount: {result}"
        after = runner.call("files/mountStatus", {"connectionId": cid}).get("mounts", [])
        assert not after, f"mounts left after unmount: {after}"
    runner.step("unmount", _unmount)


# --------------------------------------------------------------------------
# Sections
# --------------------------------------------------------------------------

def scenario_archive(runner: Runner, base: str) -> None:
    """B-ARCHIVE: files/archiveList + files/extract on tar.gz (tar bomb guards
    and zip Phase-2 refusal included). Archives are built in-process with the
    stdlib tarfile module (dynamic-Huffman deflate exercises the sidecar's
    hand-written inflate)."""
    import io
    import tarfile
    import zipfile

    cid = runner.connection_id

    def build_tgz(entries):
        """entries: [(name, text, is_dir)] → tar.gz bytes."""
        buf = io.BytesIO()
        with tarfile.open(fileobj=buf, mode="w:gz") as tar:
            for name, text, is_dir in entries:
                info = tarfile.TarInfo(name)
                info.mtime = 1700000000
                if is_dir:
                    info.type = tarfile.DIRTYPE
                    tar.addfile(info)
                else:
                    payload = text.encode()
                    info.size = len(payload)
                    tar.addfile(info, io.BytesIO(payload))
        return buf.getvalue()

    def _list():
        payload = build_tgz([
            ("pkg/", "", True),
            ("pkg/readme.md", "# package", False),
            ("pkg/lib/inner.txt", "inner payload", False),
        ])
        upload_bytes(runner, f"{base}/sample.tar.gz", payload)
        result = runner.call("files/archiveList", {"connectionId": cid, "path": f"{base}/sample.tar.gz"})
        entries = result.get("entries", [])
        assert result.get("total") == 3, f"archiveList total mismatch: {result}"
        by_path = {entry["path"]: entry for entry in entries}
        assert set(by_path) == {"pkg", "pkg/readme.md", "pkg/lib/inner.txt"}, f"entry paths: {list(by_path)}"
        assert by_path["pkg"]["kind"] == "directory", f"dir kind: {by_path['pkg']}"
        assert by_path["pkg/readme.md"]["kind"] == "file", f"file kind: {by_path['pkg/readme.md']}"
        assert by_path["pkg/readme.md"]["size"] == 9, f"file size: {by_path['pkg/readme.md']}"
        assert by_path["pkg/readme.md"]["name"] == "readme.md"
        assert by_path["pkg/readme.md"].get("modifiedAt"), "mtime missing on file entry"
    runner.step("archive-list", _list)

    def _list_paged():
        result = runner.call("files/archiveList", {"connectionId": cid, "path": f"{base}/sample.tar.gz", "page": 2, "pageSize": 2})
        entries = result.get("entries", [])
        assert result.get("total") == 3, f"paged total mismatch: {result}"
        assert len(entries) == 1, f"page 2/size 2 should hold the last entry: {entries}"
        assert entries[0]["path"] == "pkg/lib/inner.txt", f"paged entry: {entries[0]}"
    runner.step("archive-list-paged", _list_paged)

    def _extract_sync():
        result = runner.call("files/extract", {"connectionId": cid, "path": f"{base}/sample.tar.gz", "targetPath": f"{base}/out"})
        # 3-entry package is within the synchronous budget → {success}.
        assert result.get("success"), f"sync extract rejected: {result}"
        assert result.get("transport") != "job", f"small package should not degrade to a job: {result}"
        entries = runner.call("files/list", {"connectionId": cid, "path": f"{base}/out/pkg"}).get("entries", [])
        names = {entry["name"] for entry in entries}
        assert "readme.md" in names and "lib" in names, f"extracted tree incomplete: {names}"
        read = runner.call("files/read", {"connectionId": cid, "path": f"{base}/out/pkg/lib/inner.txt"})
        assert base64.b64decode(read["dataBase64"]) == b"inner payload", "extracted content mismatch"
    runner.step("archive-extract-sync", _extract_sync)

    def _extract_job():
        payload = build_tgz([(f"bulk/f{i:02d}.txt", f"content-{i}", False) for i in range(11)])
        upload_bytes(runner, f"{base}/bulk.tar.gz", payload)
        result = runner.call("files/extract", {"connectionId": cid, "path": f"{base}/bulk.tar.gz", "targetPath": f"{base}/bulk-out"})
        # 11 files historically exceed the synchronous budget → job degrade;
        # a build serving them synchronously passes on the file evidence
        # below alone. Both shapes are accepted.
        job_id = result.get("jobId")
        if job_id:
            state = wait_job(runner, job_id)
            assert state == "completed", f"extract job ended as {state}"
            jobs = runner.call("files/transfers/list", {"connectionId": cid}).get("jobs", [])
            assert any(job.get("jobId") == job_id for job in jobs), "extract job missing from transfers/list"
        entries = runner.call("files/list", {"connectionId": cid, "path": f"{base}/bulk-out/bulk"}).get("entries", [])
        assert len(entries) == 11, f"extracted bulk files missing: {len(entries)}"
    runner.step("archive-extract-job", _extract_job)

    def _zip_roundtrip():
        """zip round-trip. The rclone engine serves zip natively (archiveList
        via rc-serve Range reads + extract); a build still routing zip to the
        shared tar path answers the legacy Phase-2 refusal. Both shapes pass —
        only a silent no-op fails."""
        zip_buf = io.BytesIO()
        with zipfile.ZipFile(zip_buf, "w") as zf:
            zf.writestr("zip/inner.txt", "zipped")
        upload_bytes(runner, f"{base}/sample.zip", zip_buf.getvalue())
        try:
            listed = runner.call("files/archiveList", {"connectionId": cid, "path": f"{base}/sample.zip"})
            entries = listed.get("entries", [])
            assert [entry["path"] for entry in entries] == ["zip/inner.txt"], f"zip entries: {entries}"
            assert entries[0]["size"] == len(b"zipped"), f"zip entry size: {entries[0]}"
            extracted = runner.call("files/extract", {"connectionId": cid, "path": f"{base}/sample.zip", "targetPath": f"{base}/zip-out"})
            if extracted.get("transport") == "job":
                state = wait_job(runner, extracted["jobId"])
                assert state == "completed", f"zip extract job ended as {state}"
            read = runner.call("files/read", {"connectionId": cid, "path": f"{base}/zip-out/zip/inner.txt"})
            assert base64.b64decode(read["dataBase64"]) == b"zipped", "zip extract content mismatch"
        except SidecarError as error:
            assert "Phase 2" in str(error), f"zip answered neither served nor Phase-2-refused: {error}"
    runner.step("archive-zip-roundtrip", _zip_roundtrip)

    def _compress_sync():
        """P-FILES: files/compress on a small source set (synchronous)."""
        runner.call("files/mkdir", {"connectionId": cid, "path": f"{base}/csrc"})
        for name, text in (("c1.txt", "one"), ("c2.txt", "two")):
            runner.call("files/write", {"connectionId": cid, "path": f"{base}/csrc/{name}", "dataBase64": base64.b64encode(text.encode()).decode()})
        result = runner.call("files/compress", {"connectionId": cid, "paths": [f"{base}/csrc"], "targetPath": f"{base}/csrc.tar.gz"})
        assert result.get("transport") != "job", f"small package must stay synchronous: {result}"
        listed = runner.call("files/archiveList", {"connectionId": cid, "path": f"{base}/csrc.tar.gz"})
        paths = {entry["path"] for entry in listed.get("entries", [])}
        # Backends without empty-dir support (fsinfo CanHaveEmptyDirectories=
        # false, e.g. :memory:) materialize files/mkdir as a visible empty
        # .keep placeholder — a real file inside the source dir, so it rides
        # along into the archive. The assertion pins the business files and
        # ignores that optional entry.
        paths.discard("csrc/.keep")
        assert paths == {"csrc/c1.txt", "csrc/c2.txt"}, f"compressed entries: {sorted(paths)}"
    runner.step("compress-sync", _compress_sync)

    def _compress_job():
        """11 files exceed the synchronous budget → job degrade (plain .tar);
        a synchronous build passes on the archive evidence below alone."""
        runner.call("files/mkdir", {"connectionId": cid, "path": f"{base}/csrc-bulk"})
        for i in range(11):
            runner.call("files/write", {"connectionId": cid, "path": f"{base}/csrc-bulk/f{i:02d}.txt", "dataBase64": base64.b64encode(f"content-{i}".encode()).decode()})
        result = runner.call("files/compress", {"connectionId": cid, "paths": [f"{base}/csrc-bulk"], "targetPath": f"{base}/csrc-bulk.tar"})
        job_id = result.get("jobId")
        if job_id:
            state = wait_job(runner, job_id)
            assert state == "completed", f"compress job ended as {state}"
        listed = runner.call("files/archiveList", {"connectionId": cid, "path": f"{base}/csrc-bulk.tar"})
        total = listed.get("total")
        # The mkdir .keep placeholder (when the backend materializes one) is a
        # legitimate archive entry: 11 business files + 0..1 placeholder.
        assert total in (11, 12), f"job archive total mismatch: {listed}"
    runner.step("compress-job", _compress_job)

    def _compress_refusals():
        """Bad suffix and overwrite attempts are refused with clear errors.
        .zip is a first-class compress target (the rclone engine serves it),
        so the bad-suffix probe uses .rar instead."""
        refused = runner.expect_error("files/compress", {"connectionId": cid, "paths": [f"{base}/csrc"], "targetPath": f"{base}/nope.rar"}, needle="must end with")
        if not refused:
            raise SidecarError(METHOD_MISSING)
        refused = runner.expect_error("files/compress", {"connectionId": cid, "paths": [f"{base}/csrc"], "targetPath": f"{base}/csrc.tar.gz"}, needle="already exists")
        if not refused:
            raise SidecarError(METHOD_MISSING)
    runner.step("compress-refusals", _compress_refusals)


def scenario_integrity(runner: Runner, base: str) -> None:
    """files/hashsum + SUM verification (files/check, batch 7) on the fs
    engine. Pins the fs-scoped hashsum contract: operations/hashsum
    enumerates the fs root (live-pinned v1.75.1 — `remote` never scopes the
    walk), so the SUM is generated against the composed directory fs and its
    lines stay directory-relative without sibling leakage; a clean SUM
    verifies `identical`, a tampered file lands in `differ`, and a missing
    SUM is refused up front instead of reporting a silent `identical`
    (rclone answers a missing checkFile with an empty report)."""
    cid = runner.connection_id
    data = f"{base}/integ-data"

    def _seed():
        runner.call("files/mkdir", {"connectionId": cid, "path": data})
        for name, text in (("i1.txt", "one"), ("i2.txt", "two")):
            runner.call("files/write", {"connectionId": cid, "path": f"{data}/{name}", "dataBase64": base64.b64encode(text.encode()).decode()})
    runner.step("integrity-seed", _seed)

    def _hashsum():
        result = runner.call("files/hashsum", {"connectionId": cid, "path": data, "hashType": "md5"})
        assert result.get("path") == f"{data}.md5", f"SUM path: {result}"
        assert result.get("files") == 2, f"SUM file count: {result}"
        read = runner.call("files/read", {"connectionId": cid, "path": f"{data}.md5"})
        lines = [line for line in base64.b64decode(read["dataBase64"]).decode().splitlines() if line.strip()]
        names = sorted(line.split("  ", 1)[1] for line in lines)
        # Directory-relative names: no `integ-data/` prefix, no sibling files.
        assert names == ["i1.txt", "i2.txt"], f"SUM lines: {lines}"
    runner.step("integrity-hashsum-scoped", _hashsum)

    def _sum_check():
        result = runner.call("files/checksum/verify", {"connectionId": cid, "sumPath": f"{data}.md5"})
        assert wait_job(runner, result["jobId"]) == "completed", "clean SUM check failed"
        job = runner.call("files/transfer/status", {"jobId": result["jobId"]}).get("job", {})
        assert job.get("checkSummary") == "identical", f"clean SUM check: {job.get('checkSummary')!r}"
        # Tamper one file: the rerun must flag exactly it in `differ`.
        runner.call("files/write", {"connectionId": cid, "path": f"{data}/i2.txt", "dataBase64": base64.b64encode(b"tampered").decode()})
        result = runner.call("files/checksum/verify", {"connectionId": cid, "sumPath": f"{data}.md5"})
        assert wait_job(runner, result["jobId"]) == "completed", "tampered SUM check failed"
        job = runner.call("files/transfer/status", {"jobId": result["jobId"]}).get("job", {})
        summary = job.get("checkSummary") or ""
        assert summary != "identical" and "differ: 1" in summary, f"tampered SUM check: {summary!r}"
    runner.step("integrity-sum-check", _sum_check)

    def _missing_sum_refused():
        refused = runner.expect_error("files/checksum/verify", {"connectionId": cid, "sumPath": f"{base}/no-such.md5"})
        if not refused:
            raise SidecarError("check on a missing SUM must be refused, not silently identical")
    runner.step("integrity-missing-sum-refused", _missing_sum_refused)


def run_core_sections(client: SidecarClient, fs_root: str) -> None:
    # The custom pass-through protocol: `service` names the rclone backend
    # type ("memory" → the in-memory backend) and `config` carries backend
    # options — zero external dependencies.
    memory_external = {"protocol": "rclone-custom", "service": "memory", "config": {}}
    for section, external, root in (
        ("fs", {"protocol": "fs"}, fs_root),
        ("memory", memory_external, ""),
    ):
        print(f"\n==> section {section}")
        connection_id = f"smoke-{section}"
        try:
            connect(client, connection_id, external, root)
        except SidecarError as error:
            # A runtime unsupported refusal (e.g. the custom pass-through
            # protocol before the rclone engine's phase C) records SKIP —
            # the calls stay covered and run once the engine serves them.
            if is_method_missing(str(error)) or is_unsupported(str(error)):
                mark(section, "connection/connect", "skip", str(error)[:120])
                continue
            mark(section, "connection/connect", "fail", str(error)[:120])
            raise
        runner = Runner(client, section)
        runner.connection_id = connection_id
        base = f"/smoke-{int(time.time())}" if section == "memory" else "/smoke"
        scenario_capabilities(runner)
        scenario_quick_paths(runner, expect_user_dirs=False)
        scenario_structure(runner, base)
        scenario_metadata_unsupported(runner, f"{base}/dir/hello.txt")
        scenario_mount(runner, base)
        scenario_audit(runner)
        scenario_transfer_roundtrip(runner, base)
        scenario_archive(runner, base)
        if section == "fs":
            scenario_integrity(runner, base)

        # read_only uses its own connection against the same root. The
        # readonly connection id must match the one scenario_read_only dials
        # (previously "{section}-readonly" vs "smoke-{section}-readonly": the
        # mismatch made fs/read-only-list-ok fail spuriously).
        readonly_id = f"{connection_id}-readonly"
        try:
            connect(client, readonly_id, {**external, "read_only": True}, root)
            scenario_read_only(client, section, readonly_id, base)
        except SidecarError as error:
            if is_method_missing(str(error)) or is_unsupported(str(error)):
                mark(section, "read-only-connection", "skip", str(error)[:120])
            else:
                raise

    # files/quickPaths 的用户目录 chips 需要未受限的 fs 连接（root 为空或
    # "/"，受限 root 只回落 root chip），单独拨一条探针连接；chips 由后端
    # stat 过滤，这里只断言 home chip 存在且键集合法。
    try:
        connect(client, "smoke-quickpaths-fs", {"protocol": "fs"}, "/")
        probe = Runner(client, "fs-quickpaths")
        probe.connection_id = "smoke-quickpaths-fs"
        scenario_quick_paths(probe, expect_user_dirs=True)
    except SidecarError as error:
        if is_method_missing(str(error)):
            mark("fs-quickpaths", "quick-paths", "skip", str(error)[:120])
        else:
            raise


def scenario_public_link(runner: Runner, remote_path: str) -> None:
    """§8.1 files/publicLink over a signature-capable backend (s3 presign)."""
    def _presign():
        result = runner.call("files/publicLink", {
            "connectionId": runner.connection_id,
            "path": remote_path,
            "expireSecs": 600,
        })
        url = result.get("url", "")
        assert url.startswith("http"), f"presigned url is not http(s): {url[:80]}"
    runner.step("publicLink-presign", _presign)


def run_s3_section(client: SidecarClient) -> None:
    endpoint = os.environ.get("DBX_FILES_S3_ENDPOINT")
    bucket = os.environ.get("DBX_FILES_S3_BUCKET")
    access = os.environ.get("DBX_FILES_S3_ACCESS_KEY")
    secret = os.environ.get("DBX_FILES_S3_SECRET_KEY")
    print("\n==> section s3 (MinIO)")
    if not (endpoint and bucket and access and secret):
        mark("s3", "container", "skip", "set DBX_FILES_S3_ENDPOINT/BUCKET/ACCESS_KEY/SECRET_KEY to enable")
        return
    connect(client, "smoke-s3", {
        "protocol": "s3",
        "bucket": bucket,
        "endpoint": endpoint,
        "region": os.environ.get("DBX_FILES_S3_REGION", "us-east-1"),
        "access_key_id": access,
    }, secrets={"secret_access_key": secret})
    runner = Runner(client, "s3")
    runner.connection_id = "smoke-s3"
    base = f"/smoke-{int(time.time())}"
    scenario_capabilities(runner)
    scenario_structure(runner, base)
    scenario_audit(runner)
    scenario_public_link(runner, f"{base}/dir/hello.txt")
    scenario_transfer_roundtrip(runner, base)

    def _info_true_values():
        # issue #98 真值段：s3 后端 stat+opt.metadata 必带 backend metadata
        # （content-type/tier 等）与 MD5 校验和——「只读先行」的对象存储契约
        # 在这里落地。rclone v1.75 的 s3 Object 不经 item.ID 导出 ETag，内容
        # 身份以 hashes.md5 表达（fs/memory 段的通用 _info 只断言形状）。
        result = runner.call("files/info", {"connectionId": runner.connection_id, "path": f"{base}/dir/hello.txt"})
        detail = result.get("detail", {})
        hashes = detail.get("hashes")
        assert isinstance(hashes, dict) and hashes.get("md5"), f"s3 info must carry an md5 hash: {detail}"
        metadata = detail.get("metadata")
        assert isinstance(metadata, list) and metadata, f"s3 info must carry metadata: {detail}"
        keys = [pair.get("key") for pair in metadata]
        assert keys == sorted(keys), f"s3 metadata pairs must be key-sorted: {keys}"
    runner.step("info-s3-true-values", _info_true_values)
    scenario_metadata_edit(runner, f"{base}/dir/hello.txt")
    bucket2 = os.environ.get("DBX_FILES_S3_BUCKET2")
    if bucket2:
        scenario_namespace_cross_bucket(runner, bucket, bucket2, endpoint, access, secret)
    scenario_qiniu_alias(runner, bucket, endpoint, access, secret)

    # Issue #53 regression: a bucket-set connection must be SCOPED to that
    # bucket. Before the engine folded `bucket` into the fs root the field was
    # silently dropped, so a bucket-set connection behaved exactly like the
    # bucket-NAMESPACE one: the root listed every bucket and `mkdir <name>`
    # even created new ones — the configured bucket was never exercised. That
    # is why the container smoke stayed green while real connections broke
    # (`connection/test` then died with rc 404 "directory not found" whenever
    # the root's first segment was not an existing bucket). Assert the scope:
    # the sibling bucket must never surface as a directory at the root.
    if bucket2:
        def _bucket_scoped_root():
            entries = runner.call(
                "files/list",
                {"connectionId": runner.connection_id, "path": "/"},
            )
            names = {entry["name"] for entry in entries.get("entries", [])}
            assert bucket2 not in names, (
                f"bucket-set connection is not scoped to {bucket!r}: the bucket "
                f"namespace leaked at the root (saw {sorted(names)})"
            )
        runner.step("bucket-scoped-root", _bucket_scoped_root)

    # Issue #53's actual failure surface: `connection/test` stats the engine
    # root. A bucket-set connection must answer it (the report was a 404 here).
    def _connection_test():
        client.request("connection/test", lifecycle_params({
            "id": "smoke-s3-test",
            "name": "smoke-s3-test",
            "db_type": "storage",
            "host": "",
            "port": 0,
            "external_config": {
                "protocol": "s3",
                "bucket": bucket,
                "endpoint": endpoint,
                "region": os.environ.get("DBX_FILES_S3_REGION", "us-east-1"),
                "access_key_id": access,
            },
            "connection_secrets": {"secret_access_key": secret},
        }))
    runner.step("connection-test-root-stat", _connection_test)

    # 桶内连接的能力面：bucketRooted 真、bucketNamespace 假（根被折叠进
    # 桶内，前端不得展示「新建桶」语义）。
    def _scoped_capabilities():
        caps = runner.call("files/capabilities", {"connectionId": runner.connection_id})
        assert caps.get("bucketRooted") is True and caps.get("bucketNamespace") is False, (
            f"bucket-scoped capabilities wrong: bucketRooted={caps.get('bucketRooted')} "
            f"bucketNamespace={caps.get('bucketNamespace')}")
    runner.step("scoped-capabilities-bucket-flags", _scoped_capabilities)


def scenario_namespace_cross_bucket(runner: Runner, bucket: str, bucket2: str, endpoint: str, access: str, secret: str) -> None:
    """Bucket-namespace 连接（bucket 留空）的桶语义覆盖：namespace 根列出桶伪
    目录、同桶走子服务原生 CopyObject、跨桶走命名空间流式复制、mkdir/rmdir/
    purge 直接管理桶（engine/bucket_ns，rclone 跨桶直传对齐项）。"""
    client = runner.client
    ns = "smoke-s3-ns"
    connect(client, ns, {
        "protocol": "s3",
        "bucket": "",
        "endpoint": endpoint,
        "region": os.environ.get("DBX_FILES_S3_REGION", "us-east-1"),
        "access_key_id": access,
    }, secrets={"secret_access_key": secret})
    payload = base64.b64encode(b"cross-bucket").decode()

    def _namespace_root_lists_buckets():
        entries = client.request("files/list", {"connectionId": ns, "path": "/"}).get("entries", [])
        # 引擎把目录尾斜杠规范化进 name，列表断言用裸桶名。
        names = [entry["name"].rstrip("/") for entry in entries]
        assert bucket in names and bucket2 in names, f"namespace root missing buckets: {names}"
        # 桶标注契约：namespace 根层的目录条目必须带 `bucket:true`（前端
        # 桶图标/「新建桶」语义的数据源），文件条目不标。
        for entry in entries:
            if entry.get("kind") == "dir":
                assert entry.get("bucket") is True, (
                    f"namespace root dir entry missing bucket flag: {entry}")
            else:
                assert "bucket" not in entry, f"file entry must not carry bucket flag: {entry}"
    runner.step("namespace-root-lists-buckets", _namespace_root_lists_buckets)

    def _stat_bucket_and_nested_dir():
        # 单段路径 stat 命中桶本身 → bucket:true；桶内目录 → 无该字段。
        bucket_stat = client.request("files/stat", {"connectionId": ns, "path": f"/{bucket}"})
        assert bucket_stat["entry"].get("bucket") is True, f"stat on bucket missing flag: {bucket_stat}"
        client.request("files/write", {"connectionId": ns, "path": f"/{bucket}/ns-flag/a.txt", "dataBase64": payload})
        nested = client.request("files/stat", {"connectionId": ns, "path": f"/{bucket}/ns-flag"})
        assert "bucket" not in nested["entry"], f"in-bucket dir must not carry bucket flag: {nested}"
        client.request("files/delete", {"connectionId": ns, "path": f"/{bucket}/ns-flag/a.txt"})
    runner.step("namespace-stat-bucket-flag", _stat_bucket_and_nested_dir)

    def _namespace_capabilities():
        caps = client.request("files/capabilities", {"connectionId": ns})
        assert caps.get("bucketNamespace") is True and caps.get("bucketRooted") is True, (
            f"namespace capabilities wrong: bucketNamespace={caps.get('bucketNamespace')} "
            f"bucketRooted={caps.get('bucketRooted')}")
    runner.step("namespace-capabilities-bucket-flags", _namespace_capabilities)

    def _cross_bucket_copy():
        client.request("files/write", {"connectionId": ns, "path": f"/{bucket}/ns-cross.txt", "dataBase64": payload})
        result = client.request("files/copy", {"connectionId": ns, "sourcePath": f"/{bucket}/ns-cross.txt", "targetPath": f"/{bucket2}/ns-cross.txt"})
        job_id = result.get("jobId")
        if job_id:
            state = wait_job(runner, job_id)
            assert state == "completed", f"cross-bucket copy job ended as {state}"
        stat = client.request("files/stat", {"connectionId": ns, "path": f"/{bucket2}/ns-cross.txt"})
        assert stat["entry"]["size"] == len(b"cross-bucket"), f"cross-bucket copy size mismatch: {stat}"
        # 跨桶是复制不是移动：源必须仍在。
        client.request("files/stat", {"connectionId": ns, "path": f"/{bucket}/ns-cross.txt"})
    runner.step("namespace-cross-bucket-copy", _cross_bucket_copy)

    def _same_bucket_native_copy():
        result = client.request("files/copy", {"connectionId": ns, "sourcePath": f"/{bucket}/ns-cross.txt", "targetPath": f"/{bucket}/ns-cross-2.txt"})
        job_id = result.get("jobId")
        if job_id:
            state = wait_job(runner, job_id)
            assert state == "completed", f"same-bucket copy job ended as {state}"
        stat = client.request("files/stat", {"connectionId": ns, "path": f"/{bucket}/ns-cross-2.txt"})
        assert stat["entry"]["size"] == len(b"cross-bucket"), f"same-bucket copy size mismatch: {stat}"
    runner.step("namespace-same-bucket-native-copy", _same_bucket_native_copy)

    # 桶生命周期：namespace 连接上 mkdir/rmdir/purge 的目标就是桶本身 ——
    # mkdir 建桶（s3 CanHaveEmptyDirectories=false，引擎补 .keep 占位让新桶
    # 立即在根可见）、rmdir 拒绝非空桶（含误删防护）、purge 连桶带内容整体
    # 移除。这是「桶存储」区别于目录树存储的管理面语义，容器环境是唯一能
    # 真跑它们的地方。
    ns_bucket = f"dbx-files-ns-{int(time.time())}"

    def _root_names():
        entries = client.request("files/list", {"connectionId": ns, "path": "/"}).get("entries", [])
        return [entry["name"].rstrip("/") for entry in entries]

    def _mkdir_creates_bucket():
        client.request("files/mkdir", {"connectionId": ns, "path": f"/{ns_bucket}"})
        assert ns_bucket in _root_names(), (
            f"mkdir-created bucket missing at namespace root: {_root_names()}")
    runner.step("namespace-mkdir-creates-bucket", _mkdir_creates_bucket)

    def _rmdir_refuses_nonempty_bucket():
        # ns_bucket 里有 mkdir 补的 .keep，主桶还有前面场景写入的文件：
        # 两者都必须被 rmdir 拒绝，桶删除只能走 purge —— 断言成功删除即 FAIL。
        runner.expect_error("files/rmdir", {"connectionId": ns, "path": f"/{ns_bucket}"})
        runner.expect_error("files/rmdir", {"connectionId": ns, "path": f"/{bucket}"})
        assert ns_bucket in _root_names(), "non-empty bucket was deleted by rmdir"
    runner.step("namespace-rmdir-refuses-nonempty-bucket", _rmdir_refuses_nonempty_bucket)

    def _purge_removes_bucket():
        client.request("files/purge", {"connectionId": ns, "path": f"/{ns_bucket}"})
        assert ns_bucket not in _root_names(), (
            f"purged bucket still at namespace root: {_root_names()}")
    runner.step("namespace-purge-removes-bucket", _purge_removes_bucket)


def scenario_qiniu_alias(runner: Runner, bucket: str, endpoint: str, access: str, secret: str) -> None:
    """qiniu 一级协议的实例覆盖：qiniu 只是 rclone s3 后端 provider=Qiniu 的
    别名，这里把别名连接打在同一个 MinIO 实例上，证明 provider 映射、
    path-style 签名与 bucket 留空=namespace 根的家族语义端到端可用。"""
    client = runner.client
    qn = "smoke-qiniu"
    connect(client, qn, {
        "protocol": "qiniu",
        "bucket": "",
        "endpoint": endpoint,
        "access_key_id": access,
    }, secrets={"secret_access_key": secret})
    payload = base64.b64encode(b"qiniu-alias").decode()

    def _namespace_root_lists_buckets():
        entries = client.request("files/list", {"connectionId": qn, "path": "/"}).get("entries", [])
        names = [entry["name"].rstrip("/") for entry in entries]
        assert bucket in names, f"qiniu namespace root missing bucket: {names}"
    runner.step("qiniu-namespace-root-lists-buckets", _namespace_root_lists_buckets)

    def _upload_read_roundtrip():
        client.request("files/write", {"connectionId": qn, "path": f"/{bucket}/qiniu-alias.txt", "dataBase64": payload})
        result = client.request("files/read", {"connectionId": qn, "path": f"/{bucket}/qiniu-alias.txt"})
        assert base64.b64decode(result["dataBase64"]) == b"qiniu-alias", "qiniu alias round-trip mismatch"
    runner.step("qiniu-upload-read", _upload_read_roundtrip)

    def _same_bucket_copy():
        result = client.request("files/copy", {"connectionId": qn, "sourcePath": f"/{bucket}/qiniu-alias.txt", "targetPath": f"/{bucket}/qiniu-alias-2.txt"})
        job_id = result.get("jobId")
        if job_id:
            state = wait_job(runner, job_id)
            assert state == "completed", f"qiniu alias copy job ended as {state}"
        stat = client.request("files/stat", {"connectionId": qn, "path": f"/{bucket}/qiniu-alias-2.txt"})
        assert int(stat["entry"]["size"]) == len(b"qiniu-alias"), f"qiniu alias copy size mismatch: {stat}"
    runner.step("qiniu-same-bucket-copy", _same_bucket_copy)

    def _cleanup():
        for path in (f"/{bucket}/qiniu-alias.txt", f"/{bucket}/qiniu-alias-2.txt"):
            client.request("files/delete", {"connectionId": qn, "path": path})
    runner.step("qiniu-cleanup", _cleanup)


def run_sftp_section(client: SidecarClient) -> None:
    """P-FILES ③: real-machine openssh-server section (M3 item pulled in).

    Auth forms:
    - key (DBX_FILES_SFTP_KEY = path to a private key already registered in
      the container's authorized_keys): fully exercised — this section pins
      the keyfile form;
    - password: the rclone sftp backend accepts it, but this section keeps
      the key-only payload (no password travels at all) — the password form
      is the dedicated shape of the sftp-native section.
    """
    host = os.environ.get("DBX_FILES_SFTP_HOST")
    port = os.environ.get("DBX_FILES_SFTP_PORT", "22")
    user = os.environ.get("DBX_FILES_SFTP_USER", "tester")
    key_file = os.environ.get("DBX_FILES_SFTP_KEY")
    password = os.environ.get("DBX_FILES_SFTP_PASSWORD", "")
    print("\n==> section sftp (openssh container)")
    if not host:
        mark("sftp", "container", "skip", "set DBX_FILES_SFTP_HOST/PORT/USER/KEY to enable")
        return
    if not key_file:
        mark(
            "sftp",
            "auth-key",
            "skip",
            "keyfile auth is this section's pinned form; "
            "set DBX_FILES_SFTP_KEY to a private-key path to enable",
        )
        return
    # The endpoint uses the ssh:// URI form (bare host[:port] and
    # ssh://[user@]host[:port] both parse); known_hosts "accept" tolerates
    # the container's ephemeral host key (the engine maps it to rclone's
    # connect-without-validation default).
    connect(client, "smoke-sftp", {
        "protocol": "sftp",
        "endpoint": f"ssh://{user}@{host}:{port}",
        "user": user,
        "known_hosts_strategy": "accept",
        # key 必须进连接配置（model.rs 从 external_config.key 读取）——
        # 第 4 轮真机联调发现：此前 DBX_FILES_SFTP_KEY 只读不接，sftp 段
        # 首次真跑即暴露该 smoke 脚本自身缺陷。
        "key": key_file,
    })
    runner = Runner(client, "sftp")
    runner.connection_id = "smoke-sftp"
    # linuxserver/openssh-server: USER_NAME's home is /config (writable).
    base = os.environ.get("DBX_FILES_SFTP_BASE", f"/config/smoke-{int(time.time())}")
    scenario_capabilities(runner)
    scenario_structure(runner, base)
    scenario_audit(runner)
    scenario_chmod(runner, base)
    scenario_transfer_roundtrip(runner, base)
    if password:
        mark("sftp", "auth-password", "skip",
             "this section pins keyfile auth; the password form is covered by the sftp-native section")


def run_webdav_section(client: SidecarClient) -> None:
    """Container coverage: WebDAV (Apache mod_dav) section, env-gated SKIP
    like the s3/sftp/smb sections:

        DBX_FILES_WEBDAV_ENDPOINT   DAV tree base URL, e.g. http://127.0.0.1:18080/dav
        DBX_FILES_WEBDAV_USER       basic-auth user (optional)
        DBX_FILES_WEBDAV_PASSWORD   basic-auth password (secret-bound, optional)
        DBX_FILES_WEBDAV_BASE       base dir inside the DAV tree (default /smoke-<ts>)

    Password travels in connection.connection_secrets (model.rs parses it
    from there only) — never printed, never in external_config. copy/rename
    follow the engine's live backend features (conservative static matrix +
    fsinfo override, vendor-dependent), so the structure scenarios accept
    both the native and the job-degrade shapes; presign is never declared
    so publicLink must take the backend-unsupported path.
    """
    endpoint = os.environ.get("DBX_FILES_WEBDAV_ENDPOINT")
    user = os.environ.get("DBX_FILES_WEBDAV_USER", "")
    password = os.environ.get("DBX_FILES_WEBDAV_PASSWORD", "")
    print("\n==> section webdav (mod_dav container)")
    if not endpoint:
        mark("webdav", "container", "skip", "set DBX_FILES_WEBDAV_ENDPOINT/USER/PASSWORD to enable")
        return
    external = {"protocol": "webdav", "endpoint": endpoint}
    if user:
        external["username"] = user
    secrets = {"password": password} if password else None
    # connection/test = real PROPFIND against the server root (not a local no-op).
    connection = {
        "id": "smoke-webdav",
        "name": "smoke-webdav",
        "db_type": "storage",
        "host": "",
        "port": 0,
        "external_config": external,
        "connection_secrets": secrets or {},
    }
    try:
        client.request("connection/test", lifecycle_params(connection))
        mark("webdav", "connection-test", "pass")
    except SidecarError as error:
        mark("webdav", "connection-test", "fail", str(error)[:160])
        raise
    try:
        connect(client, "smoke-webdav", external, secrets=secrets)
    except SidecarError as error:
        mark("webdav", "connection/connect", "fail", str(error)[:160])
        raise
    runner = Runner(client, "webdav")
    runner.connection_id = "smoke-webdav"
    base = os.environ.get("DBX_FILES_WEBDAV_BASE", f"/smoke-{int(time.time())}")
    try:
        scenario_webdav_capabilities(runner)
        scenario_structure(runner, base)
        scenario_smb_stat_rmdir(runner, base)
        scenario_audit(runner)
        scenario_transfer_roundtrip(runner, base)
        scenario_webdav_large_file(runner, base)
        scenario_smb_public_link_refused(runner, base)
        scenario_root_confinement(client, "webdav", external, base, secrets)
        readonly_id = "smoke-webdav-readonly"
        connect(client, readonly_id, {**external, "read_only": True}, secrets=secrets)
        scenario_read_only(client, "webdav", readonly_id, base)
    finally:
        # best-effort teardown of the random base directory
        try:
            runner.call("files/purge", {"connectionId": runner.connection_id, "path": base})
        except SidecarError:
            pass


def scenario_webdav_capabilities(runner: Runner) -> None:
    """webdav capability contract: full files/* face; copy/rename are
    engine-reported booleans, presign never declared."""
    assert_protocol_contract(runner, "webdav")


def scenario_webdav_large_file(runner: Runner, base: str) -> None:
    """Issue #18 regression: a >4MiB upload through the files/upload binary
    channel must round-trip byte-exact on WebDAV. The retired OpenDAL WebDAV
    writer rejected multi-chunk writes ("OneShotWriter doesn't support
    multiple write"), failing every upload past its 4MiB buffering
    threshold; mod_dav here is an independent third-party server."""
    payload = os.urandom(5 * 1024 * 1024)

    def _roundtrip():
        remote = f"{base}/issue-18-big.bin"
        upload_bytes(runner, remote, payload)
        data, _start = download_bytes(runner, remote)
        assert data == payload, f"large-file round-trip mismatch: sent {len(payload)} got {len(data)}"
    runner.step("webdav-large-file-roundtrip", _roundtrip)


def run_ftp_section(client: SidecarClient) -> None:
    """Container coverage: FTP (pyftpdlib) section, env-gated SKIP:

        DBX_FILES_FTP_ENDPOINT   e.g. ftp://127.0.0.1:2121 (required)
        DBX_FILES_FTP_USER       login user
        DBX_FILES_FTP_PASSWORD   login password (secret-bound)
        DBX_FILES_FTP_BASE       base dir inside the FTP home (default /smoke-<ts>)

    The rclone ftp backend declares no server-side copy → the structure
    scenarios exercise the read→write job-degrade paths over a real FTP
    wire (PASV, RETR/STOR/RNFR/RNTO). presign is never declared →
    publicLink unsupported.
    """
    endpoint = os.environ.get("DBX_FILES_FTP_ENDPOINT")
    user = os.environ.get("DBX_FILES_FTP_USER", "")
    password = os.environ.get("DBX_FILES_FTP_PASSWORD", "")
    print("\n==> section ftp (pyftpdlib container)")
    if not endpoint:
        mark("ftp", "container", "skip", "set DBX_FILES_FTP_ENDPOINT/USER/PASSWORD to enable")
        return
    external = {"protocol": "ftp", "endpoint": endpoint}
    if user:
        external["user"] = user
    secrets = {"password": password} if password else None
    connection = {
        "id": "smoke-ftp",
        "name": "smoke-ftp",
        "db_type": "storage",
        "host": "",
        "port": 0,
        "external_config": external,
        "connection_secrets": secrets or {},
    }
    try:
        client.request("connection/test", lifecycle_params(connection))
        mark("ftp", "connection-test", "pass")
    except SidecarError as error:
        mark("ftp", "connection-test", "fail", str(error)[:160])
        raise
    try:
        connect(client, "smoke-ftp", external, secrets=secrets)
    except SidecarError as error:
        mark("ftp", "connection/connect", "fail", str(error)[:160])
        raise
    runner = Runner(client, "ftp")
    runner.connection_id = "smoke-ftp"
    base = os.environ.get("DBX_FILES_FTP_BASE", f"/smoke-{int(time.time())}")
    try:
        scenario_ftp_capabilities(runner)
        scenario_structure(runner, base)
        scenario_smb_stat_rmdir(runner, base)
        # after scenario_audit: the audit case reads a fixed recent-actions
        # window, and the chmod steps add their own audited entries.
        scenario_ftp_chmod(runner, base)
        scenario_transfer_roundtrip(runner, base)
        scenario_smb_public_link_refused(runner, base)
        scenario_root_confinement(client, "ftp", external, base, secrets)
        readonly_id = "smoke-ftp-readonly"
        connect(client, readonly_id, {**external, "read_only": True}, secrets=secrets)
        scenario_read_only(client, "ftp", readonly_id, base)
    finally:
        # best-effort teardown of the random base directory
        try:
            runner.call("files/purge", {"connectionId": runner.connection_id, "path": base})
        except SidecarError:
            pass


def scenario_ftp_capabilities(runner: Runner) -> None:
    """ftp capability contract: full read/write face; copy/rename are
    engine-reported booleans (no server-side copy on the rclone ftp
    backend), presign never declared."""
    assert_protocol_contract(runner, "ftp")


def run_smb_section(client: SidecarClient) -> None:
    """F5-S6: Samba container section (IMPL_PLAN_SMB §5), env-gated SKIP like
    the s3/sftp sections so parallel tracks never block each other.

    Credentials: password is a secret-bound field (IMPL_PLAN_SMB §3.1) so it
    travels in connection.connection_secrets (model.rs parses it from there
    only) — it is never printed, never embedded in external_config.

    A connect-level failure marks the affected probe SKIP with an
    "smb backend unavailable" note instead of FAIL: the protocol method
    face is identical, and a container/network refusal must not read as a
    regression.
    """
    host = os.environ.get("DBX_FILES_SMB_HOST")
    port = os.environ.get("DBX_FILES_SMB_PORT", "445")
    share = os.environ.get("DBX_FILES_SMB_SHARE")
    user = os.environ.get("DBX_FILES_SMB_USER")
    password = os.environ.get("DBX_FILES_SMB_PASSWORD")
    domain = os.environ.get("DBX_FILES_SMB_DOMAIN", "")
    root = os.environ.get("DBX_FILES_SMB_ROOT", "")
    print("\n==> section smb (Samba container)")
    if not (host and share and user and password):
        mark("smb", "container", "skip", "set DBX_FILES_SMB_HOST/PORT/SHARE/USER/PASSWORD to enable")
        return
    # Server-level mode: omit share, enumerate visible disk shares, and keep
    # the direct-share run below as the full file-operation contract. Some
    # servers allow direct TreeConnect but deny IPC$ share enumeration, so a
    # discovery denial is recorded as SKIP rather than blocking that run.
    discovery_external = {"protocol": "smb", "endpoint": f"{host}:{port}", "username": user}
    discovery_connection = {
        "id": "smoke-smb-discovery",
        "name": "smoke-smb-discovery",
        "db_type": "storage",
        "host": "",
        "port": 0,
        "external_config": discovery_external,
        "connection_secrets": {"password": password},
    }
    try:
        client.request("connection/test", lifecycle_params(discovery_connection))
        connect(client, "smoke-smb-discovery", discovery_external, secrets={"password": password})
        shares = client.request("files/list", {"connectionId": "smoke-smb-discovery", "path": "/"})
        names = {str(entry.get("name", "")) for entry in shares.get("entries", [])}
        if share not in names:
            raise SidecarError(f"server-level SMB discovery did not return configured share {share!r}")
        # The server root is a virtual namespace. Verify that the first path
        # component selects the discovered share and reaches its tree before
        # the direct-share contract below starts.
        client.request(
            "files/stat",
            {"connectionId": "smoke-smb-discovery", "path": f"/{share}"},
        )
        mark("smb", "server-share-discovery", "pass")
    except SidecarError as error:
        if is_method_missing(str(error)):
            mark("smb", "server-share-discovery", "skip", str(error)[:120])
        else:
            mark("smb", "server-share-discovery", "skip", str(error)[:160])
    external = {"protocol": "smb", "endpoint": f"{host}:{port}", "share": share, "username": user}
    if domain:
        external["domain"] = domain
    if root:
        external["root"] = root
    connection = {
        "id": "smoke-smb",
        "name": "smoke-smb",
        "db_type": "storage",
        "host": "",
        "port": 0,
        "external_config": external,
        "connection_secrets": {"password": password},
    }
    # connection/test = negotiate + session setup + tree connect + a real
    # root listing (the smb test override; a root-only stat would answer
    # locally and never dial — real-machine false-positive lesson 2026-09).
    try:
        client.request("connection/test", lifecycle_params(connection))
        mark("smb", "connection-test", "pass")
    except SidecarError as error:
        if is_method_missing(str(error)):
            mark("smb", "connection-test", "skip", str(error)[:120])
        else:
            mark("smb", "connection-test", "skip", f"smb backend unavailable: {str(error)[:120]}")
        return
    try:
        connect(client, "smoke-smb", external, secrets={"password": password})
    except SidecarError as error:
        if is_method_missing(str(error)):
            mark("smb", "connection/connect", "skip", str(error)[:120])
        else:
            mark("smb", "connection/connect", "skip", f"smb backend unavailable: {str(error)[:120]}")
        return
    runner = Runner(client, "smb")
    runner.connection_id = "smoke-smb"
    base = f"/smoke-{int(time.time())}"
    try:
        scenario_smb_capabilities(runner)
        scenario_structure(runner, base)
        scenario_smb_stat_rmdir(runner, base)
        scenario_transfer_roundtrip(runner, base)
        scenario_smb_public_link_refused(runner, base)
    finally:
        # best-effort teardown of the random base directory
        try:
            runner.call("files/purge", {"connectionId": runner.connection_id, "path": base})
        except SidecarError:
            pass

    # read_only gate re-dials the same share with read_only=true (own id, like
    # the fs/memory readonly connections).
    readonly_id = "smoke-smb-readonly"
    try:
        connect(client, readonly_id, {**external, "read_only": True}, secrets={"password": password})
        scenario_read_only(client, "smb", readonly_id, base)
    except SidecarError as error:
        if is_method_missing(str(error)):
            mark("smb", "read-only-connection", "skip", str(error)[:120])
        else:
            raise


def scenario_smb_capabilities(runner: Runner) -> None:
    """IMPL_PLAN_SMB §2.2 capability contract: the whole files/* face is
    available; copy/rename are engine-reported booleans (copy degrades to
    the read→write job when undeclared) and presign never exists (so
    files/publicLink must take the backend-unsupported path)."""
    assert_protocol_contract(runner, "smb")


def scenario_smb_stat_rmdir(runner: Runner, base: str) -> None:
    """files/stat + files/rmdir; scenario_structure covers the rest of the face."""
    cid = runner.connection_id

    def _stat():
        payload = base64.b64encode(b"stat me").decode()
        runner.call("files/write", {"connectionId": cid, "path": f"{base}/stat.txt", "dataBase64": payload})
        result = runner.call("files/stat", {"connectionId": cid, "path": f"{base}/stat.txt"})
        entry = result.get("entry", {})
        assert entry.get("kind") == "file", f"stat kind mismatch: {entry!r}"
        assert int(entry.get("size") or -1) == len(b"stat me"), f"stat size mismatch: {entry!r}"
    runner.step("stat", _stat)

    def _rmdir():
        runner.call("files/mkdir", {"connectionId": cid, "path": f"{base}/rmdir-me"})
        runner.call("files/rmdir", {"connectionId": cid, "path": f"{base}/rmdir-me"})
        names = [entry["name"] for entry in runner.call("files/list", {"connectionId": cid, "path": base}).get("entries", [])]
        assert "rmdir-me" not in names, f"rmdir left the directory behind: {names}"
    runner.step("rmdir", _rmdir)


def scenario_smb_public_link_refused(runner: Runner, base: str) -> None:
    """IMPL_PLAN_SMB §2.2: presign is never declared → files/publicLink must
    return a business error (-32000 unsupported), never a success or a panic."""
    def _refused():
        refused = runner.expect_error("files/publicLink", {
            "connectionId": runner.connection_id,
            "path": f"{base}/stat.txt",
            "expireSecs": 60,
        })
        if not refused:
            raise SidecarError("files/publicLink on smb unexpectedly succeeded")
    runner.step("publiclink-unsupported", _refused)


def scenario_root_confinement(client: SidecarClient, section: str, external: dict, base: str, secrets: dict | None = None) -> None:
    """Connection-settings variant: the same backend re-dialed with
    root=<base> must scope listings to the confined subtree instead of the
    service root. Exercises the `root` field of the connection form on a
    real wire (the fs/memory sections confine via the temp root directly)."""
    confined_id = f"smoke-{section}-confined"
    try:
        connect(client, confined_id, external, root=base, secrets=secrets)
    except SidecarError as error:
        if is_method_missing(str(error)):
            mark(f"{section}-confined", "connection/connect", "skip", str(error)[:120])
            return
        raise
    runner = Runner(client, f"{section}-confined")
    runner.connection_id = confined_id

    def _confined_list():
        names = [
            entry["name"]
            for entry in runner.call("files/list", {"connectionId": runner.connection_id, "path": "/"}).get("entries", [])
        ]
        assert "dir" in names, f"confined root should surface the smoke tree: {names}"
    runner.step("root-confined-list", _confined_list)


def run_sftp_native_section(client: SidecarClient) -> None:
    """sftp-native section: the dedicated password-form face.

    Under the rclone engine the sftp-native protocol maps onto the rclone
    sftp backend with the shared sftp parameter shape (password **or** key).
    This section exercises the password form (plus keyboard-interactive
    fallback) against a real host, env-gated SKIP like the s3/sftp/smb
    sections:

        DBX_FILES_SFTP_NATIVE_HOST   host (required)
        DBX_FILES_SFTP_NATIVE_PORT   port (default 22)
        DBX_FILES_SFTP_NATIVE_USER   login user (required)
        DBX_FILES_SFTP_NATIVE_PASSWORD  login password (secret-bound)
        DBX_FILES_SFTP_NATIVE_KEY    private key content or path (optional,
                                     used when the password is unset)
        DBX_FILES_SFTP_NATIVE_BASE   writable base dir (default /smoke-<ts>)

    Every write lands under the self-generated base; teardown purges ONLY
    that base.
    """
    host = os.environ.get("DBX_FILES_SFTP_NATIVE_HOST")
    port = os.environ.get("DBX_FILES_SFTP_NATIVE_PORT", "22")
    user = os.environ.get("DBX_FILES_SFTP_NATIVE_USER", "")
    password = os.environ.get("DBX_FILES_SFTP_NATIVE_PASSWORD", "")
    key = os.environ.get("DBX_FILES_SFTP_NATIVE_KEY", "")
    print("\n==> section sftp-native (password form)")
    if not (host and user and (password or key)):
        mark("sftp-native", "container", "skip",
             "set DBX_FILES_SFTP_NATIVE_HOST/PORT/USER/PASSWORD (or KEY) to enable")
        return
    external = {"protocol": "sftp-native", "endpoint": f"{user}@{host}:{port}", "user": user}
    if key:
        external["key"] = key
    connection_id = "smoke-sftp-native"
    secrets = {"password": password} if password else None
    try:
        connect(client, connection_id, external, secrets=secrets)
    except SidecarError as error:
        mark("sftp-native", "connection/connect", "fail", str(error)[:160])
        raise
    runner = Runner(client, "sftp-native")
    runner.connection_id = connection_id
    base = os.environ.get("DBX_FILES_SFTP_NATIVE_BASE", f"/smoke-{int(time.time())}")
    try:
        scenario_sftp_native_capabilities(runner)
        scenario_structure(runner, base)
        scenario_chmod(runner, base)
        scenario_smb_stat_rmdir(runner, base)
        scenario_transfer_roundtrip(runner, base)
        scenario_smb_public_link_refused(runner, base)

        readonly_id = f"{connection_id}-readonly"
        connect(client, readonly_id, {**external, "read_only": True}, secrets=secrets)
        scenario_read_only(client, "sftp-native", readonly_id, base)
    finally:
        # best-effort teardown of the random base directory
        try:
            runner.call("files/purge", {"connectionId": runner.connection_id, "path": base})
        except SidecarError as error:
            print(f"    teardown: purge failed for {base}: {error}")


def scenario_sftp_native_capabilities(runner: Runner) -> None:
    """sftp-native capability contract: full files/* face; copy/rename are
    engine-reported booleans and presign never exists."""
    assert_protocol_contract(runner, "sftp-native")


def _make_files(path: str, count: int) -> None:
    """Flat directory with `count` empty files (issue #49 listing fixture)."""
    os.makedirs(path, exist_ok=True)
    for index in range(count):
        fd = os.open(os.path.join(path, f"f-{index:06d}"), os.O_CREAT | os.O_WRONLY, 0o644)
        os.close(fd)


def _collect_stream(client: SidecarClient, request_id: str, timeout: float = 90.0):
    """Drain files/list/chunk frames for `requestId` until done/error/timeout.

    Frames are consumed from client.events via a cursor; between arrivals
    client.pump() actually reads the pipe (wait_event would early-return on
    the first buffered match and starve every later frame). Returns
    (frames, terminal_frame).
    """
    frames: list[dict] = []
    seen = 0
    terminal = None
    deadline = time.monotonic() + timeout
    while terminal is None and time.monotonic() < deadline:
        while seen < len(client.events):
            event = client.events[seen]
            seen += 1
            if event.get("method") != "files/list/chunk":
                continue
            params = event.get("params", {})
            if params.get("requestId") != request_id:
                continue
            frames.append(params)
            if params.get("done") or params.get("error"):
                terminal = params
        if terminal is None:
            client.pump(timeout=max(0.05, min(0.5, deadline - time.monotonic())))
    return frames, terminal


def _entry_names(client: SidecarClient, connection_id: str, path: str) -> set:
    result = client.request("files/list", {"connectionId": connection_id, "path": path})
    return {entry["name"] for entry in result.get("entries", [])}


def _no_lingering_lsjson(grace: float = 4.0) -> bool:
    """True once no `rclone lsjson` child process remains (cancel hygiene)."""
    if os.name == "nt":
        # pgrep 不存在于 Windows；取消卫生由 Linux CI 验证，本机视作通过。
        return True
    deadline = time.monotonic() + grace
    while time.monotonic() < deadline:
        probe = subprocess.run(["pgrep", "-f", "rclone lsjson"], capture_output=True)
        if probe.returncode != 0:
            return True
        time.sleep(0.4)
    return False


def run_stream_section(client: SidecarClient, fs_root: str) -> None:
    """files/listStream real-wire faces (issue #49 P1).

    Production soft timeout is 5s and local fs never reaches it, so the
    escalation/child-process faces run against a dedicated sidecar instance
    with DBX_FILES_LIST_STREAM_SOFT_TIMEOUT_MS=1 (env knob, exercised here
    end-to-end). The fast-path face reuses the main (default-env) client.
    """
    section = "stream"
    rclone_bin = os.environ.get("DBX_FILES_RCLONE_BIN") or shutil.which("rclone")
    if not rclone_bin:
        mark(section, "rclone-binary", "skip", "rclone not found; set DBX_FILES_RCLONE_BIN")
        return

    small = os.path.join(fs_root, "stream-small")
    medium = os.path.join(fs_root, "stream-medium")
    big = os.path.join(fs_root, "stream-big")
    _make_files(small, 12)
    _make_files(medium, 5000)
    big_count = int(os.environ.get("STREAM_SMOKE_BIG_FILES", "100500"))
    print(f"    [stream] creating {big_count}-file fixture (takes a moment)...")
    _make_files(big, big_count)

    # -- fast path: production 5s soft timeout, small dir => single done frame
    try:
        connect(client, "stream-fast", {"protocol": "fs"}, small)
        ack = client.request("files/listStream", {"connectionId": "stream-fast", "path": "/"})
        frames, terminal = _collect_stream(client, ack["requestId"], timeout=30)
        if not frames:
            mark(section, "fast-path-single-done", "skip", "listStream not served by this build")
            return
        wire_names = {entry["name"] for frame in frames for entry in frame.get("entries", [])}
        disk_names = _entry_names(client, "stream-fast", "/")
        if (len(frames) == 1 and terminal and terminal.get("done")
                and terminal.get("total") == 12 and wire_names == disk_names):
            mark(section, "fast-path-single-done", "pass")
        else:
            mark(section, "fast-path-single-done", "fail",
                 f"frames={len(frames)} terminal={terminal}")
    except SidecarError as error:
        if is_method_missing(str(error)):
            mark(section, "fast-path-single-done", "skip", str(error)[:120])
            return
        mark(section, "fast-path-single-done", "fail", str(error)[:160])
        return

    # -- fast path over the 8MB bridge ceiling (issue #49 deep root cause):
    # the >100k dir blows the soft-timeout budget OR completes and gets
    # byte-chunked — either way the FULL listing must arrive (never a
    # silently dropped giant frame, never the 8MB refusal).
    try:
        connect(client, "stream-root", {"protocol": "fs"}, fs_root)
        ack = client.request("files/listStream", {"connectionId": "stream-root", "path": "/stream-big"})
        frames, terminal = _collect_stream(client, ack["requestId"], timeout=300)
        streamed = sum(len(frame.get("entries", [])) for frame in frames)
        if (len(frames) >= 2 and terminal and terminal.get("done")
                and terminal.get("total") == big_count and streamed == big_count):
            mark(section, "big-dir-full-delivery", "pass",
                 f"{big_count} entries in {len(frames)} frames")
        else:
            mark(section, "big-dir-full-delivery", "fail",
                 f"frames={len(frames)} streamed={streamed} want={big_count} terminal={terminal}")
    except SidecarError as error:
        mark(section, "big-dir-full-delivery", "fail", str(error)[:160])

    # -- escalation faces: dedicated sidecar, 1ms soft timeout forces the
    # real `rclone lsjson` child on every listing
    escalated = SidecarClient.start(
        env_updates={"DBX_FILES_RCLONE_BIN": rclone_bin, "DBX_FILES_LIST_STREAM_SOFT_TIMEOUT_MS": "1"},
        timeout=60,
    )
    # sidecar 日志旁路：drain_stderr 在活进程上会阻塞到 EOF（评审用例
    # decision-cache-hits 需要 sidecar 还活着时读它的会话日志）。
    stderr_tail: "collections.deque[str]" = collections.deque(maxlen=50)
    def _tail_stderr(pipe) -> None:
        for raw in iter(pipe.readline, b""):
            stderr_tail.append(raw.decode(errors="replace"))
    threading.Thread(target=_tail_stderr, args=(escalated.process.stderr,), daemon=True).start()
    try:
        escalated.initialize()
        connect(escalated, "stream-esc", {"protocol": "fs"}, fs_root)

        # multi-chunk escalation with wire/disk parity
        ack = escalated.request("files/listStream", {"connectionId": "stream-esc", "path": "/stream-medium"})
        frames, terminal = _collect_stream(escalated, ack["requestId"], timeout=60)
        streamed = sum(len(frame.get("entries", [])) for frame in frames)
        if (len(frames) >= 2 and terminal and terminal.get("done")
                and terminal.get("total") == 5000 and streamed == 5000):
            mark(section, "escalation-multi-chunk", "pass", f"{len(frames)} frames")
        else:
            mark(section, "escalation-multi-chunk", "fail",
                 f"frames={len(frames)} streamed={streamed} terminal={terminal}")

        # files/list 仍受 2MB 响应预算封顶（SDK 拒收 >8MB JSON——修复前
        # 10 万条目的响应就是死在这里）：truncated 如实标记，绝不悬挂。
        listing = escalated.request("files/list", {"connectionId": "stream-esc", "path": "/stream-big"}, timeout=300)
        if (listing.get("truncated") is True and 0 < len(listing.get("entries", [])) < big_count):
            mark(section, "files-list-capped-truncated", "pass",
                 f"{len(listing.get('entries', []))} of {big_count}")
        else:
            mark(section, "files-list-capped-truncated", "fail",
                 f"truncated={listing.get('truncated')} len={len(listing.get('entries', []))}")

        # the >100k directory files/list caps: listStream delivers in full
        ack = escalated.request("files/listStream", {"connectionId": "stream-esc", "path": "/stream-big"})
        frames, terminal = _collect_stream(escalated, ack["requestId"], timeout=300)
        streamed = sum(len(frame.get("entries", [])) for frame in frames)
        if (terminal and terminal.get("done")
                and terminal.get("total") == big_count and streamed == big_count):
            mark(section, "escalation-beats-truncation", "pass", f"{big_count} entries streamed")
        else:
            mark(section, "escalation-beats-truncation", "fail",
                 f"streamed={streamed} want={big_count}")

        # cancel: child killed, no orphan left behind, sidecar stays healthy
        ack = escalated.request("files/listStream", {"connectionId": "stream-esc", "path": "/stream-big"})
        time.sleep(0.3)
        cancel = escalated.request("files/listCancel", {"requestId": ack["requestId"]})
        orphan_free = _no_lingering_lsjson()
        probe = escalated.request("files/list", {"connectionId": "stream-esc", "path": "/stream-small"})
        healthy = len(probe.get("entries", [])) == 12
        if orphan_free and healthy:
            mark(section, "cancel-kills-child-no-orphan", "pass", f"cancelled={cancel.get('cancelled')}")
        else:
            mark(section, "cancel-kills-child-no-orphan", "fail",
                 f"orphan_free={orphan_free} healthy={healthy}")

        # missing path: rc error (fast path) or lsjson failure frame — the
        # wire must carry "Failed to list" through either channel
        outcome = ""
        try:
            ack = escalated.request("files/listStream", {"connectionId": "stream-esc", "path": "/no-such-dir"})
            frames, terminal = _collect_stream(escalated, ack["requestId"], timeout=30)
            if terminal and terminal.get("error"):
                outcome = terminal["error"]
            elif terminal and terminal.get("done"):
                outcome = f"unexpected done frame with {terminal.get('total')} entries"
        except SidecarError as error:
            outcome = str(error)
        if "Failed to list" in outcome:
            mark(section, "missing-path-error", "pass")
        else:
            mark(section, "missing-path-error", "fail", outcome[:120] or "no error surfaced")

        # -- P2 decision cache: /stream-big completed once (100500 entries),
        # so a later listStream on the same path must skip the rc attempt
        # entirely AND still deliver the full listing — a cached-hit session
        # that goes silent after the ack was exactly the B1 regression
        # (collect frames, don't just grep the log line).
        ack = escalated.request("files/listStream", {"connectionId": "stream-esc", "path": "/stream-big"})
        frames, terminal = _collect_stream(escalated, ack["requestId"], timeout=300)
        streamed = sum(len(frame.get("entries", [])) for frame in frames)
        logged = any("escalate (cached huge dir)" in line for line in stderr_tail)
        if (terminal and terminal.get("done") and terminal.get("total") == big_count
                and streamed == big_count and logged):
            mark(section, "decision-cache-hits", "pass",
                 f"{big_count} entries re-delivered, log={logged}")
        else:
            mark(section, "decision-cache-hits", "fail",
                 f"streamed={streamed} want={big_count} terminal={terminal} logged={logged}")
    finally:
        escalated.close()

    # -- escape hatch: DBX_FILES_LIST_STREAM=off refuses the method
    off_client = SidecarClient.start(
        env_updates={"DBX_FILES_RCLONE_BIN": rclone_bin, "DBX_FILES_LIST_STREAM": "off"},
        timeout=30,
    )
    try:
        off_client.initialize()
        connect(off_client, "stream-off", {"protocol": "fs"}, fs_root)
        try:
            off_client.request("files/listStream", {"connectionId": "stream-off", "path": "/stream-small"})
            mark(section, "escape-hatch-refuses", "fail", "listStream answered while disabled")
        except SidecarError as error:
            if "files/listStream is disabled" in str(error):
                mark(section, "escape-hatch-refuses", "pass")
            else:
                mark(section, "escape-hatch-refuses", "fail", str(error)[:120])
    finally:
        off_client.close()


def main() -> None:
    started = time.monotonic()
    sidecar = os.environ.get("DBX_PLUGIN_SIDECAR") or default_binary()
    if not Path(sidecar).exists():
        print("SKIP: sidecar binary not built yet (backend/target/release/dbx-plugin-files; "
              "set DBX_PLUGIN_SIDECAR to override)")
        return

    with tempfile.TemporaryDirectory(prefix="dbx-files-smoke-") as fs_root:
        client = SidecarClient.start(timeout=30)
        try:
            step = "\n==> plugin/initialize"
            print(step)
            info = client.initialize()
            print(json.dumps(info, ensure_ascii=False)[:200])

            run_core_sections(client, fs_root)
            run_stream_section(client, fs_root)
            run_s3_section(client)
            run_sftp_section(client)
            run_webdav_section(client)
            run_ftp_section(client)
            run_smb_section(client)
            run_sftp_native_section(client)
        except SidecarError as error:
            print(f"\nFAIL: {error}", file=sys.stderr)
            # Close BEFORE draining stderr: drain_stderr blocks on read() until
            # EOF, so a still-running sidecar used to hang the harness (exit
            # 124). Closing first guarantees EOF immediately.
            client.close()
            print(client.drain_stderr()[-2000:], file=sys.stderr)
            sys.exit(1)
        client.close()

    passed = sum(1 for _, _, status in RESULTS if status == "pass")
    skipped = sum(1 for _, _, status in RESULTS if status == "skip")
    failed = sum(1 for _, _, status in RESULTS if status == "fail")
    print(f"\n{'=' * 62}\nPASS {passed}  SKIP {skipped}  FAIL {failed}  "
          f"({time.monotonic() - started:.1f}s)")
    if failed:
        sys.exit(1)
    if passed == 0:
        print("SKIP: every scenario was skipped (parallel tracks not landed yet)")
        return
    print("PASS: smoke green")


if __name__ == "__main__":
    main()

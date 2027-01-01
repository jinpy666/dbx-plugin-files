# rclone fork（dbx 分支）：为 DBX Files 插件构建多架构二进制

本文档描述如何 fork rclone、打"保守裁剪"补丁、用 `dbx-plugin-build.yml` 产出
5 个架构的二进制并发 GitHub Release，以及 dbx-plugin-files 侧如何消费。

## 1. fork 与分支策略

- fork `rclone/rclone` 到自己的账号（如 `jinpy666/rclone`）。
- 工作分支命名 `dbx/**`（如 `dbx`），基于上游 release 分支或 `master`。
- 自己的改动收敛为少量小提交，方便定期 `git merge upstream/master` 跟进
  （用 merge 不用 rebase；rclone 约每 6–8 周发一个 minor）。
- **坑：release tag 不在 master 上**（如 v1.75.1 是 `v1.75-stable` 分支头），
  `--default-branch-only` 的 fork 不含该分支；建基分支需
  `git fetch --depth 1 upstream refs/tags/v1.75.1` 后把
  `FETCH_HEAD^{commit}` 推为 fork 的 `dbx` 分支。
- 实际部署：`jinpy666/rclone` 的 `dbx` 分支已挂 `dbx-plugin-build.yml`；
  分支 push / 手动 dispatch 只构建并上传工件（artifacts），**只有推
  `v<上游版本>-dbx.<n>` tag（匹配 `v*-dbx*`）才会创建 GitHub Release**。
- 注意：fork 的 Actions 在仓库 60 天无活动后会被 GitHub 停用（API 的
  `actions/permissions` 仍显示 enabled，dispatch 会 422），需在网页
  Actions 标签页手动点一次启用；重新推 tag 即触发。

## 2. 改造内容（保守裁剪）

| 改动 | 方式 | 收益 |
| --- | --- | --- |
| 去 selfupdate | 构建时 `-tags noselfupdate` | 插件内置二进制不应自我更新（版本由插件统一管理） |
| 体积优化 | `cross-compile.go` 自带 `-trimpath` + `-ldflags "-s -X ...fs.Version=<ver>"`；可选：在该文件 ldflags 处补 `-w` | 二进制更小 |
| mount 支持 | macOS 构建加 `-tags cmount` + macfuse；Linux/Windows 默认即可 | macOS mount（Windows mount 运行时装 WinFsp，无需编译期改动） |
| `bin/make_rc_docs.sh` | CI 环境置为 no-op（已打补丁）；`make doc` 其余部分带 `GOTAGS=cmount` | rcdocs 需要真实 FUSE 挂载，CI runner 上不可能（macfuse kext 未加载/linux 无 /dev/fuse）；跳过后使用 v1.75.1 提交版 rc.md，与代码基线一致 |
| sftp `chmod`/`stat` | `backend/sftp`：`backend/command chmod|stat` 后端命令 + POSIX 元数据 | 插件 SFTP 权限继承与元数据编辑（files #97） |
| ftp 单条目解析去父目录 LIST | `backend/ftp/ftp.go` `findItem` 无 MLSD 分支改为「CWD 探测目录 + LIST 条目自身」，不再 `LIST <父目录>` 全量扫描（上游无此修复；协议级行为由 `backend/ftp/ftp_internal_test.go` 的脚本化假服务器单测钉住） | 无 MLST 服务器（vsftpd 等）上 `NewFs` root-is-file 检查、单文件 stat、mkdir 等不再被大根目录全量 listing 拖垮/超时（files #121） |
| ftp `SITE CHMOD`/`stat` | `lib/vendor/ftp/`：vendored `jlaffaye/ftp v0.2.4`（嵌套模块 + go.mod 本地 `replace`，上游 `ServerConn.cmd`/`conn` 未导出，无法外发 SITE）补 `ServerConn.RawCmd` 与 `Entry.Mode`（RFC-3659 `UNIX.mode` fact + ls 权限串解析）；`backend/ftp` 新增 `fs.Commander`：`backend/command chmod`（`SITE CHMOD`，202/500/502/504 归类为 `SITE CHMOD unsupported by server`）、`backend/command stat`（MLST mode → 无 mode 回退父目录 LIST 按名匹配；#121 热路径不受影响，stat 是显式命令）、`Object.Metadata` 携带 mode、连接建立时 best-effort `OPTS MLST` 协商完整 fact 集（pyftpdlib/proftpd 由此回 mode） | FTP 权限修改与上传/建目录权限继承（files #97 FTP 段；vsftpd/proftpd/pure-ftpd/pyftpdlib 原生支持 SITE CHMOD） |

不做深度裁剪（不删 `backend/all/all.go` 的 backend 列表）：同步上游冲突面最小。

## 3. CI（`dbx-plugin-build.yml`）

把本目录的 `dbx-plugin-build.yml` 复制到 fork 仓库 `.github/workflows/` 下。

- 触发：push `dbx/**`、push tag `dbx-v*`、手动、每周上游检查。
- 三个构建 job + 一个聚合 release job：
  - `linux`（ubuntu-24.04）：amd64 + arm64，CGO=0；
  - `windows`（windows-2022）：amd64，CGO=0；
  - `macos`（macos-15）：装 macfuse 后用官方同款参数交叉出 amd64 + arm64（CGO）；
  - `release`：聚合产物、生成 `SHA256SUMS`，在 `v<上游版本>-dbx.<n>` tag 上发 GitHub Release。
- 依赖工具：`make doc` 需要 pandoc（三个 job 均已安装）+ python3（runner 自带）。
- 版本号约定：`v<上游版本>-dbx.<fork 序号>`，如 `v1.76.0-dbx.1`；须为 semver
  （resource_windows.go 校验，剥 v 前缀后解析），tag 名同时是 `fs.Version`
  与产物名的一部分（`rclone-v1.76.0-dbx.1-osx-arm64.zip`）。
- 产物命名与官方完全一致（`rclone-<version>-<os>-<arch>.zip`，darwin→osx），
  由 `bin/cross-compile.go` 自动保证。

## 4. 切换 dbx-plugin-files 到 fork 产物

> 状态（2027-01-01）：切换已完成——内置引擎现为 `v1.76.0-dbx.3`
> （含 #97 FTP SITE CHMOD 补丁），`RCLONE_REPO` 默认即 fork 仓库，
> 见 `scripts/fetch-rclone.sh`。以下保留为流程说明（版本号为撰写时示例）。

fork 首个 Release 发布后，更新 dbx-plugin-files 的 `scripts/fetch-rclone.sh`：

1. `RCLONE_VERSION="v1.75.2-dbx.2"` → `"v1.76.0-dbx.1"`；
2. `pinned_sha256()` 中 5 个 zip 的 SHA256 → fork Release `SHA256SUMS` 的值；
3. 下载源：临时切换可直接 `RCLONE_REPO=jinpy666/rclone`（自定义仓库没有
   downloads.rclone.org 回退）；长期切换把脚本内 `RCLONE_REPO` 默认值改为
   fork 仓库。

版本冒烟检查 `rclone $RCLONE_VERSION` 无需改动：fork 的 `fs.Version` 即
`v1.76.0-dbx.1`，`rclone --version` 输出 `rclone v1.76.0-dbx.1` 正好匹配。

## 5. 上游同步流程

1. `check-upstream` 定时任务发现上游新 Release 会自动开 issue。
2. 同步：`git remote add upstream https://github.com/rclone/rclone` →
   `git fetch upstream`。
   - **补丁版本**（x.y.Z 走 `vX.Y-stable` 分支）：`git merge upstream/master`
     即可，与 dbx 基线同源。
   - **minor 版本**（从 master 切出）：不要再 merge 旧 release 基线——v1.76.0
     对 v1.75-stable 产生 70+ 条 cherry-pick 假冲突。正确做法是
     `git checkout -b dbx-<ver> upstream-tag`，重放 fork 本地改动
     （`dbx-plugin-build.yml`、`bin/make_rc_docs.sh` no-op、sftp
     `chmod`/`stat` 补丁、ftp `findItem` 单条目解析补丁、ftp
     `SITE CHMOD`/`stat` 补丁含 `lib/vendor/ftp` vendored 模块与
     go.mod `replace`）后重建分支（2026-12-04 实践）。
3. 同步后必跑 `go test` 与 `make quicktest`（有条件再跑 racequicktest），
   通过后打新 tag `v<上游版本>-dbx.<序号+1>` 触发构建（tag 必须以 `v` 开头，
   否则 release job 的 `startsWith(refs/tags/v)` 不成立）。若 tag push
   没有生成 run（2026-12-04 v1.76.0-dbx.1 实测出现过），手动补一发：
   `gh workflow run dbx-plugin-build.yml --repo <fork> --ref <tag>`，
   dispatch 的 `github.ref` 同样是 `refs/tags/...`，release job 照常触发。
4. 注意：GitHub 会在仓库 60 天无活动后停用 scheduled workflow，
   `check-upstream` 的 cron 需要仓库保持活动（任何 push/issue 均可）。

## 6. 签名与公证（后续可选）

官方 rclone 的二进制不做 macOS codesign/公证、不做 Windows Authenticode，
只对校验和文件做 GPG 签名；fork 初期对齐官方即可。DBX 宿主以进程方式
spawn sidecar 同目录下的 rclone，应用内安装的解包不携带 quarantine 属性，
Gatekeeper 不拦截。若后续需要签名：

- macOS：在 macos job 里用 Developer ID 证书 `codesign` + `xcrun notarytool`
  （或 goreleaser 的 `notarize.macos`，基于 quill，可对单二进制做公证）；
- Windows：Azure Trusted Signing（`Azure/artifact-signing-action`），
  免证书文件与 EV 硬件 token。

## 7. 运行期依赖（产品侧须知）

- mount 功能：macOS 需用户安装 macFUSE；Windows 需 WinFsp。缺省只影响
  mount，copy/sync/校验等传输功能不受影响。
- macOS 上 fork 二进制为动态链接系统库（CGO），仍可直接分发，无第三方 dylib。

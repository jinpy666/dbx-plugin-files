#!/usr/bin/env bash
# files 插件容器化冒烟：MinIO（s3 段）+ OpenSSH（sftp 段 + sftp-native 密码段）
# + Samba（smb 段）+ Apache mod_dav（webdav 段）+ pyftpdlib（ftp 段），
# 消除 smoke SKIP——七种连接协议全部有真实容器覆盖。
#
# 设计（合规要点）：
# - 无任何硬编码凭据：MinIO root 凭据、Samba/WebDAV/FTP 测试账号密码、SFTP
#   密码全部运行时随机生成，仅存在于进程环境与临时 env 文件，跑完删除
#   （例外：MinIO 随机凭据以 rclone 连接字符串进入一次性建桶容器的 argv，
#   一次性随机值、容器 --rm 即焚，宿主 ps 可见性可接受）；
#   SFTP 私钥运行时生成于临时目录，公钥经容器创建时的 PUBLIC_KEY 环境变量
#   注入（P-FILES §3 合规复现路径，不做运行时 authorized_keys 写入）。
# - 不拼接 shell 字符串：建桶用 :s3, 连接字符串（URL 引号包裹）；WebDAV htpasswd 经
#   容器内 env 变量生成；所有可变值走 env/参数。
# - 镜像选型均需 arm64 可用（本仓开发机 Apple Silicon）：httpd:2.4-alpine、
#   python:3-alpine（pyftpdlib 运行时安装）、ghcr.io/servercontainers/samba、
#   linuxserver/openssh-server、bitnamilegacy/minio、rclone/rclone 全部多架构。
# - 一切容器 --rm + 脚本退出时 docker rm -f 兜底；已有同名测试容器会被替换
#   （本脚本历史运行创建的专用测试容器）。
# - docker 不可用时整体退出码 3（调用方按 SKIP 语义处理），不伪造通过。
#
# 用法：
#   scripts/container_smoke.sh              # 全流程：起容器 → smoke → 清理
#   scripts/container_smoke.sh --keep       # 调试：保留容器与密钥目录（打印路径）
set -euo pipefail
cd "$(dirname "$0")/.."

KEEP=0
[ "${1:-}" = "--keep" ] && KEEP=1

if ! command -v docker >/dev/null 2>&1; then
  echo "SKIP: docker not available" >&2
  exit 3
fi

TMPDIR_SMOKE="$(mktemp -d /tmp/dbx-files-smoke.XXXXXX)"
MINIO_PORT="${DBX_FILES_SMOKE_MINIO_PORT:-19000}"
SFTP_PORT="${DBX_FILES_SMOKE_SFTP_PORT:-2299}"
SMB_PORT="${DBX_FILES_SMOKE_SMB_PORT:-2445}"
WEBDAV_PORT="${DBX_FILES_SMOKE_WEBDAV_PORT:-18080}"
FTP_PORT="${DBX_FILES_SMOKE_FTP_PORT:-2121}"
FTP_PASV_MIN=30100
FTP_PASV_MAX=30109
MINIO_USER="dbxsmoke"
MINIO_PASSWORD="$(openssl rand -hex 24 2>/dev/null || head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')"
MINIO_BUCKET="dbx-files-smoke-$(date +%s)"
MINIO_BUCKET2="dbx-files-smoke2-$(date +%s)"
# rclone 工具镜像钉扎：与插件自带引擎同 minor（scripts/fetch-rclone.sh 的
# v1.76.0-dbx.3 上游即 1.76.0），升级改为有意的 bump——本脚本修的正是上游 tag 漂移事故
# （minio 401），工具链不再使用浮动 :latest。
RCLONE_IMAGE="rclone/rclone:1.76.0"
SFTP_USER="sftpuser"
SFTP_PASSWORD="$(openssl rand -hex 24 2>/dev/null || head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')"
SMB_USER="smoketest"
SMB_SHARE="smoke"
SMB_PASSWORD="$(openssl rand -hex 24 2>/dev/null || head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')"
WEBDAV_USER="webdavsmoke"
WEBDAV_PASSWORD="$(openssl rand -hex 24 2>/dev/null || head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')"
FTP_USER="ftpsmoke"
FTP_PASSWORD="$(openssl rand -hex 24 2>/dev/null || head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')"

cleanup() {
  if [ "$KEEP" = 1 ]; then
    echo "KEEP: containers left running; key dir: $TMPDIR_SMOKE"
    return
  fi
  docker rm -f dbx-files-minio-test dbx-files-sftp-test dbx-files-samba-test \
    dbx-files-webdav-test dbx-files-ftp-test >/dev/null 2>&1 || true
  # mod_dav 以容器内 daemon 用户写出的文件在 Linux 卷上保留其 uid，宿主用户
  # rm 会 Permission denied（2026-09-15 CI 实测把 job 拉爆）。清理是尽力而
  # 为：依次尝试宿主删除、免密 sudo（GH runner 可用），都失败只告警。
  rm -rf "$TMPDIR_SMOKE" 2>/dev/null \
    || sudo -n rm -rf "$TMPDIR_SMOKE" 2>/dev/null \
    || echo "WARN: could not fully remove ${TMPDIR_SMOKE} (container-owned files)" >&2
}
trap cleanup EXIT

# GitHub 托管 runner 的共享 IP 池常年被 Docker Hub 匿名限流（pull access
# denied / toomanyrequests）：先拉原镜像；失败则按序尝试备用引用（mirror.gcr.io
# 的 Docker Hub 缓存、各上游的官方镜像源）并打回原 tag，后续 docker run 直接
# 命中本地镜像不再联网。ghcr.io 源（servercontainers/samba）不经此路径。
ensure_image() {
  local image="$1"
  shift
  docker image inspect "$image" >/dev/null 2>&1 && return 0
  if docker pull "$image" >/dev/null 2>&1; then
    return 0
  fi
  local alt
  for alt in "$@"; do
    echo "  (docker hub pull failed for ${image}; trying ${alt})" >&2
    if docker pull "$alt" >/dev/null 2>&1; then
      docker tag "$alt" "$image"
      return 0
    fi
  done
  echo "FAIL: cannot pull ${image} from Docker Hub or any fallback" >&2
  return 1
}

# 一次性 SFTP 密钥对（ed25519，仅存在于临时目录）
ssh-keygen -t ed25519 -N "" -f "$TMPDIR_SMOKE/smoke_key" -C dbx-files-smoke >/dev/null

echo "==> starting MinIO (:${MINIO_PORT})"
# MinIO 社区版 2025-09-07 后停止发布预编译镜像：docker.io/minio/minio 与
# quay.io/minio/minio 均已 401（2026-09-26 CI 实测，重试无效）。Bitnami 在
# bitnamilegacy/minio 保留社区版镜像归档（多架构，2025.7.23 为下架前最后
# 日期型 tag），容器启动约定与官方镜像兼容（MINIO_ROOT_* + server /data）。
ensure_image "bitnamilegacy/minio:2025.7.23"
# 备用引用沿用目标 tag（镜像源可能滞后，版本断言在下方统一做），避免
# fallback 悄悄换成旧引擎。
ensure_image "$RCLONE_IMAGE" "mirror.gcr.io/rclone/rclone:${RCLONE_IMAGE##*:}"
# rclone 镜像版本必须与插件引擎同一 minor（fallback 镜像源滞后时直接失败，
# 不用旧版本跑出假绿）。
rclone_image_version="$(docker run --rm "$RCLONE_IMAGE" version 2>/dev/null | head -n1)"
case "$rclone_image_version" in
  "rclone v1.76."*) ;;
  *)
    echo "FAIL: rclone image reports '${rclone_image_version:-<empty>}', want v1.76.x" >&2
    exit 1
    ;;
esac
docker rm -f dbx-files-minio-test >/dev/null 2>&1 || true
# Bitnami 镜像数据目录是 /bitnami/minio/data（entrypoint 自动建并 chown 到非
# root 运行用户），默认 Cmd 已带 server 启动——显式追加 "server /data" 反而
# file access denied（entrypoint su 后 /data 属 root）。测试数据量仅数 MB 且
# --rm 即焚，容器层即焚不落盘。O_DIRECT 需关（tmpfs/容器层不支持），env 形式
# MINIO_API_ODIRECT 对应 api/odirect 配置键。
docker run -d --rm --name dbx-files-minio-test \
  -p "${MINIO_PORT}:9000" \
  -e "MINIO_ROOT_USER=${MINIO_USER}" \
  -e "MINIO_ROOT_PASSWORD=${MINIO_PASSWORD}" \
  -e "MINIO_API_ODIRECT=off" \
  bitnamilegacy/minio:2025.7.23 >/dev/null

echo "==> waiting for MinIO health"
for _ in $(seq 1 30); do
  if curl -fsS "http://127.0.0.1:${MINIO_PORT}/minio/health/live" >/dev/null 2>&1; then break; fi
  sleep 1
done
curl -fsS "http://127.0.0.1:${MINIO_PORT}/minio/health/live" >/dev/null || {
  echo "FAIL: MinIO did not become healthy" >&2; exit 1; }

echo "==> creating buckets ${MINIO_BUCKET} + ${MINIO_BUCKET2} (rclone mkdir 连接字符串，凭据经 :backend 参数，无 shell 拼接)"
# minio/mc 镜像与 minio/minio 一同下架（docker.io/quay.io 均 401）；建桶改用
# rclone 官方镜像（本插件核心引擎的镜像，可用性由插件自身长期依赖背书）。
# 用 :s3, 连接字符串而非 RCLONE_CONFIG_* env：v1.75 起容器内 env remote
# 定义未生效（实测静默回退 Local backend，mkdir 假成功——mc mb 吞参 no-op
# 的翻版），连接字符串 + 引号包 URL 是实测可行的形态。
# 第二个桶：bucket-namespace 连接的跨桶直传覆盖（同账号 CopyObject/流式）。
MINIO_CS=":s3,provider=Minio,access_key_id=${MINIO_USER},secret_access_key=${MINIO_PASSWORD},endpoint='http://minio:9000'"
docker run --rm --link dbx-files-minio-test:minio \
  "$RCLONE_IMAGE" mkdir "${MINIO_CS}:${MINIO_BUCKET}" >/dev/null
docker run --rm --link dbx-files-minio-test:minio \
  "$RCLONE_IMAGE" mkdir "${MINIO_CS}:${MINIO_BUCKET2}" >/dev/null
# 建桶成功性校验：mc mb 假成功坑（entrypoint 吞参静默 no-op）的历史教训，
# rclone mkdir 失败会带非零退出，但成功后仍显式列举一遍。
docker run --rm --link dbx-files-minio-test:minio \
  "$RCLONE_IMAGE" lsd "${MINIO_CS}:" | grep -q "${MINIO_BUCKET}" || {
  echo "FAIL: bucket ${MINIO_BUCKET} not created" >&2; exit 1; }

echo "==> starting OpenSSH test server (:${SFTP_PORT}, 密码+密钥双认证)"
ensure_image "linuxserver/openssh-server" "ghcr.io/linuxserver/openssh-server" "mirror.gcr.io/linuxserver/openssh-server"
docker rm -f dbx-files-sftp-test >/dev/null 2>&1 || true
# PASSWORD_ACCESS + USER_PASSWORD：同一容器同时服务 sftp 段（keyfile 认证）
# 与 sftp-native 段（密码认证）。
docker run -d --rm --name dbx-files-sftp-test \
  -p "${SFTP_PORT}:2222" \
  -e "PUBLIC_KEY=$(cat "$TMPDIR_SMOKE/smoke_key.pub")" \
  -e "USER_NAME=${SFTP_USER}" \
  -e "PASSWORD_ACCESS=true" \
  -e "USER_PASSWORD=${SFTP_PASSWORD}" \
  linuxserver/openssh-server >/dev/null

echo "==> waiting for sshd :${SFTP_PORT}"
sshd_up=0
for _ in $(seq 1 30); do
  if nc -z 127.0.0.1 "${SFTP_PORT}" 2>/dev/null; then sshd_up=1; break; fi
  sleep 1
done
[ "$sshd_up" = 1 ] || { echo "FAIL: sshd did not open port ${SFTP_PORT}" >&2; exit 1; }

echo "==> starting Samba test server (:${SMB_PORT}, share ${SMB_SHARE})"
docker rm -f dbx-files-samba-test >/dev/null 2>&1 || true
# ghcr.io/servercontainers/samba（arm64 可用）：共享经 SAMBA_VOLUME_CONFIG_*
# 声明，账号经 ACCOUNT_* 注入；共享数据留在容器内（--rm 即随容器销毁，
# 无挂载卷 → 无 uid 权限问题）。avahi/wsdd2/netbios 全关，只留 smbd:445。
docker run -d --rm --name dbx-files-samba-test \
  -p "${SMB_PORT}:445" \
  -e "SAMBA_CONF_SERVER_ROLE=standalone" \
  -e "AVAHI_DISABLE=true" \
  -e "WSDD2_DISABLE=true" \
  -e "NETBIOS_DISABLE=true" \
  -e "SAMBA_VOLUME_CONFIG_${SMB_SHARE}=[${SMB_SHARE}]; path=/shares/${SMB_SHARE}; valid users = ${SMB_USER}; read only = no; browseable = yes" \
  -e "ACCOUNT_${SMB_USER}=${SMB_PASSWORD}" \
  ghcr.io/servercontainers/samba >/dev/null

# 镜像不会自动创建共享路径：缺了它会报 NT_STATUS_BAD_NETWORK_NAME。一次性
# docker exec 建目录并放开权限（777，临时测试容器、跑完即毁、无挂载卷）。
docker exec dbx-files-samba-test \
  sh -c "mkdir -p /shares/${SMB_SHARE} && chmod 777 /shares/${SMB_SHARE}" >/dev/null

echo "==> waiting for smb tree connect :${SMB_PORT}"
smb_up=0
for _ in $(seq 1 30); do
  # nc 只能证明端口开着；真正健康判据是容器内 smbclient 用测试账号完成一次
  # tree connect + 目录枚举（凭据仅出现在容器内进程，随容器销毁）。
  if nc -z 127.0.0.1 "${SMB_PORT}" 2>/dev/null \
    && docker exec dbx-files-samba-test smbclient \
         "//127.0.0.1/${SMB_SHARE}" -U "${SMB_USER}%${SMB_PASSWORD}" \
         -c 'ls' >/dev/null 2>&1; then
    smb_up=1
    break
  fi
  sleep 1
done
[ "$smb_up" = 1 ] || { echo "FAIL: samba did not become ready on port ${SMB_PORT}" >&2; exit 1; }
# 就绪探针通过后 smbd 仍可能处于配置装载窗口（实测树连接成功后瞬间
# 又回 Network Name Not Found）：稳定 3 秒后复探一次，两次都过才算稳。
sleep 3
docker exec dbx-files-samba-test smbclient \
  "//127.0.0.1/${SMB_SHARE}" -U "${SMB_USER}%${SMB_PASSWORD}" \
  -c 'ls' >/dev/null 2>&1 \
  || { echo "FAIL: samba share flapped after readiness" >&2; exit 1; }

echo "==> preparing WebDAV config (hand-rolled minimal mod_dav httpd.conf)"
ensure_image "httpd:2.4-alpine" "mirror.gcr.io/library/httpd:2.4-alpine" "public.ecr.aws/docker/library/httpd:2.4-alpine"
mkdir -p "$TMPDIR_SMOKE/dav-data" "$TMPDIR_SMOKE/dav-runtime"
chmod 777 "$TMPDIR_SMOKE/dav-data" "$TMPDIR_SMOKE/dav-runtime"
cat > "$TMPDIR_SMOKE/httpd.conf" <<'EOF'
# Minimal mod_dav-only httpd.conf (deterministic module set, no stock conf).
# /runtime 与 /dav 是可写挂载（DavLockDB/PidFile/共享数据），跑完随临时目录销毁。
ServerRoot /usr/local/apache2
Listen 80
ServerName localhost
LoadModule mpm_event_module modules/mod_mpm_event.so
LoadModule unixd_module modules/mod_unixd.so
LoadModule log_config_module modules/mod_log_config.so
LoadModule authn_core_module modules/mod_authn_core.so
LoadModule authn_file_module modules/mod_authn_file.so
LoadModule authz_core_module modules/mod_authz_core.so
LoadModule authz_user_module modules/mod_authz_user.so
LoadModule auth_basic_module modules/mod_auth_basic.so
LoadModule alias_module modules/mod_alias.so
LoadModule dav_module modules/mod_dav.so
LoadModule dav_fs_module modules/mod_dav_fs.so
User daemon
Group daemon
ErrorLog /proc/self/fd/2
CustomLog /proc/self/fd/1 combined
PidFile /runtime/httpd.pid
DavLockDB /runtime/DavLock
Alias /dav /dav
<Directory /dav>
    Dav On
    AuthType Basic
    AuthName "dbx-files smoke"
    AuthUserFile /conf/htpasswd
    Require valid-user
</Directory>
EOF
# htpasswd 由官方镜像自带工具生成（随机密码经容器 env 传入，不出现在命令行参数里）
docker run --rm \
  -e "DAV_USER=${WEBDAV_USER}" \
  -e "DAV_PASSWORD=${WEBDAV_PASSWORD}" \
  --entrypoint sh \
  httpd:2.4-alpine -c 'htpasswd -nb "$DAV_USER" "$DAV_PASSWORD"' > "$TMPDIR_SMOKE/htpasswd"

echo "==> starting WebDAV test server (:${WEBDAV_PORT})"
docker rm -f dbx-files-webdav-test >/dev/null 2>&1 || true
# httpd:alpine 不带 apr-util 的 DBM 驱动（mod_dav_fs 锁库需要），缺了它一切
# 写方法（MKCOL/PUT/…）都 500 “The DBM driver could not be loaded”——读方法
# PROPFIND 却正常，极易误判为认证/权限问题。启动时补装 gdbm 驱动再起 httpd。
# apk 对 Alpine CDN 的 TLS 握手有间歇抖动（2026-09-30 连续三次硬失败把
# --rm 容器烧掉）：重试 5 次×2s 吸收，仍失败让容器退出走 FAIL 分支。
docker run -d --rm --name dbx-files-webdav-test \
  -p "${WEBDAV_PORT}:80" \
  -v "$TMPDIR_SMOKE/httpd.conf:/usr/local/apache2/conf/httpd.conf:ro" \
  -v "$TMPDIR_SMOKE/htpasswd:/conf/htpasswd:ro" \
  -v "$TMPDIR_SMOKE/dav-data:/dav" \
  -v "$TMPDIR_SMOKE/dav-runtime:/runtime" \
  --entrypoint sh \
  httpd:2.4-alpine -c "for _ in 1 2 3 4 5; do apk add --no-cache apr-util-dbm_gdbm >/dev/null 2>&1 && exec httpd-foreground; sleep 2; done; exit 1" >/dev/null

echo "==> waiting for webdav authenticated PROPFIND"
webdav_up=0
for _ in $(seq 1 30); do
  # 真正健康判据：带账号的 PROPFIND 返回 207 Multi-Status，而非端口开放。
  webdav_code=$(curl -s -o /dev/null -w '%{http_code}' -X PROPFIND -H "Depth: 0" \
    -u "${WEBDAV_USER}:${WEBDAV_PASSWORD}" "http://127.0.0.1:${WEBDAV_PORT}/dav/" 2>/dev/null || true)
  if [ "$webdav_code" = "207" ]; then webdav_up=1; break; fi
  sleep 1
done
[ "$webdav_up" = 1 ] || {
  echo "FAIL: webdav did not become ready on port ${WEBDAV_PORT}" >&2
  docker logs dbx-files-webdav-test >&2 || true
  exit 1
}

echo "==> preparing FTP server script (pyftpdlib, PASV masquerade 127.0.0.1)"
ensure_image "python:3-alpine" "mirror.gcr.io/library/python:3-alpine" "public.ecr.aws/docker/library/python:3-alpine"
cat > "$TMPDIR_SMOKE/ftp_server.py" <<'EOF'
import os
from pyftpdlib.authorizers import DummyAuthorizer
from pyftpdlib.handlers import FTPHandler
from pyftpdlib.servers import FTPServer

authorizer = DummyAuthorizer()
home = "/home/smoke"
os.makedirs(home, exist_ok=True)
authorizer.add_user(os.environ["FTP_USER"], os.environ["FTP_PASSWORD"], home, perm="elradfmwMT")
handler = FTPHandler
handler.authorizer = authorizer
# 数据通道地址伪装成宿主环回：PASV 返回的 IP 必须能从宿主侧直连（端口已映射）。
handler.masquerade_address = "127.0.0.1"
handler.passive_ports = range(int(os.environ["FTP_PASV_MIN"]), int(os.environ["FTP_PASV_MAX"]) + 1)
handler.banner = "dbx-files smoke ftp ready."
server = FTPServer(("0.0.0.0", 21), handler)
server.serve_forever()
EOF

echo "==> starting FTP test server (:${FTP_PORT}, pasv ${FTP_PASV_MIN}-${FTP_PASV_MAX})"
docker rm -f dbx-files-ftp-test >/dev/null 2>&1 || true
docker run -d --rm --name dbx-files-ftp-test \
  -p "${FTP_PORT}:21" \
  -p "${FTP_PASV_MIN}-${FTP_PASV_MAX}:${FTP_PASV_MIN}-${FTP_PASV_MAX}" \
  -v "$TMPDIR_SMOKE/ftp_server.py:/srv/ftp_server.py:ro" \
  -e "FTP_USER=${FTP_USER}" \
  -e "FTP_PASSWORD=${FTP_PASSWORD}" \
  -e "FTP_PASV_MIN=${FTP_PASV_MIN}" \
  -e "FTP_PASV_MAX=${FTP_PASV_MAX}" \
  python:3-alpine sh -c "pip install --no-cache-dir -q pyftpdlib && exec python /srv/ftp_server.py" >/dev/null

echo "==> waiting for ftp authenticated login (首次运行需 pip 安装)"
ftp_up=0
for _ in $(seq 1 60); do
  # 真正健康判据：账号登录 + 列目录一次（curl 的 FTP 客户端走完整 USER/PASS/PASV）。
  if curl -s --connect-timeout 2 "ftp://127.0.0.1:${FTP_PORT}/" --user "${FTP_USER}:${FTP_PASSWORD}" >/dev/null 2>&1; then
    ftp_up=1
    break
  fi
  sleep 2
done
[ "$ftp_up" = 1 ] || {
  echo "FAIL: ftp did not become ready on port ${FTP_PORT}" >&2
  docker logs dbx-files-ftp-test >&2 || true
  exit 1
}

# 冒烟所需环境写入运行时临时 env 文件后 source（无字面凭据；跑完随临时目录删除）
ENV_FILE="$TMPDIR_SMOKE/smoke.env"
{
  printf 'DBX_FILES_S3_ENDPOINT=http://127.0.0.1:%s\n' "$MINIO_PORT"
  printf 'DBX_FILES_S3_BUCKET=%s\n' "$MINIO_BUCKET"
  printf 'DBX_FILES_S3_BUCKET2=%s\n' "$MINIO_BUCKET2"
  printf 'DBX_FILES_S3_ACCESS_KEY=%s\n' "$MINIO_USER"
  printf 'DBX_FILES_S3_SECRET_KEY=%s\n' "$MINIO_PASSWORD"
  printf 'DBX_FILES_S3_REGION=us-east-1\n'
  printf 'DBX_FILES_SFTP_HOST=127.0.0.1\n'
  printf 'DBX_FILES_SFTP_PORT=%s\n' "$SFTP_PORT"
  printf 'DBX_FILES_SFTP_USER=%s\n' "$SFTP_USER"
  printf 'DBX_FILES_SFTP_KEY=%s/smoke_key\n' "$TMPDIR_SMOKE"
  printf 'DBX_FILES_SMB_HOST=127.0.0.1\n'
  printf 'DBX_FILES_SMB_PORT=%s\n' "$SMB_PORT"
  printf 'DBX_FILES_SMB_SHARE=%s\n' "$SMB_SHARE"
  printf 'DBX_FILES_SMB_USER=%s\n' "$SMB_USER"
  printf 'DBX_FILES_SMB_PASSWORD=%s\n' "$SMB_PASSWORD"
  printf 'DBX_FILES_WEBDAV_ENDPOINT=http://127.0.0.1:%s/dav\n' "$WEBDAV_PORT"
  printf 'DBX_FILES_WEBDAV_USER=%s\n' "$WEBDAV_USER"
  printf 'DBX_FILES_WEBDAV_PASSWORD=%s\n' "$WEBDAV_PASSWORD"
  printf 'DBX_FILES_FTP_ENDPOINT=ftp://127.0.0.1:%s\n' "$FTP_PORT"
  printf 'DBX_FILES_FTP_USER=%s\n' "$FTP_USER"
  printf 'DBX_FILES_FTP_PASSWORD=%s\n' "$FTP_PASSWORD"
  printf 'DBX_FILES_SFTP_NATIVE_HOST=127.0.0.1\n'
  printf 'DBX_FILES_SFTP_NATIVE_PORT=%s\n' "$SFTP_PORT"
  printf 'DBX_FILES_SFTP_NATIVE_USER=%s\n' "$SFTP_USER"
  printf 'DBX_FILES_SFTP_NATIVE_PASSWORD=%s\n' "$SFTP_PASSWORD"
  printf 'DBX_FILES_SFTP_NATIVE_BASE=/config/smoke-native-%s\n' "$(date +%s)"
} > "$ENV_FILE"
chmod 600 "$ENV_FILE"

echo "==> running full smoke (fs + memory + s3 + sftp + webdav + ftp + smb + sftp-native)"
set -a
. "$ENV_FILE"
set +a
python3 scripts/smoke_test.py

# MCP smoke 带同一份容器 env 重跑：smoke_mcp.py 的 R1/R2/R3 场景（stdio 内联
# 凭据下 s3/webdav/ftp 的 write→digest→cursor→两阶段 delete/purge 全链路）
# 由 env 存在性自动从 SKIP 翻成真跑；无容器环境下它们保持 SKIP 不 FAIL。
echo "==> running MCP smoke (local + container-backed remote stdio sections)"
python3 scripts/smoke_mcp.py

#!/usr/bin/env bash
# zaigan 一键安装
#
#   只装本地 agent（已经有部署好的 Worker）：
#     curl -fsSL https://raw.githubusercontent.com/maxlen727/zaigan/main/install.sh | bash -s -- --server https://xxx.workers.dev --token xxx
#
#   顺便用 wrangler 部署 Worker（需要 Node.js，会打开浏览器登录 Cloudflare）：
#     curl -fsSL https://raw.githubusercontent.com/maxlen727/zaigan/main/install.sh | bash -s -- --deploy
#
#   卸载：install.sh --uninstall
set -euo pipefail

REPO_URL="https://github.com/maxlen727/zaigan"
SRC_DIR="${ZAIGAN_SRC:-$HOME/.local/share/zaigan/src}"
CONF_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/zaigan"
CONF="$CONF_DIR/config.toml"
BIN="$HOME/.local/bin/zaigan"
UNIT="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/zaigan.service"

DEPLOY=0 UNINSTALL=0 YES=0
SERVER="" TOKEN="" SITE="" TZ_ARG=""

say()  { printf '\033[1;32m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m !!\033[0m %s\n' "$*" >&2; }
die()  { printf '\033[1;31m xx\033[0m %s\n' "$*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "缺少 $1：$2"; }

usage() {
  cat <<EOF
用法: install.sh [选项]

  --deploy            用 wrangler 部署 Worker，并自动写好本地配置
  --server URL        Worker 地址（不部署时用）
  --token TOKEN       推送密钥，要和 Worker 的 PUSH_TOKEN 一致
  --site-name NAME    网站名（部署时用，默认「在干吗」）
  --tz TZ             时区（部署时用，默认 Asia/Shanghai）
  -y, --yes           不提问，全部用默认值
  --uninstall         停止并删除 agent（保留配置文件）
  -h, --help          显示帮助
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --deploy) DEPLOY=1 ;;
    --server) SERVER="${2:?}"; shift ;;
    --token) TOKEN="${2:?}"; shift ;;
    --site-name) SITE="${2:?}"; shift ;;
    --tz) TZ_ARG="${2:?}"; shift ;;
    -y|--yes) YES=1 ;;
    --uninstall) UNINSTALL=1 ;;
    -h|--help) usage; exit 0 ;;
    *) usage; die "不认识的参数: $1" ;;
  esac
  shift
done

# 从终端读输入（curl | bash 时 stdin 是脚本本身）
ask() {
  local __var=$1 prompt=$2 def=${3:-} ans=""
  if [ "$YES" != 1 ] && { : </dev/tty; } 2>/dev/null; then
    read -r -p "$prompt${def:+ [$def]}: " ans </dev/tty || true
  fi
  printf -v "$__var" '%s' "${ans:-$def}"
}

conf_get() {
  [ -f "$CONF" ] || return 0
  sed -n "s/^$1[[:space:]]*=[[:space:]]*\"\(.*\)\"[[:space:]]*\$/\1/p" "$CONF" | head -n1
}

# 写顶层键：已有就替换，没有就插到文件最前面（TOML 顶层键必须在任何 [表] 之前）
conf_set() {
  local k=$1 v=$2 tmp
  mkdir -p "$CONF_DIR"
  [ -f "$CONF" ] || : >"$CONF"
  chmod 600 "$CONF"
  tmp=$(mktemp)
  if grep -q "^$k[[:space:]]*=" "$CONF"; then
    K="$k" V="$v" awk 'BEGIN{k=ENVIRON["K"]; v=ENVIRON["V"]} $0 ~ "^"k"[[:space:]]*=" {print k " = \"" v "\""; next} {print}' "$CONF" >"$tmp"
  else
    { printf '%s = "%s"\n' "$k" "$v"; cat "$CONF"; } >"$tmp"
  fi
  cat "$tmp" >"$CONF"
  rm -f "$tmp"
}

uninstall() {
  say "停止并删除 zaigan"
  systemctl --user disable --now zaigan.service 2>/dev/null || true
  rm -f "$BIN" "$UNIT"
  systemctl --user daemon-reload 2>/dev/null || true
  say "已卸载。配置还留在 $CONF，Worker 也还在 Cloudflare 上（不要了就在控制台删掉）"
}

get_source() {
  local here=""
  if [ -n "${BASH_SOURCE[0]:-}" ] && [ -f "${BASH_SOURCE[0]}" ]; then
    here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
  fi
  if [ -n "$here" ] && [ -f "$here/agent/Cargo.toml" ] && [ -f "$here/worker/wrangler.toml" ]; then
    SRC=$here
    return
  fi
  need git "用包管理器装一下 git"
  if [ -d "$SRC_DIR/.git" ]; then
    say "更新源码 $SRC_DIR"
    git -C "$SRC_DIR" pull --ff-only -q
  else
    say "下载源码到 $SRC_DIR"
    mkdir -p "$(dirname "$SRC_DIR")"
    git clone --depth 1 -q "$REPO_URL" "$SRC_DIR"
  fi
  SRC=$SRC_DIR
}

deploy_worker() {
  need npm "装一下 Node.js（https://nodejs.org）"
  say "安装 wrangler"
  (cd "$SRC/worker" && npm install --silent --no-fund --no-audit)
  local W="$SRC/worker/node_modules/.bin/wrangler"

  if ! (cd "$SRC/worker" && "$W" whoami 2>&1) | grep -q "You are logged in"; then
    say "需要登录 Cloudflare，会打开浏览器"
    (cd "$SRC/worker" && "$W" login)
  fi

  [ -n "$TOKEN" ] || TOKEN=$(conf_get token)
  [ -n "$TOKEN" ] || TOKEN=$(head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')
  [ -n "$SITE" ] || SITE=$(conf_get site_name)
  [ -n "$SITE" ] || ask SITE "网站名" "在干吗"
  [ -n "$TZ_ARG" ] || TZ_ARG="Asia/Shanghai"

  say "部署 Worker（网站名：$SITE）"
  local out
  if ! out=$(cd "$SRC/worker" && "$W" deploy --var "SITE_NAME:$SITE" --var "TZ:$TZ_ARG" 2>&1); then
    printf '%s\n' "$out" >&2
    die "部署失败（国内网络不稳时重跑一次通常就好）"
  fi
  SERVER=$(printf '%s\n' "$out" | grep -oE 'https://[A-Za-z0-9.-]+\.workers\.dev' | head -n1 || true)
  [ -n "$SERVER" ] || ask SERVER "没从输出里找到地址，请手动填 Worker 地址" ""
  [ -n "$SERVER" ] || die "没有 Worker 地址"

  say "设置推送密钥"
  printf '%s' "$TOKEN" | (cd "$SRC/worker" && "$W" secret put PUSH_TOKEN >/dev/null)

  conf_set site_name "$SITE"
}

install_agent() {
  need niri "zaigan 目前只支持 niri"
  need systemctl "需要 systemd 用户服务"
  need busctl "需要 systemd 的 busctl（读正在播放的音乐）"
  need cargo "装一下 Rust：https://rustup.rs"
  need cc "装一下 gcc 或 clang（编译依赖里的 C 代码要用）"

  say "编译 agent（第一次大约一分钟）"
  # 在本机编译，可以放心用本机 CPU 的指令集：本地模型推理快好几倍（实测 20 ms → 3 ms 一条）
  RUSTFLAGS="${RUSTFLAGS:--C target-cpu=native}" \
    cargo build --release --locked --quiet --manifest-path "$SRC/agent/Cargo.toml"
  install -Dm755 "$SRC/agent/target/release/zaigan" "$BIN"
  install -Dm644 "$SRC/zaigan.service" "$UNIT"

  [ -n "$SERVER" ] || SERVER=$(conf_get server)
  [ -n "$TOKEN" ] || TOKEN=$(conf_get token)
  [ -n "$SERVER" ] || ask SERVER "Worker 地址（例如 https://zaigan.xxx.workers.dev）" ""
  [ -n "$TOKEN" ] || ask TOKEN "推送密钥（和 Worker 的 PUSH_TOKEN 一致）" ""
  [ -n "$SERVER" ] && conf_set server "${SERVER%/}"
  [ -n "$TOKEN" ] && conf_set token "$TOKEN"

  systemctl --user daemon-reload
  if [ -z "$SERVER" ] || [ -z "$TOKEN" ]; then
    warn "还没有 server / token，先不启动。填好 $CONF 后运行: systemctl --user enable --now zaigan"
    return
  fi
  systemctl --user enable --quiet zaigan.service
  systemctl --user restart zaigan.service

  if ! systemctl --user is-active --quiet graphical-session.target; then
    warn "graphical-session.target 没在运行：niri 不是通过 systemd 启动的话，开机不会自动拉起 zaigan"
  fi
  case ":$PATH:" in *":$HOME/.local/bin:"*) ;; *) warn "$HOME/.local/bin 不在 PATH 里，命令行要用全路径 $BIN" ;; esac

  say "装好了。现在会发出去的内容："
  "$BIN" preview || true
}

main() {
  if [ "$UNINSTALL" = 1 ]; then uninstall; exit 0; fi
  get_source
  [ "$DEPLOY" = 1 ] && deploy_worker
  install_agent
  echo
  say "完成！"
  [ -n "$SERVER" ] && echo "    网页：$SERVER" && echo "    终端：curl ${SERVER#https://}"
  echo "    配置：$CONF"
  echo "    日志：journalctl --user -u zaigan -f"
}

main

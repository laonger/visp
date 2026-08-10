#!/bin/bash
set -euo pipefail

# ──────────────────────────────────────────────
# visp-desktop 开发 & 构建脚本
# ──────────────────────────────────────────────

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
WORKSPACE_ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"
CRATE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

# Resolve cargo target directory (may be set via CARGO_TARGET_DIR env or cargo config)
TARGET_DIR="$(cd "$WORKSPACE_ROOT" && cargo metadata --format-version 1 2>/dev/null | python3 -c "import json,sys; print(json.load(sys.stdin).get('target_directory','target'))" 2>/dev/null || echo "target")"

usage() {
  echo "Usage: $0 <command>"
  echo ""
  echo "Commands:"
  echo "  dev      开发模式：启动 Vite dev server + Tauri dev"
  echo "  build    生产构建：构建前端 + 复制 daemon 二进制 + Tauri build"
  echo "  clean    清理构建产物"
  exit 1
}

# ── dev ──────────────────────────────────────
run_dev() {
  echo "==> Building visp-daemon (debug)..."
  (cd "$WORKSPACE_ROOT" && cargo build -p visp-daemon)

  # tauri.conf.json 把 binaries/visp-daemon 声明为 resource，
  # tauri-build 编译期会校验该文件存在，必须先复制过去再启动 tauri dev
  echo "==> Copying daemon binary to resources..."
  mkdir -p "$CRATE_DIR/binaries"
  cp "$TARGET_DIR/debug/visp-daemon" "$CRATE_DIR/binaries/visp-daemon"
  chmod +x "$CRATE_DIR/binaries/visp-daemon"

  echo "==> Starting Vite dev server..."
  (cd "$WORKSPACE_ROOT/visp-web" && npm run dev) &
  VITE_PID=$!

  # Wait for Vite to be ready
  echo "==> Waiting for Vite..."
  for i in $(seq 1 30); do
    if curl -s http://localhost:5173 >/dev/null 2>&1; then
      echo "    Vite is ready."
      break
    fi
    sleep 0.5
  done

  echo "==> Starting Tauri dev..."
  (cd "$CRATE_DIR" && cargo tauri dev) &
  TAURI_PID=$!

  # Trap exit: kill both processes
  trap "echo; echo '==> Shutting down...'; kill $TAURI_PID 2>/dev/null; kill $VITE_PID 2>/dev/null; wait 2>/dev/null" EXIT INT TERM

  wait $TAURI_PID
}

# ── build ────────────────────────────────────
run_build() {
  echo "==> Building visp-daemon (release)..."
  (cd "$WORKSPACE_ROOT" && cargo build -p visp-daemon --release)

  echo "==> Building frontend..."
  (cd "$WORKSPACE_ROOT/visp-web" && npm run build)

  echo "==> Copying daemon binary to resources..."
  mkdir -p "$CRATE_DIR/binaries"
  DAEMON_BIN="$TARGET_DIR/release/visp-daemon"
  if [ ! -f "$DAEMON_BIN" ]; then
    # Fallback: debug build if release not available
    DAEMON_BIN="$TARGET_DIR/debug/visp-daemon"
    echo "    (warning: release binary not found, using debug)"
  fi
  cp "$DAEMON_BIN" "$CRATE_DIR/binaries/visp-daemon"
  chmod +x "$CRATE_DIR/binaries/visp-daemon"
  echo "    Copied to $CRATE_DIR/binaries/visp-daemon"

  echo "==> Running Tauri build..."
  (cd "$CRATE_DIR" && cargo tauri build)

  echo ""
  echo "==> Done! Build artifacts:"
  echo "    $(cd "$CRATE_DIR" && cargo tauri build --output-path 2>/dev/null || echo "$TARGET_DIR/release/bundle")"
}

# ── clean ────────────────────────────────────
run_clean() {
  echo "==> Cleaning visp-desktop build artifacts..."
  rm -rf "$CRATE_DIR/binaries/visp-daemon"
  rm -rf "$WORKSPACE_ROOT/visp-web/dist"
  echo "    Done. (Run '$0 build' to rebuild.)"
}

# ── main ─────────────────────────────────────
if [ $# -eq 0 ]; then
  usage
fi

case "$1" in
  dev)   run_dev ;;
  build) run_build ;;
  clean) run_clean ;;
  *)     usage ;;
esac

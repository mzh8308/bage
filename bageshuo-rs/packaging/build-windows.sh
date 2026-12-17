#!/usr/bin/env bash
# 交叉编译 Windows x86_64 二进制（需在具备 mingw-w64 的 Linux 或 Windows 环境执行）。
# Windows 原生环境建议直接用 PowerShell + MSVC，见 packaging/build-windows.ps1。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

TARGET="x86_64-pc-windows-gnu"
echo "==> 安装 target（若未安装）"
rustup target add "$TARGET" || true

echo "==> 交叉编译 $TARGET"
cargo build --release --target "$TARGET"

BIN="target/$TARGET/release/bageshuo-rs.exe"
if [[ -f "$BIN" ]]; then
  echo "==> 完成：$BIN"
  ls -lh "$BIN"
else
  echo "错误：未生成 $BIN（可能缺少 mingw-w64 链接器）" >&2
  exit 1
fi

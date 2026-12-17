#!/usr/bin/env bash
# 自测脚本：编译、测试、防御性检查、无显示优雅退出。
# 用法：bash packaging/verify.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

echo "========== [1/5] 单元测试 + 集成测试 =========="
cargo test 2>&1 | grep -E "running [0-9]+ tests|test result:"

echo "========== [2/5] Release 构建 =========="
cargo build --release 2>&1 | tail -2

echo "========== [3/5] 无显示环境优雅退出（防御性）=========="
set +e
OUT="$(env -u DISPLAY -u WAYLAND_DISPLAY -u WAYLAND_SOCKET ./target/release/bageshuo-rs 2>&1)"
CODE=$?
set -e
echo "$OUT"
if [[ $CODE -ne 0 ]]; then
  echo "FAIL: 无显示环境应优雅退出（exit 0）" >&2
  exit 1
fi
if echo "$OUT" | grep -qi "panicked"; then
  echo "FAIL: 检测到 panic" >&2
  exit 1
fi
echo "PASS: 无显示时优雅退出且无 panic"

echo "========== [4/5] 凭据零落盘检查 =========="
# 只检查「真实赋值」（= 后跟非空字符串字面量），忽略注释里出现的变量名。
HARDCODED="$(grep -rnE '^[[:space:]]*(pub[[:space:]]+)?(const|let|static)[[:space:]]+[A-Za-z_]*(SECRET|TOKEN|PASSWORD|PCI|accountSessionToken)[A-Za-z_]*[^=]*=[[:space:]]*"[^"]+"' src/ || true)"
if [[ -n "$HARDCODED" ]]; then
  echo "$HARDCODED"
  echo "FAIL: 疑似硬编码凭据" >&2
  exit 1
fi
echo "PASS: 源码中无硬编码凭据（secret 运行时注入，注释中的变量名不算）"

echo "========== [5/5] deb 包内容检查 =========="
if compgen -G "target/*.deb" > /dev/null; then
  dpkg-deb -c target/*.deb | grep -E "usr/bin/bageshuo-rs|usr/share/doc" | head -5
  echo "PASS: deb 包结构正确"
else
  echo "SKIP: 尚未生成 deb 包（先运行 build-deb.sh）"
fi

echo "========== 全部自测通过 =========="

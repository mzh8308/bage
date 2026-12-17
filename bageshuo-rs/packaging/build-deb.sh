#!/usr/bin/env bash
# 生成 Linux .deb 安装包（self-contained，不依赖系统 iced 运行库）。
# 用法：bash packaging/build-deb.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

echo "==> 构建 release 二进制"
cargo build --release

BIN="target/release/bageshuo-rs"
if [[ ! -x "$BIN" ]]; then
  echo "错误：未找到 $BIN" >&2
  exit 1
fi

VER="$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/')"
PKG="bageshuo-rs_${VER}_amd64"
STAGE="$ROOT/target/deb/$PKG"
rm -rf "$STAGE"
mkdir -p "$STAGE/DEBIAN" "$STAGE/usr/bin" "$STAGE/usr/share/applications" \
         "$STAGE/usr/share/doc/bageshuo-rs"

install -m 0755 "$BIN" "$STAGE/usr/bin/bageshuo-rs"
install -m 0644 README.md "$STAGE/usr/share/doc/bageshuo-rs/README.md"
install -m 0644 docs/EXECUTION-PLAN.md "$STAGE/usr/share/doc/bageshuo-rs/EXECUTION-PLAN.md"

cat > "$STAGE/usr/share/applications/bageshuo-rs.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=bageshuo-rs
GenericName=Bageshuo Rust Rewrite
Comment=网易叭哥说纯 Rust 重构骨架
Exec=/usr/bin/bageshuo-rs
Terminal=false
Categories=Utility;
DESKTOP

ARCH="$(dpkg --print-architecture 2>/dev/null || echo amd64)"
INSTALLED_SIZE="$(du -sk "$STAGE" | cut -f1)"
cat > "$STAGE/DEBIAN/control" <<CONTROL
Package: bageshuo-rs
Version: $VER
Section: utils
Priority: optional
Architecture: $ARCH
Depends: libc6 (>= 2.31), libgtk-3-0, libayatana-appindicator3-1 | libappindicator3-1
Installed-Size: $INSTALLED_SIZE
Maintainer: bageshuo-rs contributors
Description: 网易叭哥说桌面端纯 Rust 重构骨架
 P0 协议模块（票据签名 + WS 帧）与 P1 骨架（iced UI + 数据层）。
 防御性编程实现，不含任何真实凭据。
CONTROL

echo "==> dpkg-deb 打包"
dpkg-deb --build --root-owner-group "$STAGE" "$ROOT/target/$PKG.deb"

echo "==> 完成：$ROOT/target/$PKG.deb"
dpkg-deb --info "$ROOT/target/$PKG.deb" | head -20

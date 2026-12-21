#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
APP_CRATE_DIR="${ROOT_DIR}/linux_rust_app"
APPDIR="${ROOT_DIR}/AppDir"
OUT_APPIMAGE="${ROOT_DIR}/XML-Invoice-Parser-Rust-x86_64.AppImage"

generate_png_icon() {
  local svg_src="$1"
  local png_dst="$2"
  if command -v rsvg-convert >/dev/null 2>&1; then
    rsvg-convert -w 256 -h 256 "${svg_src}" -o "${png_dst}"
    return 0
  fi
  if command -v python3 >/dev/null 2>&1; then
    python3 - "${png_dst}" <<'PYEOF'
import struct, sys, zlib

out_path = sys.argv[1]
w, h = 256, 256
rows = []
for y in range(h):
    row = bytearray([0])
    for x in range(w):
        r = int(16 + (37 - 16) * (x + y) / (w + h))
        g = int(185 + (99 - 185) * (x + y) / (w + h))
        b = int(129 + (235 - 129) * (x + y) / (w + h))
        a = 255
        if 56 <= x <= 200 and 40 <= y <= 216:
            r, g, b = 255, 255, 255
            if 76 <= x <= 180 and (78 <= y <= 92 or 112 <= y <= 124 or 146 <= y <= 158):
                r, g, b = 30, 64, 175
            elif 76 <= x <= 145 and 180 <= y <= 192:
                r, g, b = 16, 185, 129
        row.extend((r, g, b, a))
    rows.append(bytes(row))

raw = b"".join(rows)
def chunk(tag, data):
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xffffffff)

png = b"\x89PNG\r\n\x1a\n"
png += chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
png += chunk(b"IDAT", zlib.compress(raw, 6))
png += chunk(b"IEND", b"")
with open(out_path, "wb") as f:
    f.write(png)
PYEOF
    return 0
  fi
  echo "ERROR: Neither rsvg-convert nor python3 is available to generate PNG icon"
  return 1
}

echo "==> [1/5] Compiling Rust Linux Desktop release binary natively on Ubuntu 24.04..."
(cd "${APP_CRATE_DIR}" && cargo build --release)

BIN_PATH="${APP_CRATE_DIR}/target/release/xml-invoice-parser-rust"
if [[ ! -f "${BIN_PATH}" ]]; then
  echo "ERROR: Compiled Rust binary not found at ${BIN_PATH}"
  exit 1
fi

echo "==> [1b/5] Dynamic libraries linked:"
ldd "${BIN_PATH}" || true

echo "==> [2/5] Assembling AppDir structure (Binary + Desktop + PNG/SVG Icons)..."
rm -rf "${APPDIR}"
mkdir -p "${APPDIR}/usr/bin"
mkdir -p "${APPDIR}/usr/share/applications"
mkdir -p "${APPDIR}/usr/share/icons/hicolor/256x256/apps"
mkdir -p "${APPDIR}/usr/share/icons/hicolor/scalable/apps"

cp "${BIN_PATH}" "${APPDIR}/usr/bin/xml-invoice-parser-rust"
chmod +x "${APPDIR}/usr/bin/xml-invoice-parser-rust"

cp "${APP_CRATE_DIR}/packaging/AppRun" "${APPDIR}/AppRun"
chmod +x "${APPDIR}/AppRun"

cp "${APP_CRATE_DIR}/packaging/xml-invoice-parser-rust.desktop" "${APPDIR}/xml-invoice-parser-rust.desktop"
cp "${APP_CRATE_DIR}/packaging/xml-invoice-parser-rust.desktop" "${APPDIR}/usr/share/applications/xml-invoice-parser-rust.desktop"

SVG_ICON="${APP_CRATE_DIR}/packaging/xml-invoice-parser-rust.svg"
PNG_ICON="${APPDIR}/xml-invoice-parser-rust.png"
generate_png_icon "${SVG_ICON}" "${PNG_ICON}"
cp "${PNG_ICON}" "${APPDIR}/usr/share/icons/hicolor/256x256/apps/xml-invoice-parser-rust.png"
cp "${PNG_ICON}" "${APPDIR}/.DirIcon"
cp "${SVG_ICON}" "${APPDIR}/usr/share/icons/hicolor/scalable/apps/xml-invoice-parser-rust.svg"

echo "==> [3/5] Fetching offline UI libraries into AppDir/usr/share/xml-invoice-parser/vendor..."
bash "${APP_CRATE_DIR}/packaging/fetch-offline-assets.sh" "${APPDIR}/usr/share/xml-invoice-parser/vendor"

echo "==> [4/5] Packaging AppImage with static FUSE3 type2-runtime (Native Ubuntu 24.04)..."
APPIMAGETOOL="${ROOT_DIR}/appimagetool-x86_64.AppImage"
if [[ ! -x "${APPIMAGETOOL}" ]]; then
  curl -fsSL --retry 3 --retry-delay 2 -o "${APPIMAGETOOL}" \
    "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage"
  chmod +x "${APPIMAGETOOL}"
fi

RUNTIME_FILE="${ROOT_DIR}/type2-runtime-x86_64"
RUNTIME_ARGS=()
if [[ ! -s "${RUNTIME_FILE}" ]]; then
  if curl -fsSL --retry 3 --retry-delay 2 -o "${RUNTIME_FILE}" \
    "https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64"; then
    echo "Downloaded modern static FUSE3 type2-runtime (runs natively on Ubuntu 24.04 without libfuse2)"
  else
    rm -f "${RUNTIME_FILE}"
    echo "WARNING: Could not download standalone type2-runtime; using appimagetool default runtime"
  fi
fi
if [[ -s "${RUNTIME_FILE}" ]]; then
  RUNTIME_ARGS=(--runtime-file "${RUNTIME_FILE}")
fi

rm -f "${OUT_APPIMAGE}"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "${APPIMAGETOOL}" -n ${RUNTIME_ARGS[@]+"${RUNTIME_ARGS[@]}"} "${APPDIR}" "${OUT_APPIMAGE}"
chmod +x "${OUT_APPIMAGE}"

echo "==> [5/5] Verifying AppImage execution (--version, --self-test & --check-offline)..."
APPIMAGE_EXTRACT_AND_RUN=1 "${OUT_APPIMAGE}" --version
APPIMAGE_EXTRACT_AND_RUN=1 "${OUT_APPIMAGE}" --self-test
APPIMAGE_EXTRACT_AND_RUN=1 "${OUT_APPIMAGE}" --check-offline

echo "✅ Built Ubuntu 24.04 Native AppImage successfully: ${OUT_APPIMAGE}"

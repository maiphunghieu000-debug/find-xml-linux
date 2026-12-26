#!/usr/bin/env bash
set -euo pipefail

VENDOR_DIR="${1:?Usage: fetch-offline-assets.sh <target_vendor_dir>}"

mkdir -p \
  "${VENDOR_DIR}/luckysheet/plugins/css" \
  "${VENDOR_DIR}/luckysheet/plugins/js" \
  "${VENDOR_DIR}/luckysheet/plugins/images" \
  "${VENDOR_DIR}/luckysheet/css" \
  "${VENDOR_DIR}/luckysheet/assets/iconfont"

fetch_required() {
  local url="$1"
  local dest="$2"
  echo "  [offline-vendor] Downloading ${dest##*/}..."
  curl -fsSL --retry 4 --retry-delay 2 --connect-timeout 20 --max-time 90 -o "${dest}" "${url}"
  if [[ ! -s "${dest}" ]]; then
    echo "ERROR: Downloaded vendor asset is empty: ${dest} (${url})"
    exit 1
  fi
}

fetch_optional() {
  local url="$1"
  local dest="$2"
  curl -fsSL --retry 2 --retry-delay 1 --connect-timeout 10 --max-time 30 -o "${dest}" "${url}" 2>/dev/null || rm -f "${dest}"
}

echo "==> Bundling offline UI assets into ${VENDOR_DIR}..."

fetch_required "https://code.jquery.com/jquery-3.6.0.min.js" "${VENDOR_DIR}/jquery-3.6.0.min.js"
fetch_required "https://cdn.tailwindcss.com" "${VENDOR_DIR}/tailwindcss.js"
fetch_required "https://cdn.jsdelivr.net/npm/lucide@0.344.0/dist/umd/lucide.min.js" "${VENDOR_DIR}/lucide.min.js"
fetch_required "https://cdn.jsdelivr.net/npm/xlsx@0.18.5/dist/xlsx.full.min.js" "${VENDOR_DIR}/xlsx.full.min.js"
fetch_required "https://cdn.jsdelivr.net/npm/sortablejs@1.15.0/Sortable.min.js" "${VENDOR_DIR}/Sortable.min.js"

fetch_required "https://cdn.jsdelivr.net/npm/luckysheet/dist/plugins/css/pluginsCss.css" "${VENDOR_DIR}/luckysheet/plugins/css/pluginsCss.css"
fetch_required "https://cdn.jsdelivr.net/npm/luckysheet/dist/plugins/plugins.css" "${VENDOR_DIR}/luckysheet/plugins/plugins.css"
fetch_required "https://cdn.jsdelivr.net/npm/luckysheet/dist/css/luckysheet.css" "${VENDOR_DIR}/luckysheet/css/luckysheet.css"
fetch_required "https://cdn.jsdelivr.net/npm/luckysheet/dist/assets/iconfont/iconfont.css" "${VENDOR_DIR}/luckysheet/assets/iconfont/iconfont.css"
fetch_required "https://cdn.jsdelivr.net/npm/luckysheet/dist/plugins/js/plugin.js" "${VENDOR_DIR}/luckysheet/plugins/js/plugin.js"
fetch_required "https://cdn.jsdelivr.net/npm/luckysheet/dist/luckysheet.umd.js" "${VENDOR_DIR}/luckysheet/luckysheet.umd.js"

for f in iconfont.woff2 iconfont.woff iconfont.ttf iconfont.svg iconfont.eot; do
  fetch_optional "https://cdn.jsdelivr.net/npm/luckysheet/dist/assets/iconfont/${f}" "${VENDOR_DIR}/luckysheet/assets/iconfont/${f}"
done
for img in CFcolorGradation.png CFdataBar.png CFicons.png icon_dropCell.png js.png ui-icons_444444_256x240.png ui-icons_555555_256x240.png ui-icons_777777_256x240.png ui-icons_ffffff_256x240.png; do
  fetch_optional "https://cdn.jsdelivr.net/npm/luckysheet/dist/plugins/images/${img}" "${VENDOR_DIR}/luckysheet/plugins/images/${img}"
done
for css_asset in arrow-down.png EwaAntH.gif EwaAntV.gif loading.gif paint_24px.ico waffle_sprite.png; do
  fetch_optional "https://cdn.jsdelivr.net/npm/luckysheet/dist/css/${css_asset}" "${VENDOR_DIR}/luckysheet/css/${css_asset}"
done

cat > "${VENDOR_DIR}/fonts.css" <<'EOF'
@font-face {
  font-family: 'Inter';
  src: local('Inter'), local('Segoe UI'), local('Ubuntu'), local('Noto Sans'), local('DejaVu Sans'), local('Liberation Sans');
  font-weight: 400 700;
  font-style: normal;
  font-display: swap;
}
@font-face {
  font-family: 'Roboto Mono';
  src: local('Roboto Mono'), local('JetBrains Mono'), local('Cascadia Mono'), local('Consolas'), local('Ubuntu Mono'), local('DejaVu Sans Mono'), local('Liberation Mono');
  font-weight: 400 600;
  font-style: normal;
  font-display: swap;
}
EOF

echo "✅ Offline vendor bundle ready ($(du -sh "${VENDOR_DIR}" | awk '{print $1}'))"

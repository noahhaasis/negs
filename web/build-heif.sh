#!/usr/bin/env bash
# Builds the lazy-loaded browser HEIC/HEIF codec module (web/pkg-heif/heif.{js,wasm})
# from the exact same vendored libde265 (1.1.3), x265 (4.1, 8-bit + 10-bit),
# libheif (1.23.7), and crates/negs-libheif/src/shim.cpp used on desktop/Android.
#
# Requires Emscripten SDK (emcc / em++ / emar) on PATH.
set -euo pipefail
cd "$(dirname "$0")/.."

command -v em++ >/dev/null 2>&1 || {
  echo "Emscripten (em++) not found. Install and source emsdk_env.sh first." >&2
  exit 1
}

out_dir="web/pkg-heif"
work_dir="target/wasm-heif-build"
gen_inc="$work_dir/include"
mkdir -p "$out_dir" "$gen_inc/libde265" "$gen_inc/libheif" "$work_dir/obj/de265" "$work_dir/obj/x265_8" "$work_dir/obj/x265_10" "$work_dir/obj/heif"

cat > "$gen_inc/libde265/de265-version.h" <<'EOF'
#ifndef LIBDE265_VERSION_H
#define LIBDE265_VERSION_H
#define LIBDE265_NUMERIC_VERSION 0x01010300
#define LIBDE265_VERSION "1.1.3"
#endif
EOF

cat > "$gen_inc/x265_config.h" <<'EOF'
#ifndef X265_CONFIG_H
#define X265_CONFIG_H
#define X265_BUILD 215
#endif
EOF

cat > "$gen_inc/libheif/heif_version.h" <<'EOF'
#ifndef LIBHEIF_HEIF_VERSION_H
#define LIBHEIF_HEIF_VERSION_H
#define LIBHEIF_NUMERIC_VERSION ((1<<24) | (23<<16) | (7<<8) | 0)
#define LIBHEIF_VERSION "1.23.7"
#define LIBHEIF_PLUGIN_DIRECTORY ""
#endif
EOF

common_flags=(-O3 -fexceptions -sUSE_PTHREADS=0 -w)

echo "Building libde265 (wasm)..."
de265_objs=()
for src in vendor/libde265/libde265/*.cc; do
  name="$(basename "$src" .cc)"
  [[ "$name" == "en265" ]] && continue
  obj="$work_dir/obj/de265/$name.o"
  em++ "${common_flags[@]}" -std=c++17 \
    -Ivendor/libde265 -Ivendor/libde265/libde265 -I"$gen_inc" \
    -DLIBDE265_STATIC_BUILD -DHAVE_STDINT_H=1 -DDE265_LOG_ERROR \
    -c "$src" -o "$obj"
  de265_objs+=("$obj")
done

build_x265() {
  local variant="$1"
  shift
  echo "Building x265 $variant (wasm)..."
  local objs=()
  for src in vendor/x265/source/common/*.cpp vendor/x265/source/encoder/*.cpp; do
    name="$(basename "$src" .cpp)"
    [[ "$name" == "winxp" ]] && continue
    local obj="$work_dir/obj/x265_${variant}/$(basename "$(dirname "$src")")_${name}.o"
    em++ "${common_flags[@]}" -std=c++14 \
      -Ivendor/x265/source -Ivendor/x265/source/common -Ivendor/x265/source/encoder -I"$gen_inc" \
      -DX265_VERSION=4.1 -DHAVE_INT_TYPES_H=1 -DENABLE_ASSEMBLY=0 \
      -DENABLE_HDR10_PLUS=0 -DENABLE_SVT_HEVC=0 -DENABLE_ALPHA=0 \
      -DENABLE_MULTIVIEW=0 -DENABLE_SCC_EXT=0 -DENABLE_LIBVMAF=0 \
      -DX265_BUILD=215 -DNO_ATOMICS=1 -DHAVE_STRTOK_R=1 \
      "$@" -c "$src" -o "$obj"
    objs+=("$obj")
  done
  eval "x265_${variant}_objs=(\"\${objs[@]}\")"
}

build_x265 10 -DHIGH_BIT_DEPTH=1 -DX265_DEPTH=10 -DEXPORT_C_API=0 -DX265_NS=x265_10bit
build_x265 8  -DHIGH_BIT_DEPTH=0 -DX265_DEPTH=8  -DEXPORT_C_API=1 -DLINKED_10BIT=1 -DX265_NS=x265

echo "Building libheif + shim (wasm)..."
heif_objs=()
while IFS= read -r src; do
  name="$(basename "$src" .cc)"
  [[ "$name" == "heif_experimental" || "$name" == "plugins_unix" || "$name" == "plugins_windows" ]] && continue
  rel="${src#vendor/libheif/libheif/}"
  obj="$work_dir/obj/heif/${rel//\//_}.o"
  em++ "${common_flags[@]}" -std=c++20 \
    -Ivendor/libheif -Ivendor/libheif/libheif -Ivendor/libheif/libheif/api \
    -Ivendor/libde265 -Ivendor/x265/source -I"$gen_inc" \
    -DLIBHEIF_STATIC_BUILD -DLIBDE265_STATIC_BUILD \
    -DHAVE_LIBDE265=1 -DHAVE_X265=1 -DENABLE_PLUGIN_LOADING=0 \
    -DENABLE_MULTITHREADING_SUPPORT=0 -DHAVE_BIT=1 -DHAVE_UNISTD_H=1 \
    -c "$src" -o "$obj"
  heif_objs+=("$obj")
done < <(find vendor/libheif/libheif -name '*.cc' | sort)

shim_obj="$work_dir/obj/heif/negs_shim.o"
em++ "${common_flags[@]}" -std=c++20 \
  -Ivendor/libheif -Ivendor/libheif/libheif -Ivendor/libheif/libheif/api \
  -Ivendor/libde265 -Ivendor/x265/source -I"$gen_inc" \
  -DLIBHEIF_STATIC_BUILD -DLIBDE265_STATIC_BUILD \
  -DHAVE_LIBDE265=1 -DHAVE_X265=1 -DENABLE_PLUGIN_LOADING=0 \
  -c crates/negs-libheif/src/shim.cpp -o "$shim_obj"
heif_objs+=("$shim_obj")

echo "Linking $out_dir/heif.js + heif.wasm..."
em++ -O3 -fexceptions \
  "${heif_objs[@]}" "${de265_objs[@]}" "${x265_8_objs[@]}" "${x265_10_objs[@]}" \
  -sMODULARIZE=1 \
  -sEXPORT_ES6=1 \
  -sALLOW_MEMORY_GROWTH=1 \
  -sMAXIMUM_MEMORY=2147483648 \
  -sEXPORTED_FUNCTIONS='["_malloc","_free","_negs_heif_init","_negs_heif_probe","_negs_heif_read_exif","_negs_heif_decode_into","_negs_heif_encode_into","_negs_heif_free_decoded","_negs_heif_free_encoded","_negs_heif_free_bytes","_negs_heif_free_string"]' \
  -sEXPORTED_RUNTIME_METHODS='["HEAPU8","HEAPU32","getValue","setValue","UTF8ToString"]' \
  -o "$out_dir/heif.js"

ls -lh "$out_dir/heif.js" "$out_dir/heif.wasm"

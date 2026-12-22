#!/usr/bin/env bash
# Compila whisper.cpp (submódulo fijado src-tauri/vendor/whisper.cpp) y el
# bridge C ABI de Notia para Linux x86_64: backend Vulkan (se carga solo si
# hay un driver Vulkan) y todas las variantes de CPU (el bridge carga la mejor
# que admite el procesador). Equivale a build-whisper-runtime.ps1 en Windows.
set -euo pipefail
SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"
SOURCE="$ROOT/src-tauri/vendor/whisper.cpp"
WRAPPER="$ROOT/src-tauri/resources/whisper/runtime"
OUTPUT="$WRAPPER/linux-x86_64"
BUILD="${XDG_CACHE_HOME:-$HOME/.cache}/notia-native-build/whisper-linux"

[[ -f "$SOURCE/CMakeLists.txt" ]] || {
  echo 'Inicialice whisper.cpp con git submodule update --init src-tauri/vendor/whisper.cpp.' >&2; exit 1; }
command -v cmake >/dev/null || { echo 'CMake 3.22 o posterior es obligatorio para compilar whisper.cpp.' >&2; exit 1; }
command -v glslc >/dev/null || { echo 'Falta glslc (shaderc) para compilar el backend Vulkan.' >&2; exit 1; }
[[ -f /usr/include/vulkan/vulkan.h ]] || { echo 'Faltan los headers de Vulkan (vulkan-headers).' >&2; exit 1; }

rm -rf -- "$BUILD"
# $ORIGIN: el bridge encuentra whisper y ggml en su propia carpeta, nunca en
# las rutas del sistema ni en las de otro runtime ggml.
cmake -S "$WRAPPER" -B "$BUILD" \
  -DWHISPER_SOURCE="$SOURCE" \
  -DCMAKE_BUILD_TYPE=Release \
  -DGGML_VULKAN=ON \
  -DGGML_CPU_ALL_VARIANTS=ON \
  -DCMAKE_BUILD_WITH_INSTALL_RPATH=ON \
  '-DCMAKE_INSTALL_RPATH=$ORIGIN'
cmake --build "$BUILD" --config Release --target notia_whisper --parallel

mkdir -p -- "$OUTPUT"
find "$OUTPUT" -maxdepth 1 -type f -name '*.so*' -delete
# Cada librería se copia con su soname (libnotia_stt_whisper.so.1), que es lo
# que buscan las demás; sin symlinks, que el bundle no conserva.
while IFS= read -r -d '' library; do
  soname="$(objdump -p "$library" | awk '/SONAME/ { print $2 }')"
  cp -f -- "$library" "$OUTPUT/${soname:-$(basename -- "$library")}"
done < <(find "$BUILD" -type f \( -name 'libnotia_whisper.so' -o -name 'libnotia_stt_*.so*' \) -print0)
[[ -f "$OUTPUT/libnotia_whisper.so" ]] || { echo 'No se encontro libnotia_whisper.so en la compilación.' >&2; exit 1; }
[[ -f "$OUTPUT/libnotia_stt_ggml-vulkan.so" ]] || { echo 'El runtime se compiló sin libnotia_stt_ggml-vulkan.so.' >&2; exit 1; }
echo "Runtime whisper.cpp instalado en $OUTPUT"

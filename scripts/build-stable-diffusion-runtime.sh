#!/usr/bin/env bash
# Compila sd-cli de stable-diffusion.cpp (submódulo fijado
# src-tauri/vendor/stable-diffusion.cpp) para Linux x86_64 con el backend
# Vulkan, para generar y editar imágenes con Qwen-Image 2.1 Turbo. Notia lo
# ejecuta como un proceso aparte. Equivale a build-stable-diffusion-runtime.ps1
# en Windows.
set -euo pipefail
SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"
SOURCE="$ROOT/src-tauri/vendor/stable-diffusion.cpp"
OUTPUT="$ROOT/src-tauri/resources/stable-diffusion/runtime/linux-x86_64"
BUILD="${XDG_CACHE_HOME:-$HOME/.cache}/notia-native-build/stable-diffusion-linux"

[[ -f "$SOURCE/ggml/CMakeLists.txt" ]] || {
  echo 'Inicialice stable-diffusion.cpp con git submodule update --init --recursive src-tauri/vendor/stable-diffusion.cpp.' >&2; exit 1; }
command -v cmake >/dev/null || { echo 'CMake 3.22 o posterior es obligatorio para compilar stable-diffusion.cpp.' >&2; exit 1; }
command -v glslc >/dev/null || { echo 'Falta glslc (shaderc) para compilar el backend Vulkan.' >&2; exit 1; }
[[ -f /usr/include/vulkan/vulkan.h ]] || { echo 'Faltan los headers de Vulkan (vulkan-headers).' >&2; exit 1; }

rm -rf -- "$BUILD"
# Estático: sd-cli no depende de otro ggml del sistema ni de los de Whisper y
# Qwen3-TTS. $ORIGIN por si quedara alguna biblioteca propia junto a él.
cmake -S "$SOURCE" -B "$BUILD" \
  -DCMAKE_BUILD_TYPE=Release \
  -DSD_VULKAN=ON \
  -DSD_BUILD_EXAMPLES=ON \
  -DSD_WEBM=OFF \
  -DSD_BUILD_SHARED_LIBS=OFF \
  -DBUILD_SHARED_LIBS=OFF \
  -DCMAKE_BUILD_WITH_INSTALL_RPATH=ON \
  '-DCMAKE_INSTALL_RPATH=$ORIGIN'
cmake --build "$BUILD" --config Release --target sd-cli --parallel

EXECUTABLE="$(find "$BUILD" -type f -name sd-cli -perm -u+x | head -n 1)"
[[ -n "$EXECUTABLE" ]] || { echo 'No se encontro sd-cli en la compilación.' >&2; exit 1; }
mkdir -p -- "$OUTPUT"
find "$OUTPUT" -maxdepth 1 -type f \( -name 'sd-cli' -o -name '*.so*' \) -delete
cp -f -- "$EXECUTABLE" "$OUTPUT/sd-cli"
chmod 755 "$OUTPUT/sd-cli"
# Con bibliotecas estáticas no debería haber .so propias; si las hay, viajan junto al ejecutable.
while IFS= read -r -d '' library; do
  cp -f -- "$library" "$OUTPUT/"
done < <(find "$(dirname -- "$EXECUTABLE")" -maxdepth 1 -type f -name '*.so*' -print0)
echo "sd-cli instalado en $OUTPUT"

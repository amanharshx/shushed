#!/bin/bash
# Downloads the voice network (DPDFNet8, Apache-2.0) and the speaker model (VoxLock Attunz A50, Apache-2.0) at pinned
# revisions, and the license of ONNX Runtime, which runs the speaker model. Checks everything.
set -euo pipefail
cd "$(dirname "$0")/.."

# The engine in vendor/dpdfnet is from the same commit.
dpdfnet="https://raw.githubusercontent.com/ceva-ip/DPDFNet/8f26a6edbd0199778c19af83ac91672b4ed48ed6"
attunz="https://huggingface.co/KTrox/VoxLock-Attunz/resolve/5e1aa5ad870f069fd8b00dadbefd08451b7ccab2"
onnxruntime="https://raw.githubusercontent.com/microsoft/onnxruntime/v1.31.0"
new="$(mktemp -d)"
trap 'rm -rf "$new"' EXIT
mkdir "$new/models"
fetch() { curl -fL --retry 3 --retry-all-errors --connect-timeout 15 -o "$new/models/$2" "$1"; }

fetch "$dpdfnet/optimized_inference/models/dpdfnet8_48khz_hr/weights.f32" dpdfnet8_48khz_hr.f32
for file in onnx/voxlock_attunz_a50/{enroll,chunk_int8}.onnx LICENSE NOTICE; do
  fetch "$attunz/$file" "${file##*/}"
done
for file in LICENSE ThirdPartyNotices.txt; do
  fetch "$onnxruntime/$file" "onnxruntime-$file"
done

# Nothing gets into models/ before it has been checked.
sums="$PWD/scripts/models.sha256"
(cd "$new" && shasum -a 256 -c "$sums")
mkdir -p models
mv "$new"/models/* models/

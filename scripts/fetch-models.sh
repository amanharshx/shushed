#!/bin/bash
# Downloads the speaker model (VoxLock Attunz A50, Apache-2.0) at a pinned revision and checks it.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p models

from="https://huggingface.co/KTrox/VoxLock-Attunz/resolve/5e1aa5ad870f069fd8b00dadbefd08451b7ccab2"
curl -fL --retry 2 -o models/enroll.onnx "$from/onnx/voxlock_attunz_a50/enroll.onnx"
curl -fL --retry 2 -o models/chunk_int8.onnx "$from/onnx/voxlock_attunz_a50/chunk_int8.onnx"
curl -fL --retry 2 -o models/LICENSE "$from/LICENSE"
curl -fL --retry 2 -o models/NOTICE "$from/NOTICE"

shasum -a 256 -c - <<'EOF'
e1565f3dbd1ef0b8fc95f81745a6da3bb164052761b423fa72421a2d4189200c  models/enroll.onnx
7c5c513b3026e7fb3c50db6c3739c3aa117903d68df8c779ac13ee8603304fd1  models/chunk_int8.onnx
EOF

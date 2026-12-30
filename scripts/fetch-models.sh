#!/bin/bash
# Downloads the speaker model (VoxLock Attunz A50, Apache-2.0) at a pinned revision and checks it.
set -euo pipefail
cd "$(dirname "$0")/.."

from="https://huggingface.co/KTrox/VoxLock-Attunz/resolve/5e1aa5ad870f069fd8b00dadbefd08451b7ccab2"
new="$(mktemp -d)"
trap 'rm -rf "$new"' EXIT
mkdir "$new/models"
for file in onnx/voxlock_attunz_a50/{enroll,chunk_int8}.onnx LICENSE NOTICE; do
  curl -fL --retry 3 --retry-all-errors --connect-timeout 15 -o "$new/models/${file##*/}" "$from/$file"
done

# Nothing gets into models/ before it has been checked.
sums="$PWD/scripts/models.sha256"
(cd "$new" && shasum -a 256 -c "$sums")
mkdir -p models
mv "$new"/models/* models/

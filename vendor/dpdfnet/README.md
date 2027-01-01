# Ceva's engine for DPDFNet8

The voice network in Shushed is DPDFNet8 by Ceva. This folder holds the engine that Ceva wrote for it, in C. It comes from
[`optimized_inference`](https://github.com/ceva-ip/DPDFNet/tree/8f26a6edbd0199778c19af83ac91672b4ed48ed6/optimized_inference)
in Ceva's repository, at commit `8f26a6e`, and is under the Apache License 2.0, see [LICENSE](LICENSE).
On an M4 it needs 0.9 ms for an answer where ONNX Runtime needs 3.3 ms.

- `src/` is Ceva's code. Only the files for the bigger of their two networks are here, without the assembly for Intel chips.
- `arm/immintrin.h` is ours, and under Shushed's own license. Ceva's code is written with instructions that only Intel chips have. This file says what they mean on an Apple chip.
- `scripts/fetch-models.sh` downloads the numbers that the network has learned, `weights.f32`, from the same commit.

## What we changed in `src/`

Each changed file says so in its first line.

- `int8_kernels.inc`: an M1 can multiply groups of bytes only when both have a sign, so the sound in the network is moved from 0..254 to -128..126. The result is the same. One block of Intel assembly is now in C.
- `generated_model.c` and `full_model.h`: `dpdf_model_process` also gives out the gains and the filter that it has decided on. Shushed carries them out itself, which saves 20 ms.

## To take a newer version

Copy the files again, repeat these changes, and run `cargo test --release`. Then compare what is heard before and after, as [CONTRIBUTING.md](../../CONTRIBUTING.md) asks for.

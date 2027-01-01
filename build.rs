//! Compiles Ceva's engine for the voice network, see vendor/dpdfnet/README.md.

fn main() {
    let folder = "vendor/dpdfnet";
    println!("cargo:rerun-if-changed={folder}");
    let files = [
        "avx2",
        "dpdf_dprnn",
        "extended_ops",
        "fp16",
        "full_ops",
        "generated_model",
        "int8",
    ];
    cc::Build::new()
        // It stands for the instructions of Intel chips that Ceva's code is written with, in every file.
        .include(format!("{folder}/arm"))
        .flag("-include")
        .flag(format!("{folder}/arm/immintrin.h"))
        .include(format!("{folder}/src"))
        .files(files.map(|file| format!("{folder}/src/{file}.c")))
        .define("DPDF_MODEL_SIZE", "8")
        .define("DPDF_X86_DISPATCH", None)
        // A slow network would be of no use, not even in a test.
        .opt_level(3)
        .flag("-ffp-contract=off")
        .flag("-fno-math-errno")
        .compile("dpdfnet");
}

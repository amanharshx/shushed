# Contributing

Bug reports, ideas and pull requests are welcome.

## Reporting a bug

Use the [bug form](https://github.com/amanharshx/shushed/issues/new/choose). Sound is hard to describe, so a link to the video and the time in it helps most.

## Building

You need a Mac with Apple silicon, Xcode's command line tools (`xcode-select --install`) and [Rust](https://rustup.rs) 1.92 or later.

```bash
./scripts/bundle.sh                 # builds "target/Shushed.app"
open "target/Shushed.app"
```

The filter only gets the audio permission when it runs as an app, so `cargo run` is not enough.

## Before you open a pull request

```bash
cargo fmt --check
cargo clippy --locked --all-targets --release -- -D warnings
cargo test --locked --release           # needs the networks, which bundle.sh downloads
python3 scripts/licenses.py /dev/null   # if you added or updated a package
```

GitHub runs the same.

These rules keep the app what it is:

- **Delay comes first.** Nothing may make the sound later without a very good reason. Measure it with the self-test, see [Repeat it yourself](docs/benchmarks.md#repeat-it-yourself).
- **The audio callback never waits.** No memory allocation, no lock it could wait for, no file, no log.
- **Nothing is saved and nothing is sent.** The app has no network code.
- **No raw sound slips through** when the mode, the output or the filter changes.
- If you change what is heard, say what you measured before and after. `shushed clean` filters a file with the same code.

## Where things are

| File | What it does |
|---|---|
| `src/hal.rs` | Core Audio: taps, the private device, the callback |
| `src/apps.rs` | The apps that play sound, and which of them keep their own |
| `src/engine.rs` | One running filter, from the tap to the speakers |
| `src/isolate.rs` | Apple's voice isolation |
| `src/dpdf.rs`, `src/network.rs` | DPDFNet8, the network that takes music out, and the thread that brings its answers in time |
| `src/cover.rs` | Helps out where the network takes a voice for noise |
| `vendor/dpdfnet`, `build.rs` | The engine that Ceva wrote for the network, and how it gets into the app |
| `src/speaker.rs`, `src/attunz.rs` | Main Speaker: who is talking, and the model that follows them |
| `src/controller.rs`, `src/recovery.rs` | Starts, stops and replaces filters without a gap, when to try again after something went wrong, and how much work the network gets |
| `src/app.rs`, `src/window.rs`, `src/scope.rs` | The app, its window, and the moving picture |
| `src/permission.rs` | Asks macOS whether the app may hear others |
| `scripts/clean-mac.py` | Tries the finished app on a fresh Mac at GitHub before every release |

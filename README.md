<div align="center">

<img src="assets/readme/icon.png" width="112" alt="">

# Shushed

**Removes background music and noise from any app on your Mac, live.**

[![CI](https://github.com/amanharshx/shushed/actions/workflows/ci.yml/badge.svg)](https://github.com/amanharshx/shushed/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/amanharshx/shushed)](https://github.com/amanharshx/shushed/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-lightgrey.svg)](LICENSE)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/demo-dark.webp">
  <img src="assets/readme/demo-light.webp" width="440" alt="The app's window while a video plays. Grey bars show everything that plays, and red bars show the voice that is left.">
</picture>

The grey bars show what is playing. The red bars show what you hear.

</div>

Shushed captures whatever your Mac is playing, keeps the voices, and plays them 65 ms behind the video. It can also keep only the main speaker, 112 ms behind. It works with any app or browser. Everything runs on your Mac, and the sound is never saved or sent anywhere.

[Get it](#get-it) · [Use it](#use-it) · [How well it works](#how-well-it-works) · [Questions](#questions) · [How it works](#how-it-works) · [Check it yourself](#check-it-yourself)

## Get it

You need a Mac with Apple silicon (M1 or later) and macOS 14.4 or later. Shushed was tested on macOS 15, 26 and 27.

With [Homebrew](https://brew.sh):

```bash
brew install --cask amanharshx/tap/shushed
```

Without Homebrew:

1. Download `Shushed.zip` from the [latest release](https://github.com/amanharshx/shushed/releases/latest), open it, and drag Shushed to Applications.
2. Open Shushed. Apple has not checked the app, so macOS blocks it the first time. Press **Done**.
3. In System Settings, go to **Privacy & Security**, scroll down to **Security**, and press **Open Anyway**.

The first time Shushed opens, press **Continue** in its window. macOS then asks for permission to record system audio. Shushed needs it to capture what other apps play, so press **Allow**. If you pressed **Don't Allow**, the window shows you where to change it.

### Build it yourself

You also need Xcode's command line tools (`xcode-select --install`) and [Rust](https://rustup.rs) 1.92 or later.

```bash
git clone https://github.com/amanharshx/shushed.git
cd shushed
./scripts/bundle.sh
open "target/Shushed.app"
```

The first build downloads the 32 MB speaker model. If your Mac has no signing certificate, macOS asks for the audio permission again after every build.

## Use it

| Mode | What you hear | Delay |
|---|---|---|
| Off | Everything, unchanged | none |
| Voices | Every voice, without music or noise | 65 ms |
| Main Speaker | The main speaker and the person they talk with, without singing or background voices | 112 ms |

In the tests behind [ITU-R BT.1359](https://www.itu.int/rec/R-REC-BT.1359/en), viewers noticed late sound from about 125 ms. Both modes stay below that, so the voice still matches the lips.

- **Background** mixes part of the original sound back in.
- **Apps** lists the apps that have played sound. Turn one off there to hear it unfiltered.
- **Hold to Hear the Original** plays the original sound for as long as you hold it.
- **⌃⌘V** turns the filter on and off from any app.
- Shushed keeps running in the menu bar after you close the window. You can quit it there.

### Main Speaker

For the first 3 to 6 seconds of speech you hear everyone. After that you hear the main speaker and one person who takes turns with them.

- You hear a new person within a second if they are as loud as the main speaker. Someone quieter has to talk alone for 1 to 5 seconds first. The quieter they are, the longer it takes.
- A quieter voice that keeps talking in the main speaker's short pauses counts as background and is removed.
- If nothing plays for a second, you hear everyone again. This ends when someone Shushed already follows has talked for two thirds of a second. With new speakers, for example in another video, it takes 3 to 6 seconds again.
- **Choose Speaker Again**, in the window and the menus, starts over.

## How well it works

The table shows how much quieter Shushed makes the background. "In the pauses" means while the speaker is silent, and "under the voice" means while they talk. A sound that is 10 dB quieter seems about half as loud.

| Background | Mode | In the pauses | Under the voice |
|---|---|---|---|
| Music, 12 dB quieter than the voice | Voices | 33 dB | 16 dB |
| Music, as loud as the voice | Voices | 38 dB | 23 dB |
| Music, 6 dB louder than the voice | Voices | 34 dB | 26 dB |
| A second person, 6 dB quieter | Main Speaker | 61 dB | 20 dB |
| A second person and music, 3 dB quieter | Main Speaker | 52 dB | 17 dB |
| A song with singing, 5 dB quieter | Main Speaker | 16 dB | 20 dB |
| A song with singing, as loud as the voice | Main Speaker | 5 dB | 9 dB |

Each music row is the median of 12 clips, with 12 different readers and five pieces of music. The other rows are one clip each. In Main Speaker, music gets 37 to 45 dB quieter in the pauses.

When the music is loud, Shushed also removes some of the voice. With music as loud as the voice, 5% of the voice ends up more than 10 dB too quiet. With music 6 dB louder, it is 13%.

The Voices mode does not remove singing or other people, because they are voices too. In Main Speaker, singing comes back while the speaker is silent. That takes less than a second if the singing is as loud as the speaker, and up to 5 seconds if it is quieter.

Both modes lose some speech in conversations. The test has 23 scenes with 660 seconds of speech. The scenes include interviews, quick turns, three people, someone who keeps saying "mm", laughter, applause, and people or songs in the background. Main Speaker lost 60 seconds and Voices lost 39. Speech counts as lost when it is more than 10 dB too quiet, which also happens where a louder sound covers it.

| While playing | Power | Memory |
|---|---|---|
| Voices | too little to measure | 20 MB |
| Main Speaker | about 1 W | 165 MB |

Power is the extra power that the whole processor uses while Shushed runs. It was read from the processor's own sensor, in runs with and without the app in random order. The Mac was in use during the runs, so the numbers are accurate to about half a watt. macOS itself reports 0.04 W for Voices, and about the same again while the window is visible.

All of this was measured on an M4 MacBook Air with macOS 27. On GitHub's virtual Macs with macOS 15 and 26, Shushed also switches to a new sound output within about a second and recovers when macOS restarts its audio service.

Shushed has not been tested on macOS 14, with real Bluetooth headphones, or across sleep and wake. The sample rates of Bluetooth headphones do work.

## Questions

**Does it record anything?** No. macOS calls it recording because Shushed captures what other apps play. The sound stays in memory and is never written to a file. The app has no network code. It saves only your settings, such as the mode and the apps you turned off. While an app captures the sound of others, macOS shows a coloured dot in the menu bar.

**What about calls?** Shushed filters what you hear. It does not use your microphone. If the other people hear an echo of themselves, turn the call app off under **Apps**. Calls have not been tested yet.

**Why is the sound a little late?** Apple's voice isolation needs the next 56 ms of sound to separate a voice from music. Capturing and playing the sound takes about 9 ms more. Main Speaker runs a second model, which adds 47 ms.

**Does it run on Intel Macs?** No. The library that runs the speaker model exists only for Apple silicon.

**Why is it not in the App Store?** macOS has no public function that checks this audio permission, so Shushed uses two private ones. The App Store does not allow that.

## How it works

1. A Core Audio process tap captures what every other app plays and mutes the original. If Shushed quits or crashes, macOS unmutes the other apps.
2. Apple's voice isolation, `AUSoundIsolation`, removes everything that is not a voice. It gets mono sound, because stereo would add 20 ms.
3. In Main Speaker, [VoxLock Attunz](https://huggingface.co/KTrox/VoxLock-Attunz) follows each known voice separately. That shows who is talking and whether it is someone new. The model runs on its own thread. If its answer is late, Shushed plays every voice, so the sound does not drop out.
4. The audio callback that captured the sound also plays the result.

When you switch between Voices and Main Speaker, a second filter starts. It runs silently until it is ready and then fades in, so you do not hear the music in between. After 10 seconds without sound the callback pauses, and your Mac can sleep.

Shushed is written in Rust, and its window uses AppKit.

## Check it yourself

[Build the app](#build-it-yourself) first.

```bash
cargo test --release

# Rebuild the music rows of the table. This downloads the voices and
# the music, and it needs numpy, scipy and soundfile.
python3 scripts/measure.py

# Filter a file with the same code
target/release/shushed clean in.wav out.wav --main-speaker

# Save a picture of the window in every state
target/release/shushed preview clip.wav folder

# Measure the live path. You hear nothing if the clip starts with
# a second of silence.
open -n -W "target/Shushed.app" --stdout log.txt --args selftest "$PWD/clip.wav" "$PWD" --main-speaker
```

The self-test plays the clip, filters it live, and saves both versions as `original.wav` and `voice.wav`. It prints the shift between them, which is the delay.

Before each release, [`scripts/clean-mac.py`](scripts/clean-mac.py) tests the finished app on GitHub's virtual Macs with macOS 15 and 26. It answers the permission prompt, plays a clip in Chrome, uses both modes, changes the sound output, quits the app at many moments, and measures how much music is left.

## Contributing

[Open an issue](https://github.com/amanharshx/shushed/issues/new/choose) for bugs and ideas. [CONTRIBUTING.md](CONTRIBUTING.md) explains how the code is organised, and [SECURITY.md](SECURITY.md) explains how to report a security problem in private.

## License and credits

Shushed is under the [MIT license](LICENSE).

The speaker model is [VoxLock Attunz](https://huggingface.co/KTrox/VoxLock-Attunz) A50 by Attunz. It is based on [VoxLock](https://github.com/arbazsiddiqui/voxlock) by Arbaz Siddiqui. Both are Apache-2.0. Before you use the model in something you sell, read its [notice](https://huggingface.co/KTrox/VoxLock-Attunz/blob/main/NOTICE) about the recordings it was trained on. The app's menu shows the licenses of everything inside it, under **Licenses**.

The measurements use voices from [LibriSpeech](https://www.openslr.org/12) and music from the examples of [librosa](https://librosa.org).

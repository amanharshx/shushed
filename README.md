<div align="center">

<img src="assets/readme/icon.png" width="112" alt="">

# Vacuum BG

**Hear the voice, not the music. In any app on your Mac, live.**

[![CI](https://github.com/amanharshx/vacuum-bg/actions/workflows/ci.yml/badge.svg)](https://github.com/amanharshx/vacuum-bg/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/amanharshx/vacuum-bg)](https://github.com/amanharshx/vacuum-bg/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-lightgrey.svg)](LICENSE)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/demo-dark.webp">
  <img src="assets/readme/demo-light.webp" width="440" alt="The app's window while a video plays. Grey bars show everything that plays, red bars show the voice that is left.">
</picture>

Grey is what plays. Red is what you hear.

</div>

Vacuum BG takes the music and noise out of whatever your Mac is playing, before the sound reaches your ears. It works with every app and browser and runs 65 ms behind the video, or 112 ms if you want only the main speaker. Everything happens on your Mac: the sound is never saved, and nothing is sent anywhere.

[Get it](#get-it) · [Use it](#use-it) · [How well it works](#how-well-it-works) · [Questions](#questions) · [How it works](#how-it-works) · [Check it yourself](#check-it-yourself)

## Get it

You need a Mac with Apple silicon (M1 or later) and macOS 14.4 or later. It has been tried on macOS 15, 26 and 27.

With [Homebrew](https://brew.sh), run this and then open **Vacuum BG** from Applications:

```bash
brew install --cask amanharshx/tap/vacuum-bg
```

Without Homebrew:

1. Download `Vacuum-BG.zip` from the [latest release](https://github.com/amanharshx/vacuum-bg/releases/latest), open it, and drag **Vacuum BG** to Applications.
2. Open the app. Apple has not checked it, so macOS refuses the first time. Press **Done**.
3. In System Settings, go to **Privacy & Security**, scroll down to **Security**, and press **Open Anyway**.

Then press **Continue** in the window. macOS asks whether the app may record system audio, which is its name for hearing what other apps play. Press **Allow**. If you press **Don't Allow**, the window shows you where to change that.

### Build it yourself

You also need Xcode's command line tools (`xcode-select --install`) and [Rust](https://rustup.rs) 1.92 or later.

```bash
git clone https://github.com/amanharshx/vacuum-bg.git
cd vacuum-bg
./scripts/bundle.sh
open "target/Vacuum BG.app"
```

The first build also downloads the speaker model (32 MB). If your Mac has no signing certificate, macOS asks for the audio permission again after every build.

## Use it

| Mode | What you hear | Behind the video |
|---|---|---|
| **Off** | Everything, untouched | |
| **Voices** | Every voice, without music or noise | 65 ms |
| **Main Speaker** | The main speaker and whoever they talk with, without singing or voices in the background | 112 ms |

People usually notice when sound is more than 125 ms late, so the voice still matches the lips.

- The **Background** slider leaves some of the music in, if you like.
- **Apps** lists what has been playing. Switch an app off there and it keeps its own sound.
- **Hold to Hear the Original** brings everything back for as long as you hold it.
- **⌃⌘V** turns the filter on and off from any app.
- Close the window, and the app keeps working from its menu bar item. Quit it there too.

### Main Speaker

For the first 3 to 6 seconds of talking you hear everyone. After that, only the people in front, up to two at a time:

- Someone new who is as loud as the main speaker is heard within a second. A quieter voice has to talk alone for 1 to 5 seconds first: the quieter, the longer.
- A quieter voice that fills the main speaker's short pauses counts as background and is not played.
- After a pause you hear everyone until someone the app knows has talked for two thirds of a second. In a new video that takes the first few seconds again. **Choose Speaker Again**, in the window and in the menus, forgets everyone.

## How well it works

The numbers say how much quieter the background is than in the original: "in the pauses" when the speaker is silent, "under the voice" while they talk. 10 dB sounds about half as loud.

| Background | Mode | In the pauses | Under the voice |
|---|---|---|---|
| Music, 12 dB quieter than the voice | Voices | 33 dB | 16 dB |
| Music, as loud as the voice | Voices | 38 dB | 23 dB |
| Music, 6 dB louder than the voice | Voices | 34 dB | 26 dB |
| A second person, 6 dB quieter | Main Speaker | 61 dB | 20 dB |
| A second person and music, 3 dB quieter | Main Speaker | 52 dB | 17 dB |
| A song with singing, 5 dB quieter | Main Speaker | 16 dB | 20 dB |
| A song with singing, as loud as the voice | Main Speaker | 5 dB | 9 dB |

Each music row is the middle value of 12 clips with different people reading, over five pieces of music. In Main Speaker, music gets 37 to 45 dB quieter in the pauses. The other rows are one clip each. Loud music costs some of the voice: when both are equally loud, 5 % of it ends up more than 10 dB too quiet, and with music 6 dB louder 13 %.

Voices keeps singing and other people, because they are voices too. In Main Speaker, singing comes back when the speaker is silent, as for any other voice: within a second if it is as loud, and after up to 5 seconds if it is quieter.

Conversations are harder, because a mode that follows people can lose some of what they say. On 23 test scenes with 660 seconds of speech (interviews, quick turns, three people, someone who keeps saying "mm", laughter and applause, people and songs in the background), Main Speaker loses 60 seconds and Voices 39. A moment counts as lost when the voice is more than 10 dB too quiet, which also happens where louder sound covers it.

| While playing | Power | Memory |
|---|---|---|
| Voices | too little to measure | 20 MB |
| Main Speaker | about 1 W | 165 MB |

Power is how much more the whole processor uses than without the app, read from its own sensor in random turns with and without it. The Mac was in use meanwhile, so this is good to about half a watt. By macOS's own count, Voices uses 0.04 W, and the window as much again while you can see it.

All of this was measured on an M4 MacBook Air with macOS 27. The app also passes a full trial on virtual Macs with macOS 15 and 26. There it follows a change of the sound output within about a second, and recovers by itself when macOS restarts its audio service.

**Not tested yet:** macOS 14, real Bluetooth headphones (their sample rates work), and sleep and wake.

## Questions

**Does it record anything?** No. macOS calls it recording because the app has to hear what others play. The sound goes from memory to your speakers and is never written to a file, and the app contains no code that could use the network. Only your settings are kept on your Mac, such as the mode and which apps you switched off. The coloured dot in the menu bar is macOS telling you that an app hears the others.

**What about calls?** It filters what you hear, not your microphone. If the others hear themselves as an echo, switch the call app off in the list. This has not been tested yet.

**Why is the sound a little late?** Apple's voice isolation needs to hear 56 ms ahead to tell a voice from music. The rest is the way to your speakers, and in Main Speaker a second model.

**Does it run on Intel Macs?** No. The library that runs the speaker model only exists for Apple silicon.

**Why is it not in the App Store?** To find out whether it may hear other apps, it uses two calls that Apple keeps private. The App Store does not allow them.

## How it works

1. A Core Audio process tap copies what every other app plays and mutes the original. If Vacuum BG quits or crashes, macOS gives the other apps their own sound back.
2. Apple's voice isolation (`AUSoundIsolation`) removes everything that is not a voice. It gets one channel, because two would add 20 ms.
3. In Main Speaker, [VoxLock Attunz](https://huggingface.co/KTrox/VoxLock-Attunz) follows each known voice by itself. So the app can tell at any time who is talking, and whether it is someone new. The model runs on its own thread. If it has no answer in time, every voice is played, so the sound never stops.
4. The voice is played in the same audio callback that captured it.

Switching between Voices and Main Speaker starts a second filter. It runs unheard until it is ready and then fades in, so no music slips through. When nothing has played for 10 seconds the callback pauses, and your Mac can sleep.

It is written in Rust. The window is AppKit, without a web view.

## Check it yourself

This part is for developers. Build the app first, see [Build it yourself](#build-it-yourself).

```bash
cargo test --release

# Rebuild the music rows of the table above, with voices and music from the internet (needs numpy, scipy and soundfile)
python3 scripts/measure.py

# Filter a file with the same code
target/release/vacuum-bg clean in.wav out.wav --main-speaker

# Draw the window in every state
target/release/vacuum-bg preview clip.wav folder

# Measure the live path. Start the clip with a second of silence and you will hear nothing.
open -n -W "target/Vacuum BG.app" --stdout log.txt --args selftest "$PWD/clip.wav" "$PWD" --main-speaker
```

The self-test plays the clip, filters it live, and records both side by side as `original.wav` and `voice.wav`. It prints the shift between them, which is the delay.

Before a release, GitHub tries the finished app on fresh Macs with macOS 15 and 26. It answers the permission prompt, plays a clip in Chrome, uses both modes, changes the sound output, quits at many moments, and measures how much music is left (`scripts/clean-mac.py`).

## Take part

Found a bug, or have an idea? [Open an issue](https://github.com/amanharshx/vacuum-bg/issues/new/choose). [CONTRIBUTING.md](CONTRIBUTING.md) explains how the code is organised, and [SECURITY.md](SECURITY.md) how to report a security problem in private.

## License and credits

Vacuum BG is free and open source under the [MIT license](LICENSE).

The speaker model is [VoxLock Attunz](https://huggingface.co/KTrox/VoxLock-Attunz) A50 by Attunz, based on [VoxLock](https://github.com/arbazsiddiqui/voxlock) by Arbaz Siddiqui. Both are Apache-2.0. Before you use the model in something you sell, read its [notice](https://huggingface.co/KTrox/VoxLock-Attunz/blob/main/NOTICE) about the recordings it was trained on. The licenses of everything inside the app are in its menu, under **Licenses**.

The measurements use voices from [LibriSpeech](https://www.openslr.org/12) and music from the examples of [librosa](https://librosa.org).

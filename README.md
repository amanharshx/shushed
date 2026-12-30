<div align="center">

<img src="assets/readme/icon.png" width="112" alt="">

# Vaccuum BG

**Hear the voice, not the music. In any app on your Mac, live.**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/demo-dark.webp">
  <img src="assets/readme/demo-light.webp" width="440" alt="The app's window while a video plays. Grey bars show everything that plays, red bars show the voice that is left.">
</picture>

Grey is what plays. Red is what you hear.

</div>

Vaccuum BG takes the music and noise out of whatever your Mac is playing, before the sound reaches your ears. It works with every app and browser and runs 65 ms behind the video, or 112 ms if you want only the main speaker. Everything happens on your Mac: nothing is saved, and nothing is sent anywhere.

[Run it](#run-it) · [Use it](#use-it) · [How well it works](#how-well-it-works) · [How it works](#how-it-works) · [Check it yourself](#check-it-yourself)

## Run it

There is no download yet, so you build the app yourself. You need macOS 14.4 or later and two free tools: Xcode's command line tools (`xcode-select --install`) and [Rust](https://rustup.rs) 1.92 or later.

```bash
git clone https://github.com/amanharshx/vaccuum-bg.git
cd vaccuum-bg
./scripts/bundle.sh
open "target/Vaccuum BG.app"
```

The first build also downloads the speaker model (32 MB). When you press **Continue** in the window, macOS asks for permission to record system audio. If your Mac has no signing certificate, macOS asks again after every build.

To keep the app, drag `Vaccuum BG.app` from the `target` folder to Applications.

## Use it

| Mode | What you hear | Behind the video |
|---|---|---|
| **Off** | Everything, untouched | |
| **Voices** | Every voice, without music or noise | 65 ms |
| **Main Speaker** | The main speaker and whoever they talk with, without singing or voices in the background | 112 ms |

People usually notice when sound is more than 125 ms late, so the voice still matches the lips.

- **Background** leaves some of the music in, if you like.
- **Apps** lists what has been playing. Switch an app off there and it keeps its own sound.
- **Hold to Hear the Original** brings everything back for as long as you hold it.
- **⌃⌘V** turns the filter on and off from any app.
- Close the window, and the app keeps working from the menu bar.

### Main Speaker

For the first 3 to 6 seconds of talking you hear everyone. After that, only the people in front, up to two at a time:

- Someone new who is as loud as the main speaker is heard within a second. A quieter voice has to talk alone for up to 5 seconds first.
- A quieter voice that fills the main speaker's short pauses counts as background and is not played.
- After a pause you hear everyone until someone the app knows has talked for almost a second. In a new video that takes the first few seconds again. **Choose Speaker Again** forgets everyone.

## How well it works

Measured on an M4 MacBook Air with audiobook voices mixed with music. The numbers say how much quieter the background is than in the original: "in the pauses" when the speaker is silent, "under the voice" while they talk. 10 dB sounds about half as loud. The first row covers two clips, the others one each.

| Background | Mode | In the pauses | Under the voice |
|---|---|---|---|
| Music, as loud as the voice | Voices | 36 to 46 dB | 13 to 23 dB |
| A second person, 6 dB quieter | Main Speaker | 61 dB | 20 dB |
| A second person and music, 3 dB quieter | Main Speaker | 52 dB | 17 dB |
| A song with singing, 5 dB quieter | Main Speaker | 16 dB | 20 dB |
| A song with singing, as loud as the voice | Main Speaker | 5 dB | 9 dB |

Voices keeps singing and other people, because they are voices too. In Main Speaker, singing comes back when the speaker is silent for 3 to 5 seconds.

Conversations are harder, because a mode that follows people can lose some of what they say. On 23 test scenes with 660 seconds of speech (interviews, quick turns, three people, someone who keeps saying "mm", laughter and applause, people and songs in the background), Main Speaker loses 60 seconds and Voices 39. A moment counts as lost when the voice is more than 10 dB too quiet, which also happens where louder sound covers it.

| While playing | Power | Memory |
|---|---|---|
| Voices | 0.04 W | 17 MB |
| Main Speaker, one person | 0.7 W | 210 MB |
| Main Speaker, two people | 1.6 W | 225 MB |

This is what macOS counts for the app itself, over 6 seconds and without the window. The window adds about 20 MB, and 0.04 W while you can see it.

**Not tested yet:** Bluetooth headphones, plugging real headphones in or out (so far only simulated: about a third of a second of silence, no music), sleep and wake, and live sound on any Mac other than an M4 MacBook Air with macOS 27. The tests also pass on macOS 15.

## How it works

1. A Core Audio process tap copies what every other app plays and mutes the original. If Vaccuum BG quits or crashes, macOS gives the other apps their own sound back.
2. Apple's voice isolation (`AUSoundIsolation`) removes everything that is not a voice. It gets one channel, because two would add 20 ms.
3. In Main Speaker, [VoxLock Attunz](https://huggingface.co/KTrox/VoxLock-Attunz) follows each known voice by itself. So the app can tell at any time who is talking, and whether it is someone new. The model runs on its own thread. If it has no answer in time, every voice is played, so the sound never stops.
4. The voice is played in the same audio callback that captured it.

Switching between Voices and Main Speaker starts a second filter. It runs unheard until it is ready and then fades in, so no music slips through. When nothing has played for 10 seconds the callback pauses, and your Mac can sleep.

It is written in Rust. The window is AppKit, without a web view.

## Check it yourself

This part is for developers.

```bash
cargo test --release

# Filter a file with the same code
target/release/vaccuum-bg clean in.wav out.wav --main-speaker

# Draw the window in every state
target/release/vaccuum-bg preview clip.wav folder

# Measure the live path. Start the clip with a second of silence and you will hear nothing.
open -n -W "target/Vaccuum BG.app" --stdout log.txt --args selftest "$PWD/clip.wav" "$PWD" --main-speaker
```

The self-test writes `original.wav` and `voice.wav`, recorded side by side. The shift between them is the delay. This is how the delays above were measured.

## Credits

The speaker model is VoxLock Attunz A50, based on [VoxLock](https://github.com/arbazsiddiqui/voxlock) by Arbaz Siddiqui. Both are Apache-2.0, and their license and notice are included in the app.

<div align="center">

<img src="assets/readme/icon.png" width="80" alt="">

# Shushed

**Removes background music and noise from any app on your Mac, live.**

<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/wave-dark.svg">
  <img src="assets/readme/wave-light.svg" width="720" alt="Ten seconds of a test clip. The upper row shows what plays, a voice with music. The lower row shows what you hear, the voice.">
</picture>
<br>
<sub>Ten seconds of a test clip, with music as loud as the voice. The pale bars are the part that was removed.</sub>
</p>

[Install](#install) · [Usage](#usage) · [Benchmarks](#benchmarks) · [How it works](#how-it-works) · [FAQ](#faq)

| What is playing | What you hear |
|---|---|
| A tutorial with music under it | The person explaining |
| A film with music louder than the dialogue | The dialogue |
| A video filmed next to traffic, wind or rain | The person talking |
| An interview with people talking in the background | The two people in it, with Main Speaker on |

</div>

Shushed is a free Mac app. It works with any other app or browser. Everything runs on your Mac, and the sound is never saved or sent anywhere.

## Install

With [Homebrew](https://brew.sh):

```bash
brew install --cask amanharshx/tap/shushed
```

Open Shushed and press **Continue**. When macOS asks for permission to record system audio, press **Allow**. Shushed needs it to capture what the other apps play.

You need a Mac with Apple silicon (M1 or later) and macOS 14.4 or later. Shushed was tested on macOS 15, 26 and 27. macOS 14 and real Bluetooth headphones have not been tested yet.

<details>
<summary>Install without Homebrew</summary>

1. Download `Shushed.zip` from the [latest release](https://github.com/amanharshx/shushed/releases/latest), open it, and drag Shushed to Applications.
2. Open Shushed. Apple has not checked the app, so macOS blocks it the first time. Press **Done**.
3. In System Settings, go to **Privacy & Security**, scroll down to **Security**, and press **Open Anyway**.

</details>

<details>
<summary>Build from source</summary>

You need Xcode's command line tools (`xcode-select --install`) and [Rust](https://rustup.rs) 1.92 or later.

```bash
git clone https://github.com/amanharshx/shushed.git
cd shushed
./scripts/bundle.sh
open "target/Shushed.app"
```

The first build downloads the 32 MB speaker model. If your Mac has no signing certificate, macOS asks for the audio permission again after every build.

</details>

## Usage

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/demo-dark.webp">
  <img src="assets/readme/demo-light.webp" align="right" width="400" alt="The app's window while a video plays. Grey bars show everything that plays, and red bars show the voice that is left.">
</picture>

Play something in any app and pick a mode, or **Off**.

- **Voices** removes music and noise. Singing stays, because it is a voice too.
- **Main Speaker** keeps the main speaker and the person they talk with. It also removes other voices and turns singing down.

The rest is optional.

- **Hold to Hear the Original** plays the original for as long as you hold it.
- **Background** mixes part of the original back in.
- **Apps** lists the apps that have played sound. Turn one off to hear it unfiltered.
- <kbd>⌃</kbd> <kbd>⌘</kbd> <kbd>V</kbd> turns the filter on and off from any app.

Shushed keeps running in the menu bar after you close the window. You can quit it there.

<details>
<summary>How Main Speaker chooses who you hear</summary>

For the first 3 to 6 seconds of speech you hear everyone. After that you hear the main speaker and one person who takes turns with them.

- You hear a new person within a second if they are as loud as the main speaker. Someone quieter has to talk alone for 1 to 5 seconds first. The quieter they are, the longer it takes.
- A quieter voice that keeps talking in the main speaker's short pauses counts as background and is removed.
- If nothing plays for a second, you hear everyone again. This ends when someone Shushed already follows has talked for two thirds of a second. With new speakers, for example in another video, it takes 3 to 6 seconds again.
- **Choose Speaker Again**, in the window and the menus, starts over.

</details>
<br clear="all">

## Benchmarks

<div align="center">

<picture><source media="(prefers-color-scheme: dark)" srcset="assets/readme/music-dark.svg"><img src="assets/readme/music-light.svg" width="236" alt="With music as loud as the voice, the music sounds about 14 times quieter when nobody talks and about 5 times quieter while someone talks."></picture>
<picture><source media="(prefers-color-scheme: dark)" srcset="assets/readme/delay-dark.svg"><img src="assets/readme/delay-light.svg" width="236" alt="Voices is 65 ms behind the video and Main Speaker 112 ms. Viewers notice late sound from about 125 ms."></picture>
<picture><source media="(prefers-color-scheme: dark)" srcset="assets/readme/voice-dark.svg"><img src="assets/readme/voice-light.svg" width="236" alt="With music as loud as the voice, 95% of the voice is kept. With quieter music it is 99%, and with louder music 87%."></picture>

</div>

The music and voice numbers are medians of 12 clips in the Voices mode, with music as loud as the voice. Viewers notice late sound from about 125 ms. Voices needs 20 MB of memory and so little power that the test could not measure it. Main Speaker needs 165 MB and about 1 W.

[The full measurements](docs/benchmarks.md) cover noise, conversations and singing, and show how to repeat them.

## How it works

<p align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/route-dark.svg">
  <img src="assets/readme/route-light.svg" width="720" alt="The sound of the other apps goes into Shushed. A Core Audio process tap captures it and mutes the original, Apple's voice isolation keeps the voices, and you hear them 65 or 112 ms later.">
</picture>
</p>

In Main Speaker, a second model learns the voices of the people talking and follows them. If Shushed quits or crashes, macOS unmutes the other apps.

<details>
<summary>More detail</summary>

1. A Core Audio process tap captures what every other app plays and mutes the original.
2. Apple's voice isolation, `AUSoundIsolation`, removes everything that is not a voice. It gets mono sound, because stereo would add 20 ms.
3. In Main Speaker, [VoxLock Attunz](https://huggingface.co/KTrox/VoxLock-Attunz) follows each known voice separately. That shows who is talking and whether it is someone new. The model runs on its own thread. If its answer is late, Shushed plays every voice, so the sound does not drop out.
4. The audio callback that captured the sound also plays the result.

When you switch between Voices and Main Speaker, a second filter starts. It runs silently until it is ready and then fades in, so you do not hear the music in between. After 10 seconds without sound the callback pauses, and your Mac can sleep.

Shushed is written in Rust, and its window uses AppKit.

</details>

## FAQ

<details>
<summary>Does it record anything?</summary>

No. macOS calls it recording because Shushed captures what other apps play. The sound stays in memory and is never written to a file. The app has no network code. It saves only your settings, such as the mode and the apps you turned off. While an app captures the sound of others, macOS shows a coloured dot in the menu bar.

</details>

<details>
<summary>I pressed Don't Allow. What now?</summary>

The window shows you where to change it in System Settings. Shushed starts by itself after that.

</details>

<details>
<summary>Does it remove singing?</summary>

Main Speaker turns it down while the speaker talks. The singing comes back when the speaker is silent. The Voices mode does not remove singing or other people, because they are voices too.

</details>

<details>
<summary>Why is the sound a little late?</summary>

Apple's voice isolation needs the next 56 ms of sound to separate a voice from music. Capturing and playing the sound takes about 9 ms more. Main Speaker runs a second model, which adds 47 ms. In the tests behind [ITU-R BT.1359](https://www.itu.int/rec/R-REC-BT.1359/en), viewers noticed late sound from about 125 ms, so the voice still matches the lips in both modes.

</details>

<details>
<summary>Can I use it in calls?</summary>

Calls have not been tested yet. Shushed filters what you hear and does not use your microphone. If the other people hear an echo of themselves, turn the call app off under **Apps**.

</details>

<details>
<summary>Does it run on Intel Macs?</summary>

No. The library that runs the speaker model exists only for Apple silicon.

</details>

<details>
<summary>Why is it not in the App Store?</summary>

macOS has no public function that checks this audio permission, so Shushed uses two private ones. The App Store does not allow that.

</details>

## Contributing

[Open an issue](https://github.com/amanharshx/shushed/issues/new/choose) for bugs and ideas. [CONTRIBUTING.md](CONTRIBUTING.md) explains the code, and [SECURITY.md](SECURITY.md) explains how to report a security problem in private.

## License

Shushed is under the [MIT license](LICENSE).

<details>
<summary>Credits</summary>

The speaker model is [VoxLock Attunz](https://huggingface.co/KTrox/VoxLock-Attunz) A50 by Attunz. It is based on [VoxLock](https://github.com/arbazsiddiqui/voxlock) by Arbaz Siddiqui. Both are Apache-2.0. Before you use the model in something you sell, read its [notice](https://huggingface.co/KTrox/VoxLock-Attunz/blob/main/NOTICE) about the recordings it was trained on. The app's menu shows the licenses of everything inside it, under **Licenses**.

The measurements use voices from [LibriSpeech](https://www.openslr.org/12), music from the examples of [librosa](https://librosa.org), and noise from the sound effects of Apple's iMovie.

</details>

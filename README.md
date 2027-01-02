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

The first build downloads 47 MB of neural networks. If your Mac has no signing certificate, macOS asks for the audio permission again after every build.

</details>

## Usage

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/demo-dark.webp">
  <img src="assets/readme/demo-light.webp" align="right" width="400" alt="The app's window while a video plays. Grey bars show everything that plays, and red bars show the voice that is left.">
</picture>

Play something in any app and pick a mode, or **Off**.

- **Voices** removes music and noise. Other people stay, and so does someone who sings without a band. In a song, the singer may be removed with the band.
- **Main Speaker** keeps the main speaker and the person they talk with. It also removes other voices and turns singing down.

The rest is optional.

- **Hold to Hear the Original** plays the original for as long as you hold it.
- **Background** mixes part of the original back in.
- **Apps** lists the apps that have played sound. Turn one off to hear it unfiltered. Apps that are using your microphone are never filtered, and neither are macOS's own sounds, such as alerts.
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

<picture><source media="(prefers-color-scheme: dark)" srcset="assets/readme/music-dark.svg"><img src="assets/readme/music-light.svg" width="236" alt="With music as loud as the voice, the music sounds about 6 times quieter while someone talks. When nobody talks it is 92 dB quieter, and nobody can hear that."></picture>
<picture><source media="(prefers-color-scheme: dark)" srcset="assets/readme/delay-dark.svg"><img src="assets/readme/delay-light.svg" width="236" alt="Voices is 38 ms behind the video and Main Speaker 78 ms. Viewers notice late sound from about 125 ms."></picture>
<picture><source media="(prefers-color-scheme: dark)" srcset="assets/readme/voice-dark.svg"><img src="assets/readme/voice-light.svg" width="236" alt="With music as loud as the voice, 97% of the voice is kept. With louder music it is 94%."></picture>

</div>

The music and voice numbers are medians of 12 clips in the Voices mode, with music as loud as the voice, compressed like a video on the web. Viewers notice late sound from about 125 ms. Voices needs 38 MB of memory and about 2 W of power, or about 0.8 W on battery. Main Speaker needs 153 MB and about 2.5 W.

[The full measurements](docs/benchmarks.md) cover noise, conversations and singing, and show how to repeat them.

## How it works

<p align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/route-dark.svg">
  <img src="assets/readme/route-light.svg" width="720" alt="The sound of the other apps goes into Shushed. A Core Audio process tap captures it and mutes the original, two filters take out what is not a voice, and you hear the voices 38 or 78 ms later.">
</picture>
</p>

In Main Speaker, another model learns the voices of the people talking and follows them. If Shushed quits or crashes, macOS unmutes the other apps.

<details>
<summary>More detail</summary>

1. A Core Audio process tap captures what every other app plays and mutes the original.
2. [DPDFNet8](https://github.com/ceva-ip/DPDFNet), a neural network by Ceva, removes everything that is not a voice. It gets mono sound, and it runs on its own thread in an engine that Ceva wrote for it. To decide about a moment, it has to hear a little of what comes next. Shushed guesses a part of that, which saves 10 ms.
3. Apple's voice isolation, `AUSoundIsolation`, filters the same sound next to it. DPDFNet8 removes far more of the music. But when nothing except voices plays, it sometimes takes laughter or a second person for noise. Apple's filter shows when that happens and how much of the sound is voice, and then Shushed plays that much of the original. Apple's filter works alone while DPDFNet8 loads, when a Mac is too slow or too busy for DPDFNet8, and when the sound output does not run at 48 kHz, because DPDFNet8 was trained for that rate.
4. In Main Speaker, [VoxLock Attunz](https://huggingface.co/KTrox/VoxLock-Attunz) follows each known voice separately. That shows who is talking and whether it is someone new. The model runs on its own thread. If its answer is late, Shushed plays every voice, so the sound does not drop out.
5. The audio callback that captured the sound also plays the result.

When you switch between Voices and Main Speaker, a new filter starts. It runs silently until it is ready and then fades in, so you do not hear the music in between. After 10 seconds without sound the callback pauses, and your Mac can sleep.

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

Main Speaker turns it down while the speaker talks. The singing comes back when the speaker is silent.

The Voices mode keeps someone who sings without a band. In a song, it depends on the mix. In two of six test songs the singer was gone, and in the other four most of the singer stayed.

</details>

<details>
<summary>Why is the sound a little late?</summary>

The filters need 33 ms to separate a voice from music, because they have to hear a little of what comes next. Capturing and playing the sound takes about 5 ms more. Main Speaker runs another model, which adds 40 ms. On battery, Shushed saves power by doing half of the network's work. Then the sound comes 11 ms later than when your Mac is plugged in. In the tests behind [ITU-R BT.1359](https://www.itu.int/rec/R-REC-BT.1359/en), viewers noticed late sound from about 125 ms, so the voice still matches the lips in both modes.

</details>

<details>
<summary>Can I use it in calls?</summary>

Yes, but it has not been tested in a real call yet. An app that is using your microphone is not filtered, and neither is FaceTime. So you hear the other people as they are. If you call from a browser, all of its tabs play unfiltered until the call ends.

</details>

<details>
<summary>What does “Simpler filter” mean?</summary>

Apple's voice isolation works alone, and more of the music stays. This happens when your sound output does not run at 48 kHz, or when your Mac is too slow or too busy for the neural network. In the second case Shushed tries the network again after ten minutes, or when you turn Shushed off and on.

</details>

<details>
<summary>Does it run on Intel Macs?</summary>

No. The library that runs the neural networks exists only for Apple silicon.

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

The voice filter is [DPDFNet8](https://github.com/ceva-ip/DPDFNet) by Ceva, in the version for 48 kHz. Ceva also wrote the engine that runs it. Both are Apache-2.0. Ceva made the engine for Intel chips, and [vendor/dpdfnet](vendor/dpdfnet/README.md) explains how it runs on a Mac.

The speaker model is [VoxLock Attunz](https://huggingface.co/KTrox/VoxLock-Attunz) A50 by Attunz. It is based on [VoxLock](https://github.com/arbazsiddiqui/voxlock) by Arbaz Siddiqui. Both are Apache-2.0. Before you use the model in something you sell, read its [notice](https://huggingface.co/KTrox/VoxLock-Attunz/blob/main/NOTICE) about the recordings it was trained on. The app's menu shows the licenses of everything inside it, under **Licenses**.

The measurements use voices from [LibriSpeech](https://www.openslr.org/12), music from the examples of [librosa](https://librosa.org), and noise from the sound effects of Apple's iMovie.

</details>

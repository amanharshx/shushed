# Vaccuum BG

Plays only the voice from whatever is playing on your Mac, live. Music and noise are removed before the sound reaches your ears, in any app or browser.

It is a menu bar app written in Rust. Everything runs on your Mac, and nothing is recorded or sent anywhere.

## Run it

You need Xcode's command line tools and Rust 1.92 or later, on macOS 14.4 or later.

```bash
./scripts/bundle.sh
open "target/Vaccuum BG.app"
```

The first build downloads the speaker model (32 MB). macOS asks once for permission to record system audio.

The menu bar icon has three choices:

| Choice | What you hear | Delay |
|---|---|---|
| Off | Everything, untouched | none |
| Voices Only | Every voice, without music or noise | 64.5 ms |
| Main Speaker Only | One person | 112 ms |

People usually notice late sound at around 125 ms, so video stays in sync.

**Main Speaker Only** needs to hear about 3 to 6 seconds of talking before it chooses. Until then it plays every voice. It chooses again when someone clearly louder starts talking, when others have talked for 5 seconds without the chosen person, or after a second of silence, such as between two videos. "Choose the Speaker Again" does it by hand.

## How well it works

Measured on an M4 MacBook Air with audiobook voices mixed with music. "Between sentences" is how much quieter the background gets when nobody is talking, and "under the voice" is the same while the main speaker talks.

| Background | Mode | Between sentences | Under the voice |
|---|---|---|---|
| Music, as loud as the voice | Voices Only | 36 to 46 dB | 13 to 23 dB |
| A song with singing, 5 dB quieter | Main Speaker Only | 70 dB | 21 dB |
| A second person, 6 dB quieter | Main Speaker Only | 56 dB | 20 dB |
| A second person and music, 3 dB quieter | Main Speaker Only | 48 dB | 16 dB |
| A song with singing, as loud as the voice | Main Speaker Only | 27 dB | 13 dB |

Voices Only keeps singing and other people, because they are voices too.

Not tested yet: Bluetooth headphones, plugging headphones in or out while it runs, and sleep and wake.

## How it works

1. A Core Audio process tap copies what every other app plays and mutes the original. If this app quits or crashes, macOS gives the apps their own sound back.
2. Apple's voice isolation (`AUSoundIsolation`) removes everything that is not a voice. It gets one channel, because two would add 20 ms.
3. In Main Speaker Only, [VoxLock Attunz](https://huggingface.co/KTrox/VoxLock-Attunz) keeps one person. It runs on its own thread. When it has no answer in time, every voice is played, so sound never stops.
4. The voice is played in the same audio callback that captured it.

When nothing has played for 10 seconds the callback pauses, so the app does not keep your Mac awake.

## Check it yourself

```bash
cargo test --release

# Filter a file with the same code
target/release/vaccuum-bg clean in.wav out.wav --main-speaker

# Measure the live path. Start the clip with a second of silence and you will hear nothing.
open -n -W "target/Vaccuum BG.app" --stdout log.txt --args selftest "$PWD/clip.wav" "$PWD" --main-speaker
```

The self-test writes `original.wav` and `voice.wav`, recorded side by side. The shift between them is the delay.

## Credits

The speaker model is VoxLock Attunz A50 (Apache-2.0), based on [VoxLock](https://github.com/arbazsiddiqui/voxlock) by Arbaz Siddiqui. Its license and notice are included in the app.

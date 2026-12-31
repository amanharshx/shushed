# Benchmarks

Everything here was measured on an M4 MacBook Air with macOS 27, unless it says otherwise.

[Music](#music) · [Noise](#noise) · [Other people and singing](#other-people-and-singing) · [Conversations](#conversations) · [Delay](#delay) · [Power and memory](#power-and-memory) · [Not tested](#not-tested) · [Repeat it yourself](#repeat-it-yourself)

## How to read the tables

- **In the pauses** is how much quieter the background gets while the speaker is silent.
- **Under the voice** is how much quieter it gets while they talk.
- **Voice lost** is the share of the voice that ends up more than 10 dB too quiet.

A sound that is 10 dB quieter sounds about half as loud. So 23 dB quieter sounds about 5 times quieter, and 38 dB about 14 times.

## Music

This is the Voices mode. Each row is the median of 12 clips, with 12 different people reading over five pieces of music.

| Music | In the pauses | Under the voice | Voice lost |
|---|---|---|---|
| 12 dB quieter than the voice | 33 dB | 16 dB | 1% |
| As loud as the voice | 38 dB | 23 dB | 5% |
| 6 dB louder than the voice | 34 dB | 26 dB | 13% |

The louder the music, the more of the voice gets lost with it. In Main Speaker, music gets 37 to 45 dB quieter in the pauses.

## Noise

This is the Voices mode. Each row is the median of 12 clips, with the same 12 people over five recordings of traffic, rain, wind, a city and the sea.

| Noise | In the pauses | Under the voice | Voice lost |
|---|---|---|---|
| 6 dB quieter than the voice | 32 dB | 18 dB | 3% |
| As loud as the voice | 33 dB | 22 dB | 11% |

The recordings are sound effects that come with Apple's iMovie, so `scripts/measure.py` does not include these two rows.

## Other people and singing

This is the Main Speaker mode. Each row is one clip, so these numbers are less certain than the ones above.

| Background | In the pauses | Under the voice |
|---|---|---|
| A second person, 6 dB quieter | 61 dB | 20 dB |
| A second person and music, 3 dB quieter | 52 dB | 17 dB |
| A song with singing, 5 dB quieter | 16 dB | 20 dB |
| A song with singing, as loud as the voice | 5 dB | 9 dB |

Loud singing is the weakest case. It comes back while the speaker is silent. That takes less than a second if the singing is as loud as the speaker, and up to 5 seconds if it is quieter.

The Voices mode does not remove singing or other people, because they are voices too.

## Conversations

Both modes lose some speech in conversations. The test has 23 scenes with 660 seconds of speech. The scenes include interviews, quick turns, three people, someone who keeps saying "mm", laughter, applause, and people or songs in the background.

| Mode | Speech lost |
|---|---|
| Voices | 39 of 660 seconds |
| Main Speaker | 60 of 660 seconds |

Speech counts as lost when it is more than 10 dB too quiet, which also happens where a louder sound covers it.

## Delay

| Mode | Behind the video | Where it comes from |
|---|---|---|
| Voices | 65 ms | 56 ms for Apple's voice isolation, 9 ms for capturing and playing the sound |
| Main Speaker | 112 ms | the same, and 47 ms for the second model |

In the tests behind [ITU-R BT.1359](https://www.itu.int/rec/R-REC-BT.1359/en), viewers noticed late sound from about 125 ms.

## Power and memory

| While playing | Power | Memory |
|---|---|---|
| Voices | too little to measure | 20 MB |
| Main Speaker | about 1 W | 165 MB |

Power is the extra power that the whole processor uses while Shushed runs. It was read from the processor's own sensor, in runs with and without the app in random order. The Mac was in use during the runs, so the numbers are accurate to about half a watt. macOS itself reports 0.04 W for Voices, and about the same again while the window is visible.

## Other versions of macOS

Before each release, [`scripts/clean-mac.py`](../scripts/clean-mac.py) tests the finished app on GitHub's virtual Macs with macOS 15 and 26. It answers the permission prompt, plays a clip in Chrome, uses both modes, changes the sound output, quits the app at many moments, and measures how much music is left. There, Shushed switches to a new sound output within about a second and recovers when macOS restarts its audio service.

## Not tested

- macOS 14
- Real Bluetooth headphones. Their sample rates do work.
- Sleep and wake
- Calls

## Repeat it yourself

Build the app first. The steps are under [Install](../README.md#install), in **Build from source**.

```bash
cargo test --release

# Rebuild the music table. This downloads the voices and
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

The measurements use voices from [LibriSpeech](https://www.openslr.org/12), music from the examples of [librosa](https://librosa.org), and noise from the sound effects of Apple's iMovie.

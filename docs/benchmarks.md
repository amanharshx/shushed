# Benchmarks

Everything here was measured on an M4 MacBook Air with macOS 27, unless it says otherwise.

[Music](#music) · [Noise](#noise) · [Only voices](#only-voices) · [Other people and singing](#other-people-and-singing) · [Conversations](#conversations) · [Delay](#delay) · [Power and memory](#power-and-memory) · [Not tested](#not-tested) · [Repeat it yourself](#repeat-it-yourself)

## How to read the tables

- **In the pauses** is how much quieter the background gets while the speaker is silent.
- **Under the voice** is how much quieter it gets while they talk.
- **Voice lost** is the share of the voice that ends up more than 10 dB too quiet.

A sound that is 10 dB quieter sounds about half as loud. So 25 dB quieter sounds about 6 times quieter. At a normal volume, nobody can hear music that is 60 dB quieter.

## Music

This is the Voices mode. Each row is the median of 12 clips, with 12 different people reading over five pieces of music.

| Music | In the pauses | Under the voice | Voice lost |
|---|---|---|---|
| 12 dB quieter than the voice | 87 dB | 17 dB | 0% |
| As loud as the voice | 95 dB | 25 dB | 2% |
| 6 dB louder than the voice | 93 dB | 30 dB | 4% |

The louder the music, the more of the voice gets lost with it. In Main Speaker, music gets 92 to 98 dB quieter in the pauses, and 1%, 2% and 6% of the voice get lost.

Version 0.4.0 used only Apple's voice isolation. With music as loud as the voice, the music was 38 dB quieter in the pauses and 5% of the voice got lost. With louder music it was 13%.

## Noise

This is the Voices mode. Each row is the median of 12 clips, with the same 12 people over five recordings of traffic, rain, wind, a city and the sea.

| Noise | In the pauses | Under the voice | Voice lost |
|---|---|---|---|
| 6 dB quieter than the voice | 94 dB | 19 dB | 3% |
| As loud as the voice | 80 dB | 23 dB | 9% |

The recordings are sound effects that come with Apple's iMovie, so `scripts/measure.py` does not include these two rows.

## Only voices

A filter can also damage sound that has nothing to remove. This is the Voices mode without any background. Each row is the median of 6 to 12 clips.

| What plays | Voice lost |
|---|---|
| One person | less than 1% |
| Someone who whispers | less than 1% |
| Two people who take turns | less than 1% |
| Someone who laughs | 3% |
| Someone who cries | 5% |
| Two people at once | 9% |

## Other people and singing

This is the Main Speaker mode. Each row is one clip, so these numbers are less certain than the ones above.

| Background | In the pauses | Under the voice |
|---|---|---|
| A second person, 6 dB quieter | 60 dB | 20 dB |
| A second person and music, 3 dB quieter | 4 dB | 17 dB |
| A song with singing, 5 dB quieter | 72 dB | 18 dB |
| A song with singing, as loud as the voice | 9 dB | 13 dB |

In the second row, the other person keeps talking for four seconds after the speaker has finished. After 1.6 seconds Shushed takes them for someone who belongs to the conversation, and you hear them.

Loud singing is the weakest case. It comes back while the speaker is silent. That takes less than a second if the singing is as loud as the speaker, and up to 5 seconds if it is quieter.

The Voices mode does not remove singing or other people, because they are voices too.

## Conversations

Both modes lose some speech in conversations. The test has 23 scenes with 660 seconds of speech. The scenes include interviews, quick turns, three people, someone who keeps saying "mm", laughter, applause, and people or songs in the background.

| Mode | Speech lost |
|---|---|
| Voices | 29 of 660 seconds |
| Main Speaker | 48 of 660 seconds |

Speech counts as lost when it is more than 10 dB too quiet, which also happens where a louder sound covers it.

## Delay

| Mode | Behind the video | Where it comes from |
|---|---|---|
| Voices | 50 ms | 42 ms for the voice filters, 8 ms for capturing and playing the sound |
| Main Speaker | 98 ms | the same, and 47 ms for the model that follows the speaker |

When the sound output does not run at 48 kHz, Apple's filter works alone. Then Voices is about 45 ms behind and Main Speaker 92 ms, and more of the music stays.

DPDFNet2 has 5 ms for each answer. On the M4 it takes 1.6 ms, and in the runs for this page none was late. When answers are late again and again, Shushed gives DPDFNet2 7.5 ms. When that is not enough either, Apple's filter works alone until you turn Shushed off and on again.

In the tests behind [ITU-R BT.1359](https://www.itu.int/rec/R-REC-BT.1359/en), viewers noticed late sound from about 125 ms.

## Power and memory

| While playing | Power | Memory |
|---|---|---|
| Voices | about 1 W | 43 MB |
| Main Speaker | about 2 W | 163 MB |

Power is the extra power that the whole processor uses while Shushed runs. It was read from the processor's own sensor, in runs with and without the app in random order. The Mac was in use during the runs, so the numbers are accurate to about half a watt. macOS itself reports 0.5 W for Voices and 1 W for Main Speaker.

On the M4, Voices takes 17% of one processor core and Main Speaker 65%. GitHub's virtual M1 Macs have three cores. There it is about 42% and 72% of one core. When all three are busy, other programs need about 25% more time with Voices than with Shushed off, and 40% more with Main Speaker.

## Other versions of macOS

Before each release, [`scripts/clean-mac.py`](../scripts/clean-mac.py) tests the finished app on GitHub's virtual Macs with macOS 15 and 26. It answers the permission prompt, plays a clip in Chrome, uses both modes, changes the sound output, quits the app at many moments, and measures how much music is left. There, Shushed switches to a new sound output within about a second and recovers when macOS restarts its audio service. An answer of DPDFNet2 takes 2.2 to 3.5 ms on those virtual M1 Macs, and between 2% and 20% of the answers are late. Apple's filter covers for them.

## Not tested

- macOS 14
- A real M1 Mac, and a Mac on battery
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

# Filter a file with the same code. --apple leaves DPDFNet2 out.
target/release/shushed clean in.wav out.wav --main-speaker

# Save a picture of the window in every state
target/release/shushed preview clip.wav folder

# Measure the live path. You hear nothing if the clip starts with
# a second of silence.
open -n -W "target/Shushed.app" --stdout log.txt --args selftest "$PWD/clip.wav" "$PWD" --main-speaker
```

The self-test plays the clip, filters it live, and saves both versions as `original.wav` and `voice.wav`. It prints the shift between them, which is the delay.

The measurements use voices from [LibriSpeech](https://www.openslr.org/12), laughing, crying and whispering people from [EARS](https://github.com/facebookresearch/ears_dataset), music from the examples of [librosa](https://librosa.org), and noise from the sound effects of Apple's iMovie.

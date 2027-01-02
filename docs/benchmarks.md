# Benchmarks

Everything here was measured with version 0.6.0 on an M4 MacBook Air with macOS 27, unless it says otherwise.

[Music](#music) · [Noise](#noise) · [Only voices](#only-voices) · [Singing](#singing) · [Main Speaker](#main-speaker) · [Conversations](#conversations) · [Delay](#delay) · [Power and memory](#power-and-memory) · [Not tested](#not-tested) · [Repeat it yourself](#repeat-it-yourself)

## How to read the tables

- **In the pauses** is how much quieter the background gets while the speaker is silent.
- **Under the voice** is how much quieter it gets while they talk.
- **Voice lost** is the share of the voice that ends up more than 10 dB too quiet.

A sound that is 10 dB quieter sounds about half as loud. So 26 dB quieter sounds about 6 times quieter. At a normal volume, nobody can hear music that is 60 dB quieter.

## Music

This is the Voices mode. Each row is the median of 12 clips, with 12 different people reading over five pieces of music. Before the filter, the clips were compressed to AAC with 128 kbit/s, like the sound of a video on the web.

| Music | In the pauses | Under the voice | Voice lost |
|---|---|---|---|
| 12 dB quieter than the voice | 88 dB | 17 dB | 1% |
| As loud as the voice | 92 dB | 26 dB | 3% |
| 6 dB louder than the voice | 93 dB | 32 dB | 6% |

The louder the music, the more of the voice gets lost with it. Without compression, 0%, 2% and 5% of the voice get lost. Main Speaker makes music 93 to 98 dB quieter in the pauses and loses as much of the voice.

Older versions on the same clips:

| Version | Music as loud as the voice, in the pauses | Voice lost with it | Voice lost with louder music |
|---|---|---|---|
| 0.6.0 | 92 dB | 3% | 6% |
| 0.5.0 | 92 dB | 2% | 8% |
| 0.4.0, which used only Apple's voice isolation | 38 dB | 5% | 13% |

What is left of the voice is also cleaner than in 0.5.0. In a larger test with 171 clips, the result is closer to the real voice in 131 of them, and by 0.4 dB on average.

## Noise

This is the Voices mode. Each row is the median of 12 clips, with the same 12 people over five recordings of traffic, rain, wind, a city and the sea. These clips were not compressed.

| Noise | In the pauses | Under the voice | Voice lost |
|---|---|---|---|
| 6 dB quieter than the voice | 102 dB | 19 dB | 4% |
| As loud as the voice | 108 dB | 23 dB | 11% |

The recordings are sound effects that come with Apple's iMovie, so `scripts/measure.py` does not include these two rows.

## Only voices

A filter can also damage sound that has nothing to remove. This is the Voices mode without any background. Each row is the median of 6 to 12 clips.

| What plays | Voice lost |
|---|---|
| One person | less than 1% |
| Someone who whispers | less than 1% |
| Two people who take turns | 1% |
| Someone who laughs | 3% |
| Someone who cries | 5% |
| Two people at once | 7% |

Where Shushed plays the original to keep a voice, more of the background stays, too. [How it works](../README.md#how-it-works) says when that happens. With two people at once over quiet music, the music only gets 13 to 20 dB quieter. With 0.5.0 it was 22 to 28 dB.

A telephone cuts off everything above 3.4 kHz and below 300 Hz. Of 12 people recorded like that, less than 1% gets lost, and 2% in the worst case.

## Singing

The Voices mode keeps someone who sings without a band. Of three singers, 98% to 100% stayed.

In a song with a band, it depends on the mix. In six songs, 0%, 2%, 62%, 81%, 82% and 85% of the singer stayed.

## Main Speaker

Main Speaker also removes other people, and it turns singing down. Each row is one clip, so these numbers are less certain than the ones above.

| Background | In the pauses | Under the voice |
|---|---|---|
| A second person, 6 dB quieter | 53 dB | 20 dB |
| A second person and music, 3 dB quieter | 5 dB | 15 dB |
| A song with singing, 5 dB quieter | 60 dB | 19 dB |
| A song with singing, as loud as the voice | 9 dB | 14 dB |

In the second row, the other person keeps talking for four seconds after the speaker has finished. After 1.6 seconds Shushed takes them for someone who belongs to the conversation, and you hear them.

Loud singing is the weakest case. It comes back while the speaker is silent. That takes less than a second if the singing is as loud as the speaker, and up to 5 seconds if it is quieter.

## Conversations

Both modes lose some speech in conversations. The test has 23 scenes with 660 seconds of speech. The scenes include interviews, quick turns, three people, someone who keeps saying "mm", laughter, applause, and people or songs in the background.

| Mode | Speech lost |
|---|---|
| Voices | 25 of 660 seconds |
| Main Speaker | 43 of 660 seconds |

Speech counts as lost when it is more than 10 dB too quiet, which also happens where a louder sound covers it.

## Delay

| Mode | Behind the video | Where it comes from |
|---|---|---|
| Voices | 38 ms | 33 ms for the voice filters, 5 ms for capturing and playing the sound |
| Main Speaker | 78 ms | the same, and 40 ms for the model that follows the speaker |

This was measured from outside, by recording what an app plays and what Shushed plays instead. In the tests behind [ITU-R BT.1359](https://www.itu.int/rec/R-REC-BT.1359/en), viewers noticed late sound from about 125 ms.

Not every Mac is fast enough for that, and a hot or busy Mac gets slower. So before you hear a new filter, Shushed checks for half a second whether DPDFNet8 answers in time. If it does not, it gets more time or less work. These settings sound almost the same:

| Setting | Time for an answer | Voices is behind the video by |
|---|---|---|
| 1 | 3.75 ms | 38 ms |
| 2 | 5 ms | 39 ms |
| 3 | 5 ms for half the work | 49 ms |
| 4 | 7.5 ms for half the work | 52 ms |

On the M4 an answer takes 2.3 ms in the first setting, and 3 ms when the Mac is hot. None was late in the live runs for this page. When an answer is late, the one before has guessed what comes next, and that plays. When even the fourth setting is too much, Apple's filter works alone. After ten minutes Shushed tries the first setting again.

On battery, Shushed starts with the third setting, because Voices needs less than half the power with it. Then Voices is 49 ms behind and Main Speaker 89 ms. When you plug the Mac in or unplug it, Voices changes within a second. Main Speaker waits for the next pause, because a new filter has to find the main speaker again.

Apple's filter also works alone when the sound output does not run at 48 kHz. Then Voices is about 45 ms behind and Main Speaker about 86 ms, and more of the music stays.

## Power and memory

| While playing | Power | Memory |
|---|---|---|
| Voices | about 2 W | 38 MB |
| Main Speaker | about 2.5 W | 153 MB |

Power is the extra power that the whole processor uses while Shushed runs. It was read from the processor's own sensor, in runs with and without the app in random order, and it is accurate to about half a watt. Version 0.5.0 took 1.4 W and 1.2 W in the same test. The shorter delay has this price. In the third setting, which Shushed uses on battery, Voices takes only 0.8 W. That was measured with the Mac plugged in. Memory is that of the whole app with its window closed.

On the M4, Voices takes 20% of one processor core and Main Speaker 63%.

## Other versions of macOS

Before each release, [`scripts/clean-mac.py`](../scripts/clean-mac.py) tests the finished app on GitHub's virtual Macs with macOS 15, 26 and 27. It answers the permission prompt, plays a clip in Chrome, uses both modes, changes the sound output, quits the app at many moments, installs it over the last release, and measures what the app makes of a clip. There, Shushed switches to a new sound output within about a second and recovers when macOS restarts its audio service.

An answer of DPDFNet8 takes 3.4 to 5.9 ms in the first setting on those virtual M1 Macs, and 2.2 to 3.1 ms in the third. So Shushed uses the third or the fourth setting there.

macOS 26 has a fault. Now and then, an app that listens to others suddenly gets nothing but silence. On the virtual Mac that happens within a minute or two, and others [have seen it on real Macs](https://developer.apple.com/forums/thread/825780). Shushed notices it and starts a new filter. In the test, the voice was damaged for about three seconds and then gone for three more. On macOS 27 it has not happened.

## Not tested

- macOS 14
- A real M1 Mac, and a Mac on battery
- Real Bluetooth headphones. Their sample rates do work.
- AirPlay
- Sleep and wake
- Calls. Shushed is built to leave them alone.

## Repeat it yourself

Build the app first. The steps are under [Install](../README.md#install), in **Build from source**.

```bash
cargo test --release

# Rebuild the music tables. This downloads the voices and
# the music, and it needs numpy, scipy and soundfile.
python3 scripts/measure.py

# Filter a file with the same code. --apple leaves DPDFNet8 out.
target/release/shushed clean in.wav out.wav --main-speaker

# Save a picture of the window in every state
target/release/shushed preview clip.wav folder

# Measure the live path. You hear nothing if the clip starts with
# a second of silence.
open -n -W "target/Shushed.app" --stdout log.txt --args selftest "$PWD/clip.wav" "$PWD" --main-speaker
```

The self-test plays the clip, filters it live, and saves both versions as `original.wav` and `voice.wav`. It prints the shift between them, which is the delay.

The measurements use voices from [LibriSpeech](https://www.openslr.org/12), laughing, crying and whispering people from [EARS](https://github.com/facebookresearch/ears_dataset), music from the examples of [librosa](https://librosa.org), and noise from the sound effects of Apple's iMovie.

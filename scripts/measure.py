#!/usr/bin/env python3
"""Rebuilds the music tables in docs/benchmarks.md: how much quieter music gets in the pauses and under the voice, and how
much of the voice gets lost.

It mixes 12 people reading aloud (LibriSpeech, CC BY 4.0) with five pieces of music (the examples of librosa), quieter
than the voice, as loud, and louder. Then it filters every mix with the app's own code, once as it is, and once after it
was compressed like a video on the web. Downloads stay in target/measure.

Needs numpy, scipy, soundfile, and target/release/shushed.
"""

import json
import statistics
import subprocess
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
import soundfile
from scipy.signal import resample_poly, stft

ROOT = Path(__file__).resolve().parent.parent
HERE = ROOT / "target/measure"
RATE = 48_000
FRAME = RATE // 20
MUSIC = [
    "147793__setuniman__sweet-waltz-0i-22mi.hq.ogg",
    "442789__lena-orsa__happy-music-pistachio-ice-cream-ragtime.hq.ogg",
    "Hungarian_Dance_number_5_-_Allegro_in_F_sharp_minor_(string_orchestra).hq.ogg",
    "Kevin_MacLeod_-_P_I_Tchaikovsky_Dance_of_the_Sugar_Plum_Fairy.hq.ogg",
    "admiralbob77_-_Choice_-_Drum-bass.hq.ogg",
]
# Where 12 different people start in LibriSpeech's test-clean.
PEOPLE = range(20, 2600, 230)
LEVELS = {"12 dB quieter than the voice": -12, "as loud as the voice": 0, "6 dB louder than the voice": 6}


def fetch(url, file):
    if not file.exists():
        file.write_bytes(urllib.request.urlopen(url, timeout=60).read())
    return file


def sound(file):
    samples, rate = soundfile.read(file)
    samples = samples.mean(axis=1) if samples.ndim > 1 else samples
    return resample_poly(samples, RATE, rate) if rate != RATE else samples


def person(offset):
    """Five sentences of the person who reads the sentence with this number."""
    where = f"dataset=openslr%2Flibrispeech_asr&config=clean&split=test&offset={offset}&length=8"
    rows = fetch(f"https://datasets-server.huggingface.co/rows?{where}", HERE / f"{offset}.json").read_text()
    rows = [row["row"] for row in json.loads(rows)["rows"]]
    rows = [row for row in rows if row["speaker_id"] == rows[0]["speaker_id"]][:5]
    files = [fetch(row["audio"][0]["src"], HERE / f"{offset}-{n}.flac") for n, row in enumerate(rows)]
    return np.concatenate([sound(file) for file in files])[: 18 * RATE]


def rms(samples):
    return np.sqrt(np.mean(samples**2) + 1e-20)


def frames(samples):
    return np.array([rms(samples[at : at + FRAME]) for at in range(0, len(samples) - FRAME, FRAME)])


def loudness(samples):
    """Without the pauses."""
    loud = frames(samples)
    return rms(loud[loud > loud.max() / 31.6])


def pauses(voice):
    """Where the voice is silent for 0.6 s or more, without the first and the last 0.2 s."""
    found, run = np.zeros(len(voice), bool), 0
    quiet = [*(frames(voice) < rms(voice) / 100), False]
    for at, silent in enumerate(quiet):
        if silent:
            run += 1
            continue
        if run >= 12:
            found[(at - run + 4) * FRAME : (at - 4) * FRAME] = True
        run = 0
    return found


def decibels(ratio):
    return 20 * np.log10(ratio)


def from_the_web(file):
    """Compresses the sound in a file to AAC with 128 kbit/s and back, as videos on the web have it."""
    small = file.with_suffix(".m4a")
    for command in (["-f", "m4af", "-d", "aac", "-b", "128000", file, small],
                    ["-f", "WAVE", "-d", f"LEF32@{RATE}", "-c", "1", small, file]):
        subprocess.run(["afconvert", *command], check=True)
    small.unlink()


def measure(voice, music, main_speaker, web):
    """How much quieter the music is after the filter, in dB: in the pauses, and under the voice. And the share of the
    voice, in percent, that is more than 10 dB too quiet."""
    name = HERE / f"{abs(hash((voice.tobytes(), music.tobytes(), main_speaker, web)))}"
    before, after = name.with_suffix(".in.wav"), name.with_suffix(".out.wav")
    soundfile.write(before, voice + music, RATE, subtype="FLOAT")
    if web:
        from_the_web(before)
    mode = ["--main-speaker"] if main_speaker else []
    subprocess.run([ROOT / "target/release/shushed", "clean", before, after, *mode], cwd=ROOT, check=True)
    result = soundfile.read(after)[0]
    before.unlink(), after.unlink()

    lead = 4 * RATE  # The filter may settle first.
    silent = pauses(voice)
    silent[:lead] = False
    in_pauses = decibels(rms(music[silent]) / rms(result[silent]))
    # Under the voice: the mix of voice and music that explains the result best, in each narrow band.
    voices, notes, results = (stft(x[lead:], RATE, nperseg=2048)[2] for x in (voice, music, result))
    left = total = 0.0
    for band in range(4, 340):
        parts = np.stack([voices[band], notes[band]], axis=1)
        share = np.linalg.lstsq(parts, results[band], rcond=None)[0][1]
        left += np.sum(np.abs(share * notes[band]) ** 2)
        total += np.sum(np.abs(notes[band]) ** 2)
    said, heard = frames(voice[lead:]), frames(result[lead:])
    talking = said > loudness(voice) / 10
    lost = 100 * np.mean(heard[talking] < said[talking] / 3.16)
    return in_pauses, decibels(np.sqrt(total / left)), lost


def main():
    HERE.mkdir(parents=True, exist_ok=True)
    link = lambda name: "https://librosa.org/data/audio/" + urllib.parse.quote(name)
    pieces = [sound(fetch(link(name), HERE / name))[3 * RATE :] for name in MUSIC]
    clips = {level: [] for level in LEVELS}
    for number, offset in enumerate(PEOPLE):
        said = person(offset)
        said *= 0.08 / loudness(said)
        pause, half = np.zeros(RATE * 3 // 2), len(said) // 2
        voice = np.concatenate([said[: 4 * RATE], said[:half], pause, said[half:], pause])
        for turn, (level, more) in enumerate(LEVELS.items()):
            piece = pieces[(number + turn) % len(pieces)]
            music = np.take(piece, np.arange(len(voice)) + 5 * RATE * number, mode="wrap")
            music *= 0.08 / loudness(music) * 10 ** (more / 20)
            room = min(1, 0.95 / np.abs(voice + music).max())
            clips[level].append((voice * room, music * room))

    print(f"{'Music, ...':50}{'Voices: in the pauses, under the voice, voice lost':54}Main Speaker")
    with ThreadPoolExecutor(4) as pool:
        for web in (True, False):
            for level, pairs in clips.items():
                line = f"{level + (', from the web' if web else ', not compressed'):50}"
                for main_speaker in (False, True):
                    found = list(pool.map(lambda pair: measure(*pair, main_speaker, web), pairs))
                    middle = [statistics.median(values) for values in zip(*found)]
                    line += f"{middle[0]:.0f} dB, {middle[1]:.0f} dB, {middle[2]:.0f} %".ljust(54)
                print(line, flush=True)
    print(f"The middle of {len(PEOPLE)} clips each.")


main()

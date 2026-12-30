//! Decides whose voice the listener hears in Main Speaker mode.
//!
//! It keeps the people in front: whoever talks first, and those who take turns with them. A quieter voice that fills their
//! short pauses instead of taking turns is background, such as singing or another table.
//!
//! Every voice it knows has a `Stream` that returns only that voice, so it can tell who is talking. When it is nobody it
//! knows, everyone is heard: after a quarter of a second if the stranger is as loud as the people in front, and after up
//! to five seconds if quieter. Once the stranger has talked for three seconds, that voice is known as well.
//!
//! Getting to know a voice takes up to half a second, most of it to play the model what was heard so far. That happens on
//! a thread of its own, and everything else goes on meanwhile.
//!
//! The sound has already been cleaned by `isolate`. With the raw mix instead it would be ready 40 ms sooner, but a
//! second talker over music then gets through.

use std::collections::VecDeque;
use std::mem;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use crate::attunz::{Enroll, RATE, Result, SAMPLE, Step, Stream, WINDOW};
use crate::resample::Resampler;

/// Voices to know at the same time. Each keeps the model busy for about 2 ms in every 16.
const VOICES: usize = 2;

/// Everything is judged on frames of 10 ms.
const FRAME: usize = RATE / 100;
/// Frames to remember. A new voice is played all of them, many at a time, which takes about 35 ms per second of sound.
const HISTORY: usize = 1000;
/// Share of the latest frame in what counts as "now", which so looks back over 0.15 s.
const NOW: f32 = 0.065;
/// Share of the latest frame in the level of a voice, which so follows changes within 5 s.
const LEVEL: f32 = 0.002;

/// After voice isolation, sound with less than this share of the energy of everything playing (-27 dB) is left-over
/// music, not a voice.
const AUDIBLE: f32 = 0.002;
/// Below this share of the level of the people in front, nobody is talking.
const PAUSE: f32 = 0.01;
/// When the known voices make up less than this share of what is heard, a stranger is talking.
const PRESENT: f32 = 0.2;

/// Doubt at which everyone is heard.
const OPEN: f32 = 0.5;
/// How much doubt a frame of a stranger adds who is as loud as the people in front, and how much less if quieter: the
/// power of the ratio between the two levels. At half the level it takes a second to open, and at a quarter four.
const DOUBT: f32 = 0.02;
const QUIETER: i32 = 2;
/// What is left of the doubt after each frame of a known voice: half after 1.4 s.
const TRUST: f32 = 0.995;

/// A quieter voice is background when it fills at least `PAUSES` pauses of the one in front within the remembered 10 s,
/// until it no longer fills more than one. A pause is shorter than `PAUSE_LENGTH` frames. Measured: up to 13 such pauses
/// with someone in the background, and none in conversations, even if one side keeps saying "mm".
const PAUSES: usize = 3;
const PAUSE_LENGTH: usize = 30;
/// Whoever talks alone for this many frames is heard, however quiet and whether background or not. The main speaker may
/// have left, or someone may have turned the volume down.
const TURN: usize = 500;

/// How far the voices trail the sound given to `SpeakerLock::push`, at most, in samples at `rate`.
pub fn delay(rate: usize) -> usize {
    let filters = 2 * Resampler::ZEROS;
    ((WINDOW + filters) * rate).div_ceil(RATE)
}

pub struct Model {
    step: Step,
    /// To and from a thread with models of its own that gets to know voices.
    tasks: Sender<Task>,
    ready: Receiver<Result<Voice>>,
}

impl Model {
    /// Returns when the live model is ready. Its thread loads its own in the meantime.
    pub fn load(folder: &Path) -> Result<Self> {
        let step = Step::load(folder)?;
        let (tasks, queue) = mpsc::channel::<Task>();
        let (answer, ready) = mpsc::channel();
        let folder = folder.to_owned();
        thread::spawn(move || {
            let (mut enroll, mut step) = match (Enroll::load(&folder), Step::load(&folder)) {
                (Ok(enroll), Ok(step)) => (enroll, step),
                (Err(error), _) | (_, Err(error)) => {
                    let _ = answer.send(Err(error));
                    return;
                }
            };
            for task in queue {
                if answer.send(task.run(&mut enroll, &mut step)).is_err() {
                    return;
                }
            }
        });
        Ok(Self { step, tasks, ready })
    }
}

fn stopped<T>(_: T) -> ort::Error {
    ort::Error::new("the thread that gets to know voices has stopped")
}

/// A voice to get to know.
struct Task {
    /// Three seconds of it.
    sample: Vec<f32>,
    /// What was heard so far, and the number of its first frame.
    sound: Vec<f32>,
    first: usize,
    /// What is heard while this is under way.
    since: Arc<Mutex<Vec<f32>>>,
    /// The rate its answers should have.
    rate: usize,
}

fn take(since: &Mutex<Vec<f32>>) -> Vec<f32> {
    mem::take(&mut since.lock().unwrap_or_else(PoisonError::into_inner))
}

impl Task {
    fn run(self, enroll: &mut Enroll, step: &mut Step) -> Result<Voice> {
        let mut voice = Voice {
            stream: Stream::new(enroll, &self.sample)?,
            from_model: Resampler::new(RATE, self.rate),
            ready: Vec::new(),
            skip: 0,
            blend: 0.0,
            behind: false,
            gone: false,
            first: self.first,
            said: Vec::new(),
            part: (0.0, 0),
            now: 0.0,
            level: energy(&self.sample) / (SAMPLE / FRAME) as f32,
            last: 0,
        };
        // Play the model what was heard so far. Started mid-sentence, it can take the speaker for background.
        let mut sound = self.sound;
        while !sound.is_empty() {
            voice.hear(step, &sound)?;
            sound = take(&self.since);
        }
        Ok(voice)
    }
}

/// Someone the listener may hear.
struct Voice {
    stream: Stream,
    from_model: Resampler,
    /// Answers that have not been played. Once `skip` is 0, the first belongs to the first of `SpeakerLock::unanswered`.
    ready: Vec<f32>,
    /// Samples still to come that cover sound already played.
    skip: usize,
    /// Share of this voice in the output. It moves slowly enough that there is no click.
    blend: f32,
    /// This voice fills the pauses of someone louder, so it is background.
    behind: bool,
    /// Another voice takes its place. It leaves when it can no longer be heard.
    gone: bool,
    /// Energy of its answers in every frame since number `first`, and that of the next frame up to now, with its length.
    said: Vec<f32>,
    first: usize,
    part: (f32, usize),
    /// Energy per frame: just now, and usually when this voice talks.
    now: f32,
    level: f32,
    /// The last frame in which it did most of the talking.
    last: usize,
}

impl Voice {
    /// Plays the model some more sound.
    fn hear(&mut self, step: &mut Step, sound: &[f32]) -> Result<()> {
        let mut voice = Vec::new();
        self.stream.push(step, sound, &mut voice)?;
        for sample in &voice {
            self.part.0 += sample * sample;
            self.part.1 += 1;
            if self.part.1 == FRAME {
                self.said.push(mem::take(&mut self.part).0);
            }
        }
        let excess = self.said.len().saturating_sub(HISTORY);
        self.said.drain(..excess);
        self.first += excess;
        self.from_model.push(&voice, &mut self.ready);
        let played = self.skip.min(self.ready.len());
        self.ready.drain(..played);
        self.skip -= played;
        Ok(())
    }

    /// The number of the first frame it has not answered.
    fn end(&self) -> usize {
        self.first + self.said.len()
    }
}

/// Passes every voice through until someone has talked for three seconds, then only the people in front.
pub struct SpeakerLock {
    model: Model,
    rate: usize,
    /// Whether to wait until a new voice is known.
    patient: bool,
    to_model: Resampler,
    history: History,
    /// The voices it knows, oldest first.
    voices: Vec<Voice>,
    meeting: Option<Meeting>,
    /// The next frame to judge.
    next: usize,
    /// Energy per frame of everyone just now.
    heard: f32,
    /// How likely it is that a stranger is talking, up to 1. From `OPEN` on everyone is heard.
    doubt: f32,
    /// What the stranger has said.
    stranger: Vec<f32>,
    /// Share of everyone in the output.
    everyone: f32,
    /// Samples given to `to_model`, and the latest samples that have no answer yet.
    received: usize,
    unanswered: VecDeque<f32>,
    /// Reused between calls.
    low: Vec<f32>,
}

/// What two voices have to do with each other.
struct Together {
    /// Both are the same person.
    same: bool,
    /// How many short pauses of the one in front the other has filled.
    pauses: usize,
    /// For how many frames now the other has been the only one talking.
    turn: usize,
}

/// A voice that is being learned.
struct Meeting {
    /// See `Task`.
    since: Arc<Mutex<Vec<f32>>>,
    first: usize,
    /// Everyone has been forgotten since it began.
    stale: bool,
}

impl SpeakerLock {
    pub fn new(model: Model, rate: usize) -> Self {
        Self {
            model,
            rate,
            patient: false,
            to_model: Resampler::new(rate, RATE),
            history: History::default(),
            voices: Vec::new(),
            meeting: None,
            next: 0,
            heard: 0.0,
            doubt: 0.0,
            stranger: Vec::new(),
            everyone: 1.0,
            received: 0,
            unanswered: VecDeque::new(),
            low: Vec::new(),
        }
    }

    /// For files: sound waits until a new voice is known, so the result does not depend on how fast this Mac is.
    pub fn patient(model: Model, rate: usize) -> Self {
        Self {
            patient: true,
            ..Self::new(model, rate)
        }
    }

    /// Whether only the people in front are heard just now.
    pub fn is_locked(&self) -> bool {
        self.doubt < OPEN && self.voices.iter().any(|voice| !voice.gone)
    }

    /// Lets every voice through again and gets to know the people in front anew.
    pub fn forget(&mut self) {
        self.history.clear();
        self.voices.iter_mut().for_each(|voice| voice.gone = true);
        if let Some(meeting) = &mut self.meeting {
            meeting.stale = true;
        }
        self.stranger.clear();
        (self.heard, self.doubt) = (0.0, 0.0);
    }

    /// After a pause anyone may talk, for example in another video. So everyone is heard until a known voice has talked for
    /// two thirds of a second.
    pub fn expect_anyone(&mut self) {
        let known = self.voices.iter().any(|voice| !voice.gone);
        if !known {
            return self.forget();
        }
        // Whoever is being learned belongs to what was heard before.
        if let Some(meeting) = &mut self.meeting {
            meeting.stale = true;
        }
        self.doubt = 0.7;
        self.stranger.clear();
        self.heard = 0.0;
        self.voices.iter_mut().for_each(|voice| voice.now = 0.0);
    }

    /// Adds to `out` one sample for each sample of `input`, in order. They may come up to `delay` samples late. The input
    /// must be shorter than the 10 s that are remembered.
    /// `loudness` is the mean square of everything playing, before the voices were isolated.
    pub fn push(&mut self, input: &[f32], loudness: f32, out: &mut Vec<f32>) -> Result<()> {
        self.unanswered.extend(input);
        self.received += input.len();
        self.low.clear();
        self.to_model.push(input, &mut self.low);
        self.history.add(&self.low);
        for voice in &mut self.voices {
            voice.hear(&mut self.model.step, &self.low)?;
        }
        if let Some(meeting) = &self.meeting {
            let mut since = meeting.since.lock().unwrap_or_else(PoisonError::into_inner);
            since.extend(&self.low);
        }
        let audible = AUDIBLE * loudness * FRAME as f32;
        self.judge(audible);
        self.meet(audible)?;
        self.answer(out);
        Ok(())
    }

    /// Works out who is talking, for every frame that all known voices have answered.
    fn judge(&mut self, audible: f32) {
        let answered = self.voices.iter().map(Voice::end).min();
        let end = answered.map_or(self.history.end(), |end| end.min(self.history.end()));
        let present = self.voices.iter().filter(|voice| !voice.gone);
        let mut front = present.map(|voice| voice.level).fold(0.0, f32::max);
        // Someone may have turned the volume down since the people in front last talked. And whoever is much quieter than
        // they were gets a turn after 5 s of it.
        for (recent, share) in [(HISTORY, 1.0), (TURN, 0.1)] {
            if let Some((_, energy)) = self.history.loudest(recent) {
                let level = energy / (SAMPLE / FRAME) as f32;
                if level < share * front {
                    front = level;
                }
            }
        }
        let judged = self.next.max(self.history.dropped)..end;
        self.next = judged.end.max(self.next);
        for at in judged.clone() {
            self.heard += (self.history.power(at) - self.heard) * NOW;
            let mut known = 0.0;
            for voice in &mut self.voices {
                voice.now += (voice.said[at - voice.first] - voice.now) * NOW;
                known += voice.now;
            }
            if front == 0.0 || self.heard < audible.max(PAUSE * front) {
                continue;
            }
            if known < PRESENT * self.heard {
                let doubt = DOUBT * (self.heard / front).powi(QUIETER);
                self.doubt = (self.doubt + doubt.max(OPEN / TURN as f32)).min(1.0);
                self.stranger.extend(self.history.frame(at));
                let excess = self.stranger.len().saturating_sub(2 * SAMPLE);
                self.stranger.drain(..excess);
                continue;
            }
            self.doubt *= TRUST;
            if self.doubt < OPEN / 10.0 {
                self.stranger.clear();
            }
            for voice in &mut self.voices {
                if voice.now > 0.5 * self.heard {
                    voice.level += (voice.now - voice.level) * LEVEL;
                    voice.last = at;
                }
            }
        }
        if !judged.is_empty() {
            self.rank();
        }
    }

    /// Finds out which voices are background.
    fn rank(&mut self) {
        let present = (0..self.voices.len()).filter(|at| !self.voices[*at].gone);
        let level = |at: &usize| self.voices[*at].level;
        let Some(front) = present.max_by(|a, b| level(a).total_cmp(&level(b))) else {
            return;
        };
        self.voices[front].behind = false;
        for other in (0..self.voices.len()).filter(|other| *other != front) {
            if self.voices[other].gone {
                continue;
            }
            let together = self.compare(front, other);
            if together.same {
                // The older one did not recognise this person, or there would be no other.
                self.voices[front.min(other)].gone = true;
                return;
            }
            let quieter = self.voices[other].level < 0.7 * self.voices[front].level;
            let voice = &mut self.voices[other];
            let fills = together.pauses >= if voice.behind { 2 } else { PAUSES };
            voice.behind = quieter && fills && together.turn < TURN;
        }
    }

    /// Compares what two voices have said in the frames that are remembered.
    fn compare(&self, front: usize, other: usize) -> Together {
        let (front, other) = (&self.voices[front], &self.voices[other]);
        let start = front.first.max(other.first).max(self.history.dropped);
        let end = front.end().min(other.end()).min(self.history.end());
        let pause = PAUSE * front.level.min(other.level);
        // Energy of everyone while the one in front does most of the talking, of the two together, and the length of that.
        let (mut all, mut both, mut frames) = (0.0, 0.0, 0);
        // Who is talking, and for how many frames in a row. Shorter than 30 ms does not count.
        let (mut talking, mut run) = (None, 0);
        // The last frame of each, and the first of the other since then.
        let (mut front_last, mut other_last, mut other_began) = (None, start, None);
        let mut pauses = 0;
        for at in start..end {
            let (one, two) = (front.said[at - front.first], other.said[at - other.first]);
            let most = 0.5 * self.history.power(at);
            if most < pause || one.max(two) < most {
                continue;
            }
            let in_front = one >= most;
            if in_front {
                all += self.history.power(at);
                both += one + two;
                frames += 1;
            }
            run = if talking == Some(in_front) {
                run + 1
            } else {
                1
            };
            talking = Some(in_front);
            if run < 3 {
                continue;
            }
            if in_front {
                let paused = front_last.is_some_and(|last| at - last < PAUSE_LENGTH);
                pauses += usize::from(other_began.take().is_some() && paused);
                front_last = Some(at);
            } else {
                other_began.get_or_insert(at);
                other_last = at;
            }
        }
        Together {
            // Then both models keep all of what is said. Of two people who talk at once, each keeps one.
            same: frames >= 150 && both > 1.5 * all,
            pauses,
            turn: other_began.map_or(0, |began| other_last - began),
        }
    }

    /// Gets to know a voice when it is time to.
    fn meet(&mut self, audible: f32) -> Result<()> {
        if self.meeting.is_none() {
            let sample = if self.voices.iter().any(|voice| !voice.gone) {
                if self.doubt < OPEN || self.stranger.len() < SAMPLE {
                    return Ok(());
                }
                self.stranger.split_off(self.stranger.len() - SAMPLE)
            } else {
                let sample = self.history.sample();
                match sample.filter(|_| self.history.has_voice(audible)) {
                    Some(sample) => sample.to_vec(),
                    None => return Ok(()),
                }
            };
            let meeting = Meeting {
                since: Arc::default(),
                first: self.history.dropped,
                stale: false,
            };
            let task = Task {
                sample,
                sound: self.history.sound.clone(),
                first: meeting.first,
                since: Arc::clone(&meeting.since),
                rate: self.rate,
            };
            self.meeting = Some(meeting);
            self.model.tasks.send(task).map_err(stopped)?;
        }
        let mut voice = match self.model.ready.try_recv() {
            Ok(voice) => voice?,
            Err(TryRecvError::Empty) if self.patient => {
                self.model.ready.recv().map_err(stopped)??
            }
            Err(TryRecvError::Empty) => return Ok(()),
            Err(error) => return Err(stopped(error)),
        };
        let Some(meeting) = self.meeting.take().filter(|meeting| !meeting.stale) else {
            return Ok(());
        };
        let answered = self.received - self.unanswered.len();
        voice.skip = answered - meeting.first * self.rate / 100;
        voice.hear(&mut self.model.step, &take(&meeting.since))?;
        voice.now = self.heard;
        voice.last = self.next;
        self.voices.push(voice);
        self.doubt = 0.0;
        self.stranger.clear();
        self.rank();
        self.make_room();
        Ok(())
    }

    /// When it knows one voice too many, whoever is background leaves, or else whoever has been quiet the longest.
    fn make_room(&mut self) {
        let present = self.voices.iter_mut().filter(|voice| !voice.gone);
        let mut present: Vec<_> = present.collect();
        if present.len() > VOICES {
            present.sort_by_key(|voice| (!voice.behind, voice.last));
            present[0].gone = true;
        }
    }

    /// Moves what is ready into `out`: everyone, or the people in front.
    fn answer(&mut self, out: &mut Vec<f32>) {
        let ready = self.voices.iter().map(|voice| voice.ready.len()).min();
        let Some(due) = ready else {
            self.everyone = 1.0;
            out.extend(self.unanswered.drain(..));
            return;
        };
        let locked = self.is_locked();
        // From nothing to all of a voice in 10 ms.
        let step = 1.0 / (self.rate as f32 * 0.01);
        let fade = |blend: &mut f32, audible: bool| {
            *blend = (*blend + if audible { step } else { -step }).clamp(0.0, 1.0);
            *blend
        };
        let start = out.len();
        let every = self.unanswered.drain(..due);
        out.extend(every.map(|sample| sample * fade(&mut self.everyone, !locked)));
        for voice in &mut self.voices {
            let audible = locked && !voice.behind && !voice.gone;
            for (sample, said) in out[start..].iter_mut().zip(voice.ready.drain(..due)) {
                *sample += said * fade(&mut voice.blend, audible);
            }
        }
        self.voices.retain(|voice| !voice.gone || voice.blend > 0.0);
    }
}

fn energy(sound: &[f32]) -> f32 {
    sound.iter().map(|s| s * s).sum()
}

/// The last `HISTORY` frames of everyone at the model's rate, plus a part of the next one.
#[derive(Default)]
struct History {
    sound: Vec<f32>,
    /// Energy of each whole frame in `sound`.
    energies: Vec<f32>,
    /// Frames that were here and are gone. It is also the number of the first one that is still here.
    dropped: usize,
}

impl History {
    fn add(&mut self, sound: &[f32]) {
        self.sound.extend(sound);
        let new = self.sound[self.energies.len() * FRAME..]
            .as_chunks::<FRAME>()
            .0;
        self.energies.extend(new.iter().map(|frame| energy(frame)));
        self.drop(self.energies.len().saturating_sub(HISTORY));
    }

    /// Forgets all sound but the start of the next frame, so that frames stay lined up with the start of the stream.
    fn clear(&mut self) {
        self.drop(self.energies.len());
    }

    fn drop(&mut self, frames: usize) {
        self.sound.drain(..frames * FRAME);
        self.energies.drain(..frames);
        self.dropped += frames;
    }

    /// The number of the frame that comes next.
    fn end(&self) -> usize {
        self.dropped + self.energies.len()
    }

    fn power(&self, number: usize) -> f32 {
        self.energies[number - self.dropped]
    }

    fn frame(&self, number: usize) -> &[f32] {
        &self.sound[(number - self.dropped) * FRAME..][..FRAME]
    }

    /// Whether someone has talked for 3 s. `audible` is the least energy of a frame of voice.
    fn has_voice(&self, audible: f32) -> bool {
        let frames = self.energies.iter().filter(|energy| **energy > audible);
        frames.count() >= SAMPLE / FRAME
    }

    /// Where the loudest 3 s of the last `recent` frames start, and their energy. `None` before there are that many.
    fn loudest(&self, recent: usize) -> Option<(usize, f32)> {
        const LENGTH: usize = SAMPLE / FRAME;
        let first = self.energies.len().saturating_sub(recent);
        let mut energy: f32 = self.energies.get(first..first + LENGTH)?.iter().sum();
        let mut best = (first, energy);
        for start in first + 1..=self.energies.len() - LENGTH {
            energy += self.energies[start + LENGTH - 1] - self.energies[start - 1];
            if energy > best.1 {
                best = (start, energy);
            }
        }
        Some(best)
    }

    /// The loudest 3 s of sound.
    fn sample(&self) -> Option<&[f32]> {
        let (start, _) = self.loudest(HISTORY)?;
        Some(&self.sound[start * FRAME..][..SAMPLE])
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ops::Range;
    use std::time::Duration;

    use super::*;

    fn model() -> Model {
        Model::load(Path::new("models")).expect("run scripts/fetch-models.sh first")
    }

    fn tone(rate: usize, seconds: usize, level: f32) -> Vec<f32> {
        let turn = 440.0 * std::f32::consts::TAU / rate as f32;
        (0..rate * seconds)
            .map(|at| (at as f32 * turn).sin() * level)
            .collect()
    }

    #[test]
    fn a_voice_sample_is_the_loudest_three_seconds_once_someone_has_talked_that_long() {
        let audible = 1e-5 * FRAME as f32;
        let mut history = History::default();
        history.add(&vec![0.0; 4 * RATE]);
        assert!(!history.has_voice(audible), "silence is not a voice");
        history.add(&tone(RATE, 2, 0.05));
        assert!(!history.has_voice(audible), "two seconds are not enough");
        let loud = tone(RATE, 3, 0.3);
        history.add(&loud);
        history.add(&vec![0.0; RATE]);
        assert!(history.has_voice(audible));
        let sample = history.sample().unwrap();
        assert_eq!(sample, loud, "should be exactly the loud part");
    }

    #[test]
    fn after_forgetting_frames_are_still_counted_from_the_start() {
        let sound = tone(RATE, 1, 0.1);
        let mut history = History::default();
        history.add(&sound[..FRAME * 3 / 2]);
        history.clear();
        history.add(&sound[FRAME * 3 / 2..FRAME * 3]);
        assert_eq!((history.dropped, history.end()), (1, 3));
        assert_eq!(history.frame(1), &sound[FRAME..2 * FRAME]);
    }

    /// The audio thread counts on this: an answer for every sample, in order, never later than `delay`.
    #[test]
    fn every_sample_is_answered_in_time_whoever_comes_and_goes() {
        let rate = 48_000;
        let tone = tone(rate, 1, 0.1);
        for mut lock in [
            SpeakerLock::patient(model(), rate),
            SpeakerLock::new(model(), rate),
        ] {
            let (mut sent, mut answers) = (0, Vec::new());
            for round in 0..3 {
                let mut locked = 0;
                for block in tone.chunks(128).cycle() {
                    lock.push(block, 0.005, &mut answers).unwrap();
                    sent += block.len();
                    let late = sent - answers.len();
                    assert!(late <= delay(rate), "round {round}: {late} samples late");
                    locked += usize::from(lock.is_locked());
                    if locked > 200 {
                        break;
                    }
                    if !lock.patient && lock.meeting.is_some() {
                        thread::sleep(Duration::from_millis(1));
                    }
                    assert!(sent < 300 * rate, "round {round}: it knows nobody");
                }
                lock.forget();
            }
        }
    }

    fn say(voice: &str) -> Vec<f32> {
        let name = format!("vaccuum-bg-test-{}-{voice}.wav", std::process::id());
        let file = std::env::temp_dir().join(name);
        let text = "The harbour was quiet that morning, and nobody expected the letter to arrive before noon. "
            .repeat(6);
        let said = std::process::Command::new("say")
            .args(["-v", voice, "--file-format=WAVE"])
            .args(["--data-format=LEF32@48000", "-o"])
            .arg(&file)
            .arg(text)
            .status();
        assert!(
            said.is_ok_and(|s| s.success()),
            "could not read with {voice}"
        );
        let mut wav = hound::WavReader::open(&file).unwrap();
        let sound = wav.samples::<f32>().map(|s| s.unwrap()).collect();
        std::fs::remove_file(&file).unwrap();
        sound
    }

    /// Someone reading aloud, from macOS's own voices, at a steady loudness.
    fn reading(voice: &str, seconds: usize, level: f32) -> Vec<f32> {
        // Each voice once, and one after another: macOS hangs now and then when many programs want to talk.
        static VOICES: Mutex<BTreeMap<String, Vec<f32>>> = Mutex::new(BTreeMap::new());
        let mut voices = VOICES.lock().unwrap_or_else(PoisonError::into_inner);
        let sound = voices.entry(voice.into()).or_insert_with(|| say(voice));
        let sound = &sound[..seconds * 48_000];
        let loudness = (energy(sound) / sound.len() as f32).sqrt();
        sound.iter().map(|s| s / loudness * level).collect()
    }

    fn listen(mut lock: SpeakerLock, sound: &[f32]) -> Vec<f32> {
        let mut heard = Vec::new();
        for block in sound.chunks(512) {
            lock.push(block, 0.01, &mut heard).unwrap();
            if !lock.patient && lock.meeting.is_some() {
                // As fast as it would play.
                thread::sleep(Duration::from_secs_f64(512.0 / 48_000.0));
            }
        }
        heard
    }

    /// How much of `sound` is heard in `seconds`, from 0 to 1. Sound in the wrong place does not count.
    fn kept(heard: &[f32], sound: &[f32], seconds: Range<usize>) -> f32 {
        let span = seconds.start * 48_000..seconds.end * 48_000;
        let (heard, sound) = (&heard[span.clone()], &sound[span]);
        let common: f32 = heard.iter().zip(sound).map(|(h, s)| h * s).sum();
        common / energy(sound)
    }

    #[test]
    fn two_people_who_take_turns_are_both_heard() {
        let (one, two) = (reading("Daniel", 18, 0.1), reading("Karen", 14, 0.1));
        let turn =
            |voice: &[f32], from: usize, to: usize| voice[from * 48_000..to * 48_000].to_vec();
        let sound = [
            turn(&one, 0, 12),
            turn(&two, 0, 7),
            turn(&one, 12, 15),
            turn(&two, 7, 10),
            turn(&one, 15, 18),
            turn(&two, 10, 14),
        ]
        .concat();
        for lock in [
            SpeakerLock::patient(model(), 48_000),
            SpeakerLock::new(model(), 48_000),
        ] {
            let live = !lock.patient;
            let heard = listen(lock, &sound);
            for turn in [1..12, 13..19, 19..22, 22..25, 25..28, 28..31] {
                let share = kept(&heard, &sound, turn.clone());
                assert!(share > 0.8, "{share} is left of {turn:?}, live: {live}");
            }
        }
    }

    /// The same video goes on after a pause, or another one starts.
    #[test]
    fn after_a_pause_a_known_voice_is_followed_at_once_and_a_new_one_is_heard_from_the_start() {
        let (one, two) = (reading("Daniel", 14, 0.1), reading("Karen", 5, 0.1));
        let second = 48_000;
        for (next, known) in [(&one[9 * second..], true), (&two[..], false)] {
            let mut lock = SpeakerLock::patient(model(), 48_000);
            let mut heard = Vec::new();
            let mut play = |lock: &mut SpeakerLock, sound: &[f32]| {
                for block in sound.chunks(512) {
                    lock.push(block, 0.01, &mut heard).unwrap();
                }
            };
            play(&mut lock, &one[..9 * second]);
            assert!(lock.is_locked());
            lock.expect_anyone();
            play(&mut lock, &next[..second]);
            assert_eq!(lock.is_locked(), known, "after one second");
            play(&mut lock, &next[second..5 * second]);
            let sound = [&one[..9 * second], &next[..5 * second]].concat();
            for span in [9..10, 10..13] {
                let share = kept(&heard, &sound, span.clone());
                assert!(share > 0.8, "{share} is left of {span:?}, known: {known}");
            }
        }
    }

    #[test]
    fn a_much_quieter_speaker_is_heard_within_six_seconds() {
        let second = 48_000;
        let sound = [&reading("Daniel", 8, 0.1)[..], &reading("Karen", 9, 0.01)].concat();
        let heard = listen(SpeakerLock::patient(model(), second), &sound);
        let share = kept(&heard, &sound, 14..16);
        assert!(share > 0.8, "{share} is left");
    }

    /// The listener turns the volume far down. Later someone new talks.
    #[test]
    fn a_new_speaker_is_heard_after_the_volume_was_turned_down() {
        let second = 48_000;
        let sound = [
            &reading("Daniel", 8, 0.1)[..],
            &reading("Daniel", 12, 0.008),
            &reading("Karen", 8, 0.008),
        ]
        .concat();
        let heard = listen(SpeakerLock::patient(model(), second), &sound);
        for span in [9..20, 22..27] {
            let share = kept(&heard, &sound, span.clone());
            assert!(share > 0.8, "{share} is left of {span:?}");
        }
    }

    /// A video is stopped before anyone is known, and the speaker of the next one is quieter.
    #[test]
    fn sound_from_before_a_pause_does_not_decide_who_is_followed_after_it() {
        let second = 48_000;
        let sound = [&reading("Daniel", 2, 0.1)[..], &reading("Karen", 8, 0.03)].concat();
        let mut lock = SpeakerLock::patient(model(), second);
        let mut heard = Vec::new();
        for (at, block) in sound.chunks(512).enumerate() {
            if at == 2 * second / 512 {
                lock.expect_anyone();
            }
            lock.push(block, 0.001, &mut heard).unwrap();
        }
        let share = kept(&heard, &sound, 3..9);
        assert!(share > 0.8, "{share} is left of the next speaker");
    }

    /// Someone who says "mm" while listening is not background, and is heard when it is their turn.
    #[test]
    fn a_partner_who_keeps_nodding_along_is_heard_afterwards() {
        let second = 48_000;
        let (one, two) = (reading("Daniel", 18, 0.1), reading("Karen", 12, 0.07));
        let syllables = two.windows(second / 5).step_by(second / 20);
        let mm = syllables
            .max_by(|a, b| energy(a).total_cmp(&energy(b)))
            .unwrap();
        let mut sound = [&one[..6 * second], &two[..6 * second]].concat();
        for talk in one[6 * second..].chunks_exact(6 * second / 5) {
            sound.extend(talk);
            for part in [&vec![0.0; second / 10], mm, &vec![0.0; second / 10]] {
                sound.extend(part);
            }
        }
        let turn = sound.len() / second;
        sound.extend(&two[8 * second..12 * second]);
        let heard = listen(SpeakerLock::patient(model(), 48_000), &sound);
        let share = kept(&heard, &sound, turn + 1..turn + 3);
        assert!(share > 0.8, "{share} is left of the partner's turn");
    }

    #[test]
    fn a_quieter_voice_stays_away_in_the_pauses() {
        let mut sound = reading("Daniel", 10, 0.1);
        sound.extend(reading("Karen", 3, 0.04));
        sound.extend(reading("Daniel", 6, 0.1));
        let heard = listen(SpeakerLock::patient(model(), 48_000), &sound);
        assert!(
            kept(&heard, &sound, 11..13) < 0.05,
            "the other voice came through"
        );
        assert!(
            kept(&heard, &sound, 13..18) > 0.5,
            "the main speaker was lost"
        );
    }

    #[test]
    fn a_quieter_speaker_is_let_through_once_the_first_has_gone() {
        let mut sound = reading("Daniel", 8, 0.1);
        sound.extend(reading("Karen", 16, 0.06));
        let heard = listen(SpeakerLock::patient(model(), 48_000), &sound);
        assert!(
            kept(&heard, &sound, 5..8) > 0.5,
            "the first speaker was lost"
        );
        assert!(
            kept(&heard, &sound, 14..23) > 0.5,
            "the second speaker is still muted after 6 seconds"
        );
    }

    /// Someone in the background is heard first. Then the main speaker talks over them.
    #[test]
    fn a_louder_speaker_is_heard_at_once_and_the_one_behind_falls_silent() {
        let (behind, main) = (reading("Karen", 20, 0.03), reading("Daniel", 12, 0.1));
        let mut sound = behind.clone();
        for (at, sample) in main.iter().enumerate() {
            sound[5 * 48_000 + at] += sample;
        }
        let heard = listen(SpeakerLock::patient(model(), 48_000), &sound);
        let share = kept(&heard, &sound, 6..17);
        assert!(share > 0.5, "{share} is left of the main speaker");
        let share = kept(&heard, &sound, 17..19);
        assert!(share < 0.05, "{share} of the voice behind came through");
    }
}

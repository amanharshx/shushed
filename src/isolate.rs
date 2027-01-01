//! Apple's voice isolation (AUSoundIsolation) on one channel of sound.
//!
//! One channel is deliberate. Fed two, the unit takes 20 ms more and removes no more music.

use std::ffi::c_void;
use std::ptr::{self, NonNull};

use objc2_audio_toolbox::*;
use objc2_core_audio_types::*;

use crate::hal::{Error, Result, check};

/// Not in Apple's headers. Left on, the unit holds the sound back for another 20 ms and does nothing with it in that time.
/// Has to be set before the unit starts.
const HOLDS_BACK: AudioUnitPropertyID = 70_000;

pub struct Isolator {
    unit: AudioUnit,
    /// The block being processed, which the unit asks `supply` for. Boxed so that its address never changes.
    block: Box<Block>,
    sample_time: f64,
    /// How far the output trails the input, in samples.
    pub delay: usize,
}

struct Block {
    samples: *const f32,
    frames: usize,
}

// SAFETY: the unit may be used from any thread, one at a time, which `&mut self` guarantees.
unsafe impl Send for Isolator {}

impl Isolator {
    /// The longest block `process` accepts.
    pub const MAX_FRAMES: usize = 4096;

    pub fn new(sample_rate: f64) -> Result<Self> {
        let description = AudioComponentDescription {
            componentType: kAudioUnitType_Effect,
            componentSubType: kAudioUnitSubType_AUSoundIsolation,
            componentManufacturer: kAudioUnitManufacturer_Apple,
            componentFlags: 0,
            componentFlagsMask: 0,
        };
        let format = AudioStreamBasicDescription {
            mSampleRate: sample_rate,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat
                | kAudioFormatFlagIsPacked
                | kAudioFormatFlagIsNonInterleaved,
            mBytesPerPacket: 4,
            mFramesPerPacket: 1,
            mBytesPerFrame: 4,
            mChannelsPerFrame: 1,
            mBitsPerChannel: 32,
            mReserved: 0,
        };
        let mut unit: AudioUnit = ptr::null_mut();
        // SAFETY: `description` and `unit` are valid for the calls.
        unsafe {
            let component = AudioComponentFindNext(ptr::null_mut(), NonNull::from(&description));
            if component.is_null() {
                return Err(Error {
                    call: "finding voice isolation",
                    status: 0,
                });
            }
            check(
                "loading voice isolation",
                AudioComponentInstanceNew(component, NonNull::from(&mut unit)),
            )?;
        }
        let mut this = Self {
            unit,
            block: Box::new(Block {
                samples: ptr::null(),
                frames: 0,
            }),
            sample_time: 0.0,
            delay: 0,
        };
        let input = AURenderCallbackStruct {
            inputProc: Some(supply),
            inputProcRefCon: (&raw mut *this.block).cast(),
        };
        // SAFETY: each property is given the type its documentation names; `block` lives as long as the unit.
        unsafe {
            this.set(
                kAudioUnitProperty_StreamFormat,
                kAudioUnitScope_Input,
                &format,
            )?;
            this.set(
                kAudioUnitProperty_StreamFormat,
                kAudioUnitScope_Output,
                &format,
            )?;
            this.set(
                kAudioUnitProperty_MaximumFramesPerSlice,
                kAudioUnitScope_Global,
                &(Self::MAX_FRAMES as u32),
            )?;
            this.set(
                kAudioUnitProperty_SetRenderCallback,
                kAudioUnitScope_Input,
                &input,
            )?;
            // Only asked for, because a macOS that does not know it says no. `delay` below is right either way.
            let _ = this.set(HOLDS_BACK, kAudioUnitScope_Global, &0u32);
            check("starting voice isolation", AudioUnitInitialize(unit))?;
            // The "high quality" model adds 36 ms more delay and removed less music.
            for (parameter, value) in [
                (
                    kAUSoundIsolationParam_SoundToIsolate,
                    kAUSoundIsolationSoundType_Voice as f32,
                ),
                (kAUSoundIsolationParam_WetDryMixPercent, 100.0),
            ] {
                check(
                    "setting up voice isolation",
                    AudioUnitSetParameter(unit, parameter, kAudioUnitScope_Global, 0, value, 0),
                )?;
            }
            let (mut seconds, mut size) = (0f64, 8u32);
            check(
                "reading the voice isolation delay",
                AudioUnitGetProperty(
                    unit,
                    kAudioUnitProperty_Latency,
                    kAudioUnitScope_Global,
                    0,
                    NonNull::from(&mut seconds).cast(),
                    NonNull::from(&mut size),
                ),
            )?;
            this.delay = (seconds * sample_rate).round() as usize;
        }
        Ok(this)
    }

    /// # Safety
    /// `T` must be the type `property` is documented to hold.
    unsafe fn set<T>(&self, property: u32, scope: u32, value: &T) -> Result<()> {
        // SAFETY: `value` is valid for its own size.
        check("configuring voice isolation", unsafe {
            AudioUnitSetProperty(
                self.unit,
                property,
                scope,
                0,
                ptr::from_ref(value).cast(),
                size_of::<T>() as u32,
            )
        })
    }

    /// Replaces `block` with the voice in it, `delay` samples late. Safe to call on the audio thread.
    pub fn process(&mut self, block: &mut [f32], scratch: &mut [f32]) -> Result<()> {
        let frames = block.len();
        let scratch = &mut scratch[..frames];
        *self.block = Block {
            samples: block.as_ptr(),
            frames,
        };
        let mut list = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: 1,
                mDataByteSize: (frames * 4) as u32,
                mData: scratch.as_mut_ptr().cast(),
            }],
        };
        // SAFETY: all zeroes is a valid AudioTimeStamp.
        let mut time: AudioTimeStamp = unsafe { std::mem::zeroed() };
        time.mFlags = AudioTimeStampFlags::SampleTimeValid;
        // The time must move on every call. Given the same time twice, the unit returns the same sound twice.
        time.mSampleTime = self.sample_time;
        self.sample_time += frames as f64;
        let mut flags = AudioUnitRenderActionFlags(0);
        // SAFETY: `list` points at `frames` writable samples, and `block` stays put until the call returns.
        let status = unsafe {
            AudioUnitRender(
                self.unit,
                &mut flags,
                NonNull::from(&time),
                0,
                frames as u32,
                NonNull::from(&mut list),
            )
        };
        self.block.samples = ptr::null();
        check("isolating the voice", status)?;
        // The unit may answer with a buffer of its own instead of filling ours.
        // SAFETY: either way it points at `frames` samples.
        unsafe {
            ptr::copy_nonoverlapping(
                list.mBuffers[0].mData.cast_const().cast::<f32>(),
                block.as_mut_ptr(),
                frames,
            )
        };
        Ok(())
    }
}

#[cfg(test)]
impl Isolator {
    /// From now on the unit refuses to work.
    pub fn stop_working(&mut self) {
        // SAFETY: created in `new`, and no render is running while we hold `&mut self`.
        unsafe { AudioUnitUninitialize(self.unit) };
    }
}

impl Drop for Isolator {
    fn drop(&mut self) {
        // SAFETY: created in `new`, and no render is running while we hold `&mut self`.
        unsafe {
            AudioUnitUninitialize(self.unit);
            AudioComponentInstanceDispose(self.unit);
        }
    }
}

unsafe extern "C-unwind" fn supply(
    block: NonNull<c_void>,
    _flags: NonNull<AudioUnitRenderActionFlags>,
    _time: NonNull<AudioTimeStamp>,
    _bus: u32,
    frames: u32,
    list: *mut AudioBufferList,
) -> i32 {
    // SAFETY: called from inside `process`, which set `block`; the unit passes a one-buffer list with room for `frames`.
    unsafe {
        let block = block.cast::<Block>().as_ref();
        let buffer = &mut (*list).mBuffers[0];
        let frames = frames as usize;
        if block.samples.is_null() || frames > block.frames {
            return kAudioUnitErr_TooManyFramesToProcess;
        }
        if buffer.mData.is_null() {
            buffer.mData = block.samples.cast_mut().cast();
        } else {
            ptr::copy_nonoverlapping(block.samples, buffer.mData.cast(), frames);
        }
        buffer.mDataByteSize = (frames * 4) as u32;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selftest::shift;
    use crate::testing::reading;

    #[test]
    fn the_voice_comes_out_as_late_as_the_unit_says() {
        let voice = reading("Daniel", 6, 0.1);
        for rate in [44_100, 48_000] {
            let mut isolator = Isolator::new(rate as f64).unwrap();
            let (mut heard, mut scratch) = (voice.clone(), vec![0.0; 128]);
            for block in heard.chunks_mut(128) {
                isolator.process(block, &mut scratch).unwrap();
            }
            let (found, said) = (shift(&voice, &heard, 48_000).unwrap(), isolator.delay);
            assert!(
                found.abs_diff(said) <= 1,
                "{found}, not {said}, at {rate} Hz"
            );
        }
    }
}

//! The Core Audio calls the app needs. Everything that is created here is released on drop.

use std::ffi::{CStr, c_void};
use std::fmt;
use std::mem::{self, MaybeUninit};
use std::ptr::{self, NonNull};
use std::slice;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_audio::*;
use objc2_core_audio_types::{AudioBuffer, AudioBufferList, AudioTimeStamp};
use objc2_core_foundation::CFDictionary;
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};

/// A macOS audio call that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error {
    pub call: &'static str,
    pub status: i32,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let code = self.status.to_be_bytes();
        if code.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
            write!(f, "{} failed ('{}')", self.call, code.escape_ascii())
        } else {
            write!(f, "{} failed ({})", self.call, self.status)
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

pub type AudioObject = AudioObjectID;

pub fn check(call: &'static str, status: i32) -> Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(Error { call, status })
    }
}

fn address(selector: u32, scope: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    }
}

/// Reads a property that holds one plain C value.
///
/// # Safety
/// `T` must be the C type Core Audio documents for `selector`.
unsafe fn get<T: Copy>(
    call: &'static str,
    object: AudioObjectID,
    selector: u32,
    scope: u32,
) -> Result<T> {
    let mut value = MaybeUninit::<T>::uninit();
    let mut size = mem::size_of::<T>() as u32;
    let address = address(selector, scope);
    // SAFETY: `value` has room for `size` bytes.
    check(call, unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address),
            0,
            ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    })?;
    // SAFETY: the call succeeded and the caller vouches for the type.
    Ok(unsafe { value.assume_init() })
}

pub fn default_output() -> Result<AudioObjectID> {
    // SAFETY: documented as an AudioObjectID.
    unsafe {
        get(
            "reading the default output",
            kAudioObjectSystemObject as u32,
            kAudioHardwarePropertyDefaultOutputDevice,
            kAudioObjectPropertyScopeGlobal,
        )
    }
}

pub fn sample_rate(device: AudioObjectID) -> Result<f64> {
    // SAFETY: documented as a Float64.
    unsafe {
        get(
            "reading the sample rate",
            device,
            kAudioDevicePropertyNominalSampleRate,
            kAudioObjectPropertyScopeGlobal,
        )
    }
}

fn string(call: &'static str, object: AudioObjectID, selector: u32) -> Result<Retained<NSString>> {
    // SAFETY: only used for properties documented as a CFString the caller releases. CFString and NSString are the same.
    unsafe {
        let string: *mut NSString = get(call, object, selector, kAudioObjectPropertyScopeGlobal)?;
        Retained::from_raw(string).ok_or(Error { call, status: 0 })
    }
}

fn device_uid(device: AudioObjectID) -> Result<Retained<NSString>> {
    string(
        "reading the device id",
        device,
        kAudioDevicePropertyDeviceUID,
    )
}

pub fn device_name(device: AudioObjectID) -> Result<String> {
    string("reading the device name", device, kAudioObjectPropertyName).map(|name| name.to_string())
}

/// Reads a property that is a list of audio objects.
fn list(
    call: &'static str,
    object: AudioObjectID,
    selector: u32,
    scope: u32,
) -> Result<Vec<AudioObjectID>> {
    let address = address(selector, scope);
    let mut size = 0u32;
    // SAFETY: the first call only asks for a size, and the second writes at most that many bytes.
    unsafe {
        check(
            call,
            AudioObjectGetPropertyDataSize(
                object,
                NonNull::from(&address),
                0,
                ptr::null(),
                NonNull::from(&mut size),
            ),
        )?;
        let mut objects = vec![0; size as usize / mem::size_of::<AudioObjectID>()];
        if objects.is_empty() {
            return Ok(objects);
        }
        let into = NonNull::from(objects.as_mut_slice()).cast();
        check(
            call,
            AudioObjectGetPropertyData(
                object,
                NonNull::from(&address),
                0,
                ptr::null(),
                NonNull::from(&mut size),
                into,
            ),
        )?;
        // Some may have gone between the two calls.
        objects.truncate(size as usize / mem::size_of::<AudioObjectID>());
        Ok(objects)
    }
}

fn input_streams(device: AudioObjectID) -> Result<usize> {
    list(
        "listing input streams",
        device,
        kAudioDevicePropertyStreams,
        kAudioObjectPropertyScopeInput,
    )
    .map(|s| s.len())
}

/// The two channels that an output plays stereo sound on, counted from 0. People with more than two choose them in
/// Audio MIDI Setup.
fn stereo_channels(output: AudioObjectID) -> [usize; 2] {
    // SAFETY: documented as two UInt32.
    unsafe {
        get::<[u32; 2]>(
            "reading the stereo channels",
            output,
            kAudioDevicePropertyPreferredChannelsForStereo,
            kAudioObjectPropertyScopeOutput,
        )
    }
    .map_or([0, 1], |pair| {
        pair.map(|channel| channel.max(1) as usize - 1)
    })
}

/// Every process that macOS knows to use sound, playing or not.
pub fn processes() -> Result<Vec<AudioObjectID>> {
    list(
        "listing processes",
        kAudioObjectSystemObject as u32,
        kAudioHardwarePropertyProcessObjectList,
        kAudioObjectPropertyScopeGlobal,
    )
}

pub fn process_id(process: AudioObjectID) -> Result<i32> {
    // SAFETY: documented as a pid_t.
    unsafe {
        get(
            "reading a process id",
            process,
            kAudioProcessPropertyPID,
            kAudioObjectPropertyScopeGlobal,
        )
    }
}

/// The bundle identifier of a process, or nothing if it has none.
pub fn bundle_id(process: AudioObjectID) -> Result<String> {
    string(
        "reading a bundle identifier",
        process,
        kAudioProcessPropertyBundleID,
    )
    .map(|id| id.to_string())
}

/// Whether a process plays or records at all. Each of these three questions takes macOS a quarter of a millisecond.
pub fn is_running(process: AudioObjectID) -> bool {
    holds(process, kAudioProcessPropertyIsRunning)
}

pub fn is_playing(process: AudioObjectID) -> bool {
    holds(process, kAudioProcessPropertyIsRunningOutput)
}

/// Whether a process uses a microphone. macOS sends no notice when that changes.
pub fn is_recording(process: AudioObjectID) -> bool {
    holds(process, kAudioProcessPropertyIsRunningInput)
}

fn holds(process: AudioObjectID, selector: u32) -> bool {
    // SAFETY: only used for properties documented as a UInt32.
    unsafe {
        get::<u32>(
            "reading what a process does",
            process,
            selector,
            kAudioObjectPropertyScopeGlobal,
        )
    }
    .is_ok_and(|yes| yes != 0)
}

/// The Core Audio object for a running process.
pub fn process(pid: i32) -> Result<AudioObjectID> {
    let call = "finding the process";
    let address = address(
        kAudioHardwarePropertyTranslatePIDToProcessObject,
        kAudioObjectPropertyScopeGlobal,
    );
    let mut object: AudioObjectID = 0;
    let mut size = mem::size_of::<AudioObjectID>() as u32;
    // SAFETY: the qualifier is a pid_t and the result an AudioObjectID, as documented.
    check(call, unsafe {
        AudioObjectGetPropertyData(
            kAudioObjectSystemObject as u32,
            NonNull::from(&address),
            mem::size_of::<i32>() as u32,
            (&raw const pid).cast(),
            NonNull::from(&mut size),
            NonNull::from(&mut object).cast(),
        )
    })?;
    if object == kAudioObjectUnknown {
        Err(Error { call, status: 0 })
    } else {
        Ok(object)
    }
}

/// What a tap listens to.
pub enum Source<'a> {
    EverythingExcept(&'a [AudioObjectID]),
    Only(&'a [AudioObjectID]),
}

/// A copy of what apps are playing, mixed to one channel.
pub struct Tap {
    id: AudioObjectID,
    uid: Retained<NSString>,
    description: Retained<CATapDescription>,
}

// SAFETY: the description is only touched through `&mut self` or while creating the tap.
unsafe impl Send for Tap {}

fn numbers(ids: &[AudioObjectID]) -> Retained<NSArray<NSNumber>> {
    NSArray::from_retained_slice(
        &ids.iter()
            .map(|id| NSNumber::new_u32(*id))
            .collect::<Vec<_>>(),
    )
}

impl Tap {
    /// The apps are silent only while the tap is being read. If this process stops or dies, their own sound comes back.
    pub fn new(source: Source) -> Result<Self> {
        Self::create(source, CATapMuteBehavior::MutedWhenTapped)
    }

    /// The apps go on playing as if nobody listened.
    pub fn without_muting(source: Source) -> Result<Self> {
        Self::create(source, CATapMuteBehavior::Unmuted)
    }

    fn create(source: Source, mutes: CATapMuteBehavior) -> Result<Self> {
        let mut id = 0;
        // SAFETY: plain Objective-C calls with the argument types the class declares.
        unsafe {
            let new = CATapDescription::alloc();
            let description = match source {
                Source::EverythingExcept(ids) => {
                    CATapDescription::initMonoGlobalTapButExcludeProcesses(new, &numbers(ids))
                }
                Source::Only(ids) => {
                    CATapDescription::initMonoMixdownOfProcesses(new, &numbers(ids))
                }
            };
            description.setPrivate(true);
            description.setMuteBehavior(mutes);
            check(
                "creating the tap",
                AudioHardwareCreateProcessTap(Some(&description), &mut id),
            )?;
            Ok(Self {
                id,
                uid: description.UUID().UUIDString(),
                description,
            })
        }
    }

    /// Changes which processes the tap was told to leave out or listen to. It goes on running.
    pub fn set_processes(&mut self, ids: &[AudioObjectID]) -> Result<()> {
        let address = address(
            kAudioTapPropertyDescription,
            kAudioObjectPropertyScopeGlobal,
        );
        let description = Retained::as_ptr(&self.description);
        // SAFETY: the property takes a pointer to a CATapDescription, which macOS copies.
        check("changing the apps to filter", unsafe {
            self.description.setProcesses(&numbers(ids));
            let size = mem::size_of_val(&description) as u32;
            AudioObjectSetPropertyData(
                self.id,
                NonNull::from(&address),
                0,
                ptr::null(),
                size,
                NonNull::from(&description).cast(),
            )
        })
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        // After a restart of macOS's audio service, all of this is gone, and the number may belong to a new tap.
        let uid = string("reading the tap's id", self.id, kAudioTapPropertyUID);
        if uid.is_ok_and(|uid| uid == self.uid) {
            // SAFETY: created in `new` and destroyed once.
            unsafe { AudioHardwareDestroyProcessTap(self.id) };
        }
    }
}

/// A private device that reads taps and plays to a real output in one callback, on that output's clock.
pub struct Aggregate {
    pub id: AudioObjectID,
    uid: Retained<NSString>,
    /// The output's own inputs (a headset's microphone). They come before the taps in the callback's input.
    hardware_inputs: usize,
    taps: usize,
    /// See `stereo_channels`.
    speakers: [usize; 2],
}

impl Aggregate {
    pub fn new(output: AudioObjectID, taps: &[&Tap]) -> Result<Self> {
        let key = |k: &CStr| NSString::from_str(&k.to_string_lossy());
        let output_uid = device_uid(output)?;
        let hardware_inputs = input_streams(output)?;
        let (yes, no) = (NSNumber::new_bool(true), NSNumber::new_bool(false));
        // The default quality resamples with audible clicks when the tap and output clocks differ.
        let drift_quality = NSNumber::new_u32(kAudioAggregateDriftCompensationHighQuality);

        let sub_device = NSDictionary::<NSString, AnyObject>::from_slices(
            &[&*key(kAudioSubDeviceUIDKey)],
            &[output_uid.as_ref()],
        );
        let sub_taps: Vec<_> = taps
            .iter()
            .map(|tap| {
                NSDictionary::<NSString, AnyObject>::from_slices(
                    &[
                        &*key(kAudioSubTapUIDKey),
                        &*key(kAudioSubTapDriftCompensationKey),
                        &*key(kAudioSubTapDriftCompensationQualityKey),
                    ],
                    &[tap.uid.as_ref(), yes.as_ref(), drift_quality.as_ref()],
                )
            })
            .collect();
        let name = NSString::from_str("Shushed");
        let uid = NSString::from_str(&format!("com.amanharshx.shushed.{}", taps[0].uid));
        let sub_devices = NSArray::from_retained_slice(&[sub_device]);
        let sub_taps = NSArray::from_retained_slice(&sub_taps);
        let description = NSDictionary::<NSString, AnyObject>::from_slices(
            &[
                &*key(kAudioAggregateDeviceNameKey),
                &*key(kAudioAggregateDeviceUIDKey),
                &*key(kAudioAggregateDeviceIsPrivateKey),
                &*key(kAudioAggregateDeviceIsStackedKey),
                &*key(kAudioAggregateDeviceTapAutoStartKey),
                &*key(kAudioAggregateDeviceMainSubDeviceKey),
                &*key(kAudioAggregateDeviceSubDeviceListKey),
                &*key(kAudioAggregateDeviceTapListKey),
            ],
            &[
                name.as_ref(),
                uid.as_ref(),
                yes.as_ref(),
                no.as_ref(),
                yes.as_ref(),
                output_uid.as_ref(),
                sub_devices.as_ref(),
                sub_taps.as_ref(),
            ],
        );
        let mut id = 0;
        // SAFETY: NSDictionary and CFDictionary are the same object, and `id` outlives the call.
        check("creating the playback device", unsafe {
            let description = &*Retained::as_ptr(&description).cast::<CFDictionary>();
            AudioHardwareCreateAggregateDevice(description, NonNull::from(&mut id))
        })?;
        let this = Self {
            id,
            uid,
            hardware_inputs,
            taps: taps.len(),
            speakers: stereo_channels(output),
        };
        // If the layout is not what we expect, a microphone could be mistaken for the tap. Don't start.
        if input_streams(id)? != hardware_inputs + taps.len() {
            return Err(Error {
                call: "finding the tap on the playback device",
                status: 0,
            });
        }
        Ok(this)
    }

    pub fn set_buffer_frames(&self, frames: u32) -> Result<()> {
        let address = address(
            kAudioDevicePropertyBufferFrameSize,
            kAudioObjectPropertyScopeGlobal,
        );
        // SAFETY: documented as a UInt32.
        check("setting the buffer size", unsafe {
            AudioObjectSetPropertyData(
                self.id,
                NonNull::from(&address),
                0,
                ptr::null(),
                4,
                NonNull::from(&frames).cast(),
            )
        })
    }

    pub fn buffer_frames(&self) -> Result<u32> {
        // SAFETY: documented as a UInt32.
        unsafe {
            get(
                "reading the buffer size",
                self.id,
                kAudioDevicePropertyBufferFrameSize,
                kAudioObjectPropertyScopeGlobal,
            )
        }
    }
}

impl Drop for Aggregate {
    fn drop(&mut self) {
        // As for the tap, the number may belong to another device by now.
        if device_uid(self.id).is_ok_and(|uid| uid == self.uid) {
            // SAFETY: created in `new` and destroyed once.
            unsafe { AudioHardwareDestroyAggregateDevice(self.id) };
        }
    }
}

/// One turn of the audio callback.
pub struct Cycle<'a> {
    taps: &'a [AudioBuffer],
    output: &'a mut [AudioBuffer],
    speakers: [usize; 2],
    /// Samples between capturing the sound in the taps and playing what we put in the output.
    pub delay: f64,
}

impl Cycle<'_> {
    /// The sound from tap `index`, one channel. Empty when macOS delivered nothing.
    pub fn tap(&self, index: usize) -> &[f32] {
        match self.taps.get(index) {
            // SAFETY: Core Audio owns this buffer for the length of the callback; the tap is one channel of f32.
            Some(b) if !b.mData.is_null() => unsafe {
                slice::from_raw_parts(b.mData.cast(), b.mDataByteSize as usize / 4)
            },
            _ => &[],
        }
    }

    /// Plays one channel on the two speakers for stereo sound and keeps the rest silent.
    pub fn play(&mut self, voice: &[f32]) {
        let all: usize = self.output.iter().map(|b| b.mNumberChannels as usize).sum();
        // Never silent and never on one side only, whatever a driver says.
        let speakers = match self.speakers {
            [left, right] if left != right && left.max(right) < all => [left, right],
            _ => [0, 1],
        };
        let mut before = 0;
        for buffer in self.output.iter_mut() {
            let channels = buffer.mNumberChannels as usize;
            let here = speakers.map(|speaker| speaker.wrapping_sub(before));
            before += channels;
            if buffer.mData.is_null() || channels == 0 {
                continue;
            }
            // SAFETY: as in `tap`, and output buffers are ours to write.
            let samples = unsafe {
                slice::from_raw_parts_mut(
                    buffer.mData.cast::<f32>(),
                    buffer.mDataByteSize as usize / 4,
                )
            };
            samples.fill(0.0);
            for (frame, sample) in samples.chunks_exact_mut(channels).zip(voice) {
                for speaker in here {
                    if let Some(out) = frame.get_mut(speaker) {
                        *out = *sample;
                    }
                }
            }
        }
    }
}

/// Whether a new tap hears any sound from `source` within half a second, above -120 dB. It does not mute anything.
pub fn is_heard(source: Source) -> Result<bool> {
    let tap = Tap::without_muting(source)?;
    let device = Aggregate::new(default_output()?, &[&tap])?;
    let heard = Arc::new(AtomicBool::new(false));
    let notes = heard.clone();
    let callback = Box::new(move |cycle: Cycle| {
        if cycle.tap(0).iter().any(|sample| sample.abs() > 1e-6) {
            notes.store(true, Relaxed);
        }
    });
    let _listens = Playback::start(vec![tap], device, callback)?;
    let started = Instant::now();
    while !heard.load(Relaxed) && started.elapsed() < Duration::from_millis(500) {
        thread::sleep(Duration::from_millis(10));
    }
    Ok(heard.load(Relaxed))
}

type Callback = Box<dyn FnMut(Cycle) + Send>;

struct Context {
    first_tap: usize,
    speakers: [usize; 2],
    /// Locked by the audio thread, which never waits for it, and once more to end the playback.
    callback: Mutex<Option<Callback>>,
}

/// A running audio callback. Dropping it stops the callback, then frees the device, then the taps.
pub struct Playback {
    id: AudioDeviceIOProcID,
    context: *mut Context,
    device: Aggregate,
    pub taps: Vec<Tap>,
}

// SAFETY: the context is shared with the audio thread through a lock.
unsafe impl Send for Playback {}

impl Playback {
    /// `callback` runs on the audio thread, from the first time a tapped app makes a sound. It must not allocate, lock
    /// or wait.
    pub fn start(taps: Vec<Tap>, device: Aggregate, callback: Callback) -> Result<Self> {
        let context = Box::new(Context {
            first_tap: device.hardware_inputs,
            speakers: device.speakers,
            callback: Mutex::new(Some(callback)),
        });
        // The first lock allocates memory, which the audio thread must not do.
        drop(context.callback.lock());
        let context = Box::into_raw(context);
        let mut this = Self {
            id: None,
            context,
            device,
            taps,
        };
        // SAFETY: `context` stays valid until `drop` has removed the callback.
        unsafe {
            check(
                "registering the audio callback",
                AudioDeviceCreateIOProcID(
                    this.device.id,
                    Some(run_cycle),
                    context.cast(),
                    NonNull::from(&mut this.id),
                ),
            )?;
            this.read_taps_only()?;
            check(
                "starting playback",
                AudioDeviceStart(this.device.id, this.id),
            )?;
        }
        Ok(this)
    }

    /// Pauses the callback until a tapped app makes a sound again. While it runs, macOS does not let the Mac sleep.
    pub fn wait_for_sound(&self) -> Result<()> {
        // SAFETY: the device and the callback exist until `drop`.
        unsafe {
            check("pausing playback", AudioDeviceStop(self.device.id, self.id))?;
            check(
                "resuming playback",
                AudioDeviceStart(self.device.id, self.id),
            )
        }
    }

    /// Switches off the output's own inputs. Reading a headset's microphone would turn its recording light on and
    /// drop Bluetooth headphones to phone-call quality.
    fn read_taps_only(&self) -> Result<()> {
        let streams = self.device.hardware_inputs + self.device.taps;
        if self.device.hardware_inputs == 0 {
            return Ok(());
        }
        // AudioHardwareIOProcStreamUsage: the callback's pointer, a count, then one on/off flag per stream.
        let mut usage = vec![0u64; 1 + (1 + streams).div_ceil(2)];
        // SAFETY: an IOProc id is a nullable function pointer, the size of one u64.
        usage[0] = unsafe { mem::transmute::<AudioDeviceIOProcID, usize>(self.id) } as u64;
        // SAFETY: `usage` has room for 1 + streams u32 values after the first u64.
        let flags = unsafe {
            slice::from_raw_parts_mut(usage.as_mut_ptr().add(1).cast::<u32>(), 1 + streams)
        };
        flags[0] = streams as u32;
        flags[1 + self.device.hardware_inputs..].fill(1);
        let address = address(
            kAudioDevicePropertyIOProcStreamUsage,
            kAudioObjectPropertyScopeInput,
        );
        // SAFETY: `usage` is laid out as documented and is at least `size` bytes.
        check("leaving the microphone off", unsafe {
            let size = 8 + 4 * (1 + streams);
            AudioObjectSetPropertyData(
                self.device.id,
                NonNull::from(&address),
                0,
                ptr::null(),
                size as u32,
                NonNull::from(&mut usage[0]).cast(),
            )
        })
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        // SAFETY: the context is freed only once macOS confirms the callback is gone. If the audio service has lost the
        // device, it never does. Then an empty context stays behind.
        unsafe {
            if self.id.is_some() {
                AudioDeviceStop(self.device.id, self.id);
            }
            let callback = &(*self.context).callback;
            let callback = callback
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            // Ending a network can last a moment when the Mac is short of memory, and until the taps are gone the apps are
            // silent.
            let _ = thread::Builder::new().spawn(move || drop(callback));
            if self.id.is_none() || AudioDeviceDestroyIOProcID(self.device.id, self.id) == 0 {
                drop(Box::from_raw(self.context));
            }
        }
    }
}

unsafe extern "C-unwind" fn run_cycle(
    _device: AudioObjectID,
    _now: NonNull<AudioTimeStamp>,
    input: NonNull<AudioBufferList>,
    captured: NonNull<AudioTimeStamp>,
    output: NonNull<AudioBufferList>,
    plays: NonNull<AudioTimeStamp>,
    context: *mut c_void,
) -> i32 {
    // SAFETY: Core Audio passes valid lists and times for the length of the call, and the context `start` registered.
    unsafe {
        let context = &*context.cast::<Context>();
        let Ok(mut callback) = context.callback.try_lock() else {
            return 0;
        };
        let Some(callback) = callback.as_mut() else {
            return 0;
        };
        let input = slice::from_raw_parts(
            (&raw const (*input.as_ptr()).mBuffers).cast(),
            input.as_ref().mNumberBuffers as usize,
        );
        let output = slice::from_raw_parts_mut(
            (&raw mut (*output.as_ptr()).mBuffers).cast(),
            output.as_ref().mNumberBuffers as usize,
        );
        callback(Cycle {
            taps: input.get(context.first_tap..).unwrap_or(&[]),
            output,
            speakers: context.speakers,
            delay: plays.as_ref().mSampleTime - captured.as_ref().mSampleTime,
        });
    }
    0
}

/// Calls `changed`, on a thread of macOS's choosing, when a property of an audio object changes.
pub struct Watch {
    object: AudioObjectID,
    address: AudioObjectPropertyAddress,
    changed: *mut Changed,
}

type Changed = Box<dyn Fn() + Send + Sync>;

// SAFETY: the closure is Send + Sync, and `drop` leaves it alive for calls that are already on their way.
unsafe impl Send for Watch {}

impl Watch {
    /// Watches which device is the default output.
    pub fn default_output(changed: impl Fn() + Send + Sync + 'static) -> Self {
        Self::new(
            kAudioObjectSystemObject as u32,
            kAudioHardwarePropertyDefaultOutputDevice,
            changed,
        )
    }

    /// Watches which processes use sound.
    pub fn processes(changed: impl Fn() + Send + Sync + 'static) -> Self {
        Self::new(
            kAudioObjectSystemObject as u32,
            kAudioHardwarePropertyProcessObjectList,
            changed,
        )
    }

    pub fn sample_rate(device: AudioObjectID, changed: impl Fn() + Send + Sync + 'static) -> Self {
        Self::new(device, kAudioDevicePropertyNominalSampleRate, changed)
    }

    fn new(
        object: AudioObjectID,
        property: u32,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let this = Self {
            object,
            address: address(property, kAudioObjectPropertyScopeGlobal),
            changed: Box::into_raw(Box::new(Box::new(changed))),
        };
        // SAFETY: `changed` is never freed, so it outlives the listener.
        unsafe {
            AudioObjectAddPropertyListener(
                object,
                NonNull::from(&this.address),
                Some(property_changed),
                this.changed.cast(),
            )
        };
        this
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: the same arguments the listener was added with. The closure stays: a call may already be on its way,
        // and it is a few bytes per change of output.
        unsafe {
            AudioObjectRemovePropertyListener(
                self.object,
                NonNull::from(&self.address),
                Some(property_changed),
                self.changed.cast(),
            )
        };
    }
}

unsafe extern "C-unwind" fn property_changed(
    _object: AudioObjectID,
    _count: u32,
    _addresses: NonNull<AudioObjectPropertyAddress>,
    changed: *mut c_void,
) -> i32 {
    // SAFETY: the pointer `Watch::new` registered, never freed.
    unsafe { (*changed.cast::<Changed>())() };
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_goes_to_the_two_channels_chosen_for_stereo() {
        for (streams, speakers, expected) in [
            (vec![2], [0, 1], vec![0, 1]),
            (vec![8], [0, 1], vec![0, 1]),
            (vec![4], [2, 3], vec![2, 3]),
            (vec![2, 2], [0, 1], vec![0, 1]),
            (vec![2, 2], [2, 3], vec![2, 3]),
            (vec![1], [0, 1], vec![0]),
            (vec![2], [6, 7], vec![0, 1]),
            (vec![2], [0, 0], vec![0, 1]),
            (vec![2], [1, 2], vec![0, 1]),
        ] {
            let mut sound: Vec<Vec<f32>> = streams.iter().map(|n| vec![9.0; n * 3]).collect();
            let mut output: Vec<AudioBuffer> = sound
                .iter_mut()
                .zip(&streams)
                .map(|(samples, channels)| AudioBuffer {
                    mNumberChannels: *channels as u32,
                    mDataByteSize: samples.len() as u32 * 4,
                    mData: samples.as_mut_ptr().cast(),
                })
                .collect();
            let mut cycle = Cycle {
                taps: &[],
                output: &mut output,
                speakers,
                delay: 0.0,
            };
            cycle.play(&[0.1, 0.2, 0.3]);
            let last: Vec<f32> = sound
                .iter()
                .zip(&streams)
                .flat_map(|(samples, channels)| samples[samples.len() - channels..].to_vec())
                .collect();
            let heard: Vec<usize> = (0..last.len()).filter(|at| last[*at] == 0.3).collect();
            assert_eq!(heard, expected, "{streams:?}, {speakers:?}");
            assert!(last.iter().all(|s| *s == 0.3 || *s == 0.0), "{last:?}");
        }
    }
}

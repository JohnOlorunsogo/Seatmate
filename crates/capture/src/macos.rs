use cidre::core_audio::aggregate_device_keys as agg;
use cidre::io::pm;
use cidre::{arc, cat, cf, core_audio as ca, ns, os};

use crate::ring::{BlockReader, BlockWriter, ring};
use crate::{AudioSource, CaptureError};

/// Room for several seconds of audio, so a slow disk flush does not lose any.
const RING_SECONDS: usize = 8;
const RING_BLOCKS: usize = 8192;

unsafe extern "C" {
    fn AudioDeviceDestroyIOProcID(
        device: ca::Device,
        proc_id: Option<ca::DeviceIoProcId>,
    ) -> os::Status;
}

struct Callback {
    writer: BlockWriter,
}

/// A running capture. Dropping it stops the device.
pub struct Capture {
    // Drop order matters: stop the callback, then free its context, then the devices.
    io: Io,
    tap: Option<ca::TapGuard>,
    /// The output device when a system capture began.
    output: Option<ca::Device>,
    reader: BlockReader,
    sample_rate: u32,
}

impl AudioSource for Capture {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Option<u64> {
        self.reader.pop(out).map(ca::host_time_to_nanos)
    }

    fn is_stale(&self) -> bool {
        match &self.tap {
            None => {
                let device = self.io.device.as_ref();
                !device.is_alive().unwrap_or(false)
                    || ca::System::default_input_device().is_ok_and(|now| now != *device)
                    || rate_changed(device.nominal_sample_rate(), self.sample_rate)
            }
            Some(tap) => {
                ca::System::default_output_device().ok() != self.output
                    || rate_changed(tap.asbd().map(|format| format.sample_rate), self.sample_rate)
            }
        }
    }

    fn sound_expected(&self) -> bool {
        // A microphone always picks up a little noise. System audio is only expected while
        // another app has an output stream open.
        self.tap.is_none()
            || ca::System::processes().is_ok_and(|processes| {
                processes.iter().any(|process| process.is_running_output().unwrap_or(false))
            })
    }
}

enum InputDevice {
    Hardware(ca::Device),
    Aggregate(ca::AggregateDevice),
}

impl AsRef<ca::Device> for InputDevice {
    fn as_ref(&self) -> &ca::Device {
        match self {
            Self::Hardware(device) => device,
            Self::Aggregate(device) => device.as_ref(),
        }
    }
}

struct Io {
    started: Option<ca::hardware::StartedDevice<DeviceRef>>,
    proc_id: ca::DeviceIoProcId,
    _callback: Box<Callback>,
    device: InputDevice,
}

/// A copy of a device id that does not own the device.
struct DeviceRef(ca::Device);

impl AsRef<ca::Device> for DeviceRef {
    fn as_ref(&self) -> &ca::Device {
        &self.0
    }
}

impl Io {
    fn start(device: InputDevice, writer: BlockWriter) -> Result<Self, CaptureError> {
        let mut callback = Box::new(Callback { writer });
        let proc_id = device
            .as_ref()
            .create_io_proc_id(on_audio, Some(callback.as_mut()))
            .map_err(failed("creating the audio callback"))?;
        let mut io = Self { started: None, proc_id, _callback: callback, device };
        let target = DeviceRef(*io.device.as_ref());
        io.started =
            Some(ca::device_start(target, Some(proc_id)).map_err(failed("starting the device"))?);
        Ok(io)
    }
}

impl Drop for Io {
    fn drop(&mut self) {
        drop(self.started.take());
        // SAFETY: `proc_id` was created for this device and is destroyed exactly once. After this
        // returns Core Audio no longer calls `on_audio`, so the callback context can be freed.
        unsafe {
            let _ = AudioDeviceDestroyIOProcID(*self.device.as_ref(), Some(self.proc_id));
        }
    }
}

fn failed(step: &'static str) -> impl FnOnce(os::Error) -> CaptureError {
    move |error| CaptureError::CoreAudio { step, status: error.0.get() }
}

/// Runs on Core Audio's real-time thread.
extern "C" fn on_audio(
    _device: ca::Device,
    now: &cat::AudioTimeStamp,
    input: &cat::AudioBufList<1>,
    input_time: &cat::AudioTimeStamp,
    _output: &mut cat::AudioBufList<1>,
    _output_time: &cat::AudioTimeStamp,
    callback: Option<&mut Callback>,
) -> os::Status {
    let Some(callback) = callback else { return os::Status::NO_ERR };
    if input.number_buffers == 0 {
        return os::Status::NO_ERR;
    }
    // Devices with several input streams deliver several buffers. The first is the main input.
    let buffer = &input.buffers[0];
    let data = buffer.data.cast::<f32>();
    if data.is_null() || !data.is_aligned() || buffer.data_bytes_size == 0 {
        return os::Status::NO_ERR;
    }
    // SAFETY: Core Audio guarantees `data` holds `data_bytes_size` bytes for the duration of this
    // call; the format was checked to be 32-bit float before starting.
    let samples = unsafe {
        std::slice::from_raw_parts(data, buffer.data_bytes_size as usize / size_of::<f32>())
    };
    let valid = input_time.flags.0 & cat::AudioTimeStampFlags::HOST_TIME_VALID.0 != 0;
    let host_ticks = if valid { input_time.host_time } else { now.host_time };
    callback.writer.push_interleaved(host_ticks, samples, buffer.number_channels as usize);
    os::Status::NO_ERR
}

fn rate_changed(now: os::Result<f64>, before: u32) -> bool {
    now.is_ok_and(|now| now as u32 != before)
}

/// The clock that audio timestamps use. It stops while the computer sleeps.
pub fn host_now_ns() -> u64 {
    ca::host_time_to_nanos(ca::current_host_time())
}

/// Stops the computer from sleeping on its own while this exists. Closing the lid still works.
pub struct KeepAwake(#[expect(dead_code, reason = "held for its destructor")] pm::Assertion);

impl KeepAwake {
    pub fn new() -> Option<Self> {
        pm::Assertion::with_name(
            cf::str!(c"Seatmate is recording a meeting"),
            pm::assertions::prevent_user_idle_system_sleep(),
            pm::AssertionLevel::ON,
        )
        .ok()
        .map(Self)
    }
}

fn check_format(format: &cat::AudioStreamBasicDesc) -> Result<u32, CaptureError> {
    let is_float = format.format_flags.0 & cat::AudioFormatFlags::IS_FLOAT.0 != 0;
    if format.format != cat::AudioFormat::LINEAR_PCM || !is_float || format.bits_per_channel != 32 {
        return Err(CaptureError::Format(format!("{format:?}")));
    }
    if !(8_000.0..=384_000.0).contains(&format.sample_rate) {
        return Err(CaptureError::Format(format!("sample rate {}", format.sample_rate)));
    }
    Ok(format.sample_rate as u32)
}

/// Records the default microphone. Blocks while macOS is asking the user for permission.
pub fn start_mic() -> Result<Capture, CaptureError> {
    let device = ca::System::default_input_device().map_err(failed("finding the microphone"))?;
    if device.is_unknown() {
        return Err(CaptureError::NoInputDevice);
    }
    let format = device.input_asbd().map_err(failed("reading the microphone format"))?;
    let sample_rate = check_format(&format)?;
    let (writer, reader) = ring(sample_rate as usize * RING_SECONDS, RING_BLOCKS);
    let io = Io::start(InputDevice::Hardware(device), writer)?;
    Ok(Capture { io, tap: None, output: None, reader, sample_rate })
}

/// Records everything other apps play, whichever output device they use. Blocks while macOS is
/// asking the user for permission.
pub fn start_system() -> Result<Capture, CaptureError> {
    let mut description = ca::TapDesc::with_mono_global_tap_excluding_processes(&ns::Array::new());
    description.set_private(true);
    let output = ca::System::default_output_device().ok();
    let tap = description.create_process_tap().map_err(failed("creating the system audio tap"))?;
    let format = tap.asbd().map_err(failed("reading the system audio format"))?;
    let sample_rate = check_format(&format)?;

    let tap_uid = tap.uid().map_err(failed("reading the tap id"))?;
    let aggregate = ca::AggregateDevice::with_desc(&aggregate_description(&tap_uid))
        .map_err(failed("creating the system audio device"))?;

    let (writer, reader) = ring(sample_rate as usize * RING_SECONDS, RING_BLOCKS);
    let io = Io::start(InputDevice::Aggregate(aggregate), writer)?;
    Ok(Capture { io, tap: Some(tap), output, reader, sample_rate })
}

fn aggregate_description(tap_uid: &cf::String) -> arc::R<cf::DictionaryOf<cf::String, cf::Type>> {
    let sub_tap =
        cf::DictionaryOf::with_keys_values(&[ca::sub_device_keys::uid()], &[tap_uid.as_type_ref()]);
    cf::DictionaryOf::with_keys_values(
        &[agg::is_private(), agg::tap_auto_start(), agg::name(), agg::uid(), agg::tap_list()],
        &[
            cf::Boolean::value_true().as_type_ref(),
            cf::Boolean::value_false(),
            cf::str!(c"Seatmate system audio"),
            &cf::Uuid::new().to_cf_string(),
            &cf::ArrayOf::from_slice(&[sub_tap.as_ref()]),
        ],
    )
}

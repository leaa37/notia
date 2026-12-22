use crate::dto::speech::SpeechAudioInputStatusDto;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const SPEECH_SAMPLE_RATE: u32 = notia_backend_core::audio_resample::RECOGNIZER_SAMPLE_RATE;
// The recognizer decodes on the worker thread and falls behind real-time
// capture while a decode is in progress: Whisper on a tablet CPU takes about
// 10 s per decode. A two-second queue silently discarded speech, which
// surfaced as clipped words; 60 s (3.8 MB) absorb several slow decodes.
const MAX_BUFFERED_SECONDS: usize = 60;
const MAX_BUFFERED_SAMPLES: usize = SPEECH_SAMPLE_RATE as usize * MAX_BUFFERED_SECONDS;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PcmBufferStats {
    pub buffered_samples: usize,
    pub dropped_samples: u64,
}

#[derive(Debug)]
pub struct BoundedPcmBuffer {
    samples: VecDeque<f32>,
    capacity: usize,
    dropped_samples: u64,
}

impl BoundedPcmBuffer {
    pub fn with_capacity(capacity: usize) -> Result<Self, String> {
        if capacity == 0 || capacity > MAX_BUFFERED_SAMPLES {
            return Err("La capacidad del buffer PCM no es valida.".to_string());
        }
        Ok(Self {
            samples: VecDeque::with_capacity(capacity),
            capacity,
            dropped_samples: 0,
        })
    }

    pub fn push(&mut self, samples: impl IntoIterator<Item = f32>) {
        for sample in samples {
            if self.samples.len() == self.capacity {
                self.samples.pop_front();
                self.dropped_samples = self.dropped_samples.saturating_add(1);
            }
            self.samples.push_back(sample.clamp(-1.0, 1.0));
        }
    }

    pub fn drain(&mut self, max_samples: usize) -> Vec<f32> {
        let count = max_samples.min(self.samples.len());
        self.samples.drain(..count).collect()
    }

    pub fn stats(&self) -> PcmBufferStats {
        PcmBufferStats {
            buffered_samples: self.samples.len(),
            dropped_samples: self.dropped_samples,
        }
    }
}

pub type SharedPcmBuffer = Arc<Mutex<BoundedPcmBuffer>>;

pub fn create_shared_pcm_buffer() -> SharedPcmBuffer {
    Arc::new(Mutex::new(
        BoundedPcmBuffer::with_capacity(MAX_BUFFERED_SAMPLES)
            .expect("the fixed speech PCM capacity is valid"),
    ))
}

/// Whether this platform captures what the computer plays: WASAPI loopback
/// on Windows, the default output's monitor (PipeWire or PulseAudio) on Linux.
pub const SYSTEM_AUDIO_SUPPORTED: bool = cfg!(any(target_os = "windows", target_os = "linux"));

/// Sources a capture opens. The computer audio exists only on the desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureSources {
    pub microphone: bool,
    pub system: bool,
}

impl CaptureSources {
    /// What this platform can open of what was asked.
    pub fn resolve(microphone: bool, system: bool) -> Result<Self, String> {
        let system = system && SYSTEM_AUDIO_SUPPORTED;
        if !microphone && !system {
            return Err(if SYSTEM_AUDIO_SUPPORTED {
                "Elegí al menos una fuente de audio.".to_string()
            } else {
                "El audio de la computadora solo se puede capturar en Windows y Linux; activá el micrófono.".to_string()
            });
        }
        Ok(Self { microphone, system })
    }
}

/// Loudness of each source since it was last read and the samples the
/// capture delivered, which is the position of the recording.
#[cfg_attr(not(any(target_os = "windows", target_os = "android", target_os = "linux")), allow(dead_code))]
#[derive(Debug, Default)]
pub struct CaptureMeter {
    microphone_peak: AtomicU32,
    system_peak: AtomicU32,
    delivered_samples: AtomicU64,
}

#[cfg_attr(not(any(target_os = "windows", target_os = "android", target_os = "linux")), allow(dead_code))]
pub type SharedCaptureMeter = Arc<CaptureMeter>;

#[cfg_attr(not(any(target_os = "windows", target_os = "android", target_os = "linux")), allow(dead_code))]
impl CaptureMeter {
    fn record(slot: &AtomicU32, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        let rms = (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt();
        if rms.is_finite() {
            // Non-negative floats keep their order as bits.
            slot.fetch_max(rms.to_bits(), Ordering::AcqRel);
        }
    }

    #[cfg_attr(all(target_os = "linux", not(feature = "microphone")), allow(dead_code))]
    pub fn record_microphone(&self, samples: &[f32]) {
        Self::record(&self.microphone_peak, samples);
    }

    #[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
    pub fn record_system(&self, samples: &[f32]) {
        Self::record(&self.system_peak, samples);
    }

    pub fn add_delivered(&self, samples: usize) {
        self.delivered_samples.fetch_add(samples as u64, Ordering::AcqRel);
    }

    pub fn position_ms(&self) -> u64 {
        crate::services::speech_worker::samples_to_ms(self.delivered_samples.load(Ordering::Acquire))
    }

    /// Levels from 0 to 1 on a -60..0 dB scale since the previous read.
    pub fn take_levels(&self) -> (f32, f32) {
        let take = |slot: &AtomicU32| perceived_level(f32::from_bits(slot.swap(0, Ordering::AcqRel)));
        (take(&self.microphone_peak), take(&self.system_peak))
    }
}

#[cfg_attr(not(any(target_os = "windows", target_os = "android", target_os = "linux")), allow(dead_code))]
fn perceived_level(rms: f32) -> f32 {
    if rms <= 1e-6 || !rms.is_finite() {
        return 0.0;
    }
    ((20.0 * rms.log10() + 60.0) / 60.0).clamp(0.0, 1.0)
}

#[cfg(any(target_os = "windows", target_os = "android", target_os = "linux"))]
mod native {
    use super::microphone::Microphone;
    use super::{CaptureSources, SharedCaptureMeter, SharedPcmBuffer};
    use crate::services::audio_devices::CaptureDevices;
    #[cfg(target_os = "windows")]
    use notia_backend_core::audio_resample::StreamResampler;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    use std::thread::JoinHandle;

    const MIX_CHUNK_SAMPLES: usize = 160;
    const MIX_MAX_SOURCE_SKEW_SAMPLES: usize = 3_200;

    /// Mixes the open sources into the recognizer queue. Without a target
    /// (an audio check) it only measures.
    pub(super) struct MeetingMixer {
        microphone: VecDeque<f32>,
        system: VecDeque<f32>,
        target: Option<SharedPcmBuffer>,
        /// Read only by the computer audio, which exists on the desktop.
        #[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
        microphone_active: bool,
        system_active: bool,
        meter: Option<SharedCaptureMeter>,
    }

    impl MeetingMixer {
        fn new(target: Option<SharedPcmBuffer>, sources: CaptureSources, meter: Option<SharedCaptureMeter>) -> Self {
            Self {
                microphone: VecDeque::new(),
                system: VecDeque::new(),
                target,
                microphone_active: sources.microphone,
                system_active: sources.system,
                meter,
            }
        }

        #[cfg_attr(all(target_os = "linux", not(feature = "microphone")), allow(dead_code))]
        pub(super) fn push_microphone(&mut self, samples: Vec<f32>) {
            if let Some(meter) = &self.meter {
                meter.record_microphone(&samples);
            }
            if !self.system_active {
                self.deliver(samples);
                return;
            }
            self.microphone.extend(samples);
            self.flush_mix();
        }

        #[cfg(any(target_os = "windows", target_os = "linux"))]
        fn push_system(&mut self, samples: Vec<f32>) {
            if let Some(meter) = &self.meter {
                meter.record_system(&samples);
            }
            if !self.microphone_active {
                self.deliver(samples);
                return;
            }
            self.system.extend(samples);
            self.flush_mix();
        }

        fn deliver(&mut self, samples: Vec<f32>) {
            if let Some(meter) = &self.meter {
                meter.add_delivered(samples.len());
            }
            if let Some(target) = &self.target {
                if let Ok(mut target) = target.lock() {
                    target.push(samples);
                }
            }
        }

        fn flush_mix(&mut self) {
            while (self.microphone.len() >= MIX_CHUNK_SAMPLES
                && self.system.len() >= MIX_CHUNK_SAMPLES)
                || self.microphone.len() >= MIX_MAX_SOURCE_SKEW_SAMPLES
                || self.system.len() >= MIX_MAX_SOURCE_SKEW_SAMPLES
            {
                let mixed = (0..MIX_CHUNK_SAMPLES)
                    .map(|_| {
                        let microphone = self.microphone.pop_front().unwrap_or_default();
                        let system = self.system.pop_front().unwrap_or_default();
                        (microphone * 0.72 + system * 0.72).clamp(-1.0, 1.0)
                    })
                    .collect::<Vec<_>>();
                self.deliver(mixed);
            }
        }
    }

    pub struct PlatformAudioCapture {
        microphone: Option<Microphone>,
        paused: Arc<AtomicBool>,
        #[cfg(target_os = "windows")]
        _loopback: Option<WindowsLoopbackCapture>,
        #[cfg(target_os = "linux")]
        _loopback: Option<LinuxMonitorCapture>,
    }

    impl PlatformAudioCapture {
        /// Opens `sources` on `devices` (the defaults where it names none)
        /// and feeds `target` with their mix. Without a target the capture
        /// only feeds `meter` (an audio check).
        pub fn start(
            target: Option<SharedPcmBuffer>,
            sources: CaptureSources,
            meter: Option<SharedCaptureMeter>,
            devices: &CaptureDevices,
        ) -> Result<Self, String> {
            let paused = Arc::new(AtomicBool::new(false));
            let mixer = Arc::new(Mutex::new(MeetingMixer::new(target, sources, meter)));
            let microphone = if sources.microphone {
                Some(Microphone::open(devices.microphone.as_deref(), &paused, &mixer)?)
            } else {
                None
            };
            #[cfg(target_os = "windows")]
            // Con el micrófono activo, la captura de la salida es opcional: si
            // WASAPI no puede abrir el endpoint (por ejemplo, no hay una salida
            // activa), el micrófono sigue funcionando. Sin micrófono es la
            // única fuente y su error se informa.
            let loopback = if sources.system {
                match WindowsLoopbackCapture::start(Arc::clone(&mixer), Arc::clone(&paused), devices.output.clone()) {
                    Ok(capture) => Some(capture),
                    Err(error) if sources.microphone => {
                        log::warn!("[notia:speech_audio] captura de salida no disponible: {error}");
                        if let Ok(mut mixer) = mixer.lock() {
                            mixer.system_active = false;
                        }
                        None
                    }
                    Err(error) => return Err(error),
                }
            } else {
                None
            };
            // Igual que en Windows: con el micrófono activo, la salida es
            // opcional; sin micrófono es la única fuente y su error se informa.
            #[cfg(target_os = "linux")]
            let loopback = if sources.system {
                match LinuxMonitorCapture::start(Arc::clone(&mixer), Arc::clone(&paused)) {
                    Ok(capture) => Some(capture),
                    Err(error) if sources.microphone => {
                        log::warn!("[notia:speech_audio] captura de salida no disponible: {error}");
                        if let Ok(mut mixer) = mixer.lock() {
                            mixer.system_active = false;
                        }
                        None
                    }
                    Err(error) => return Err(error),
                }
            } else {
                None
            };
            if let Some(microphone) = &microphone {
                microphone
                    .play()
                    .map_err(|error| format!("No se pudo iniciar el microfono: {error}"))?;
            }
            Ok(Self {
                microphone,
                paused,
                #[cfg(any(target_os = "windows", target_os = "linux"))]
                _loopback: loopback,
            })
        }

        pub fn pause(&self) -> Result<(), String> {
            self.paused.store(true, Ordering::Release);
            match &self.microphone {
                Some(microphone) => microphone
                    .pause()
                    .map_err(|error| format!("No se pudo pausar el microfono: {error}")),
                None => Ok(()),
            }
        }

        pub fn resume(&self) -> Result<(), String> {
            if let Some(microphone) = &self.microphone {
                microphone
                    .play()
                    .map_err(|error| format!("No se pudo reanudar el microfono: {error}"))?;
            }
            self.paused.store(false, Ordering::Release);
            Ok(())
        }
    }

    #[cfg(target_os = "windows")]
    struct WindowsLoopbackCapture {
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    #[cfg(target_os = "windows")]
    impl WindowsLoopbackCapture {
        /// Captures what the output named `output` plays (the default
        /// output when it names none or that output is gone).
        fn start(mixer: Arc<Mutex<MeetingMixer>>, paused: Arc<AtomicBool>, output: Option<String>) -> Result<Self, String> {
            let stop = Arc::new(AtomicBool::new(false));
            let thread_stop = Arc::clone(&stop);
            let (ready_sender, ready_receiver) = std::sync::mpsc::sync_channel(1);
            let error_sender = ready_sender.clone();
            let thread = std::thread::Builder::new()
                .name("notia-wasapi-loopback".to_string())
                .spawn(move || {
                    if let Err(error) =
                        run_wasapi_loopback(mixer, paused, thread_stop, ready_sender, output.as_deref())
                    {
                        let _ = error_sender.try_send(Err(error.clone()));
                        log::error!("[notia:speech_audio] WASAPI loopback error: {error}");
                    }
                })
                .map_err(|error| {
                    format!("No se pudo iniciar la captura del audio del sistema: {error}")
                })?;
            match ready_receiver.recv_timeout(std::time::Duration::from_secs(3)) {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    stop.store(true, Ordering::Release);
                    let _ = thread.join();
                    return Err(error);
                }
                Err(_) => {
                    stop.store(true, Ordering::Release);
                    let _ = thread.join();
                    return Err(
                        "WASAPI no respondió al iniciar la captura de la computadora.".to_string(),
                    );
                }
            }
            Ok(Self {
                stop,
                thread: Some(thread),
            })
        }
    }

    #[cfg(target_os = "windows")]
    impl Drop for WindowsLoopbackCapture {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn run_wasapi_loopback(
        mixer: Arc<Mutex<MeetingMixer>>,
        paused: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
        ready: std::sync::mpsc::SyncSender<Result<(), String>>,
        output: Option<&str>,
    ) -> Result<(), String> {
        use std::slice;
        use std::time::Duration;
        use windows::Win32::Media::Audio::{
            eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
            MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX,
            WAVEFORMATEXTENSIBLE, WAVE_FORMAT_PCM,
        };
        use windows::Win32::Media::Multimedia::{
            KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT,
        };
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
            COINIT_MULTITHREADED,
        };

        // SAFETY: COM is initialized and uninitialized on this dedicated thread. WASAPI owns the
        // mix-format allocation and capture buffers; each allocation/buffer is released exactly
        // once before its client is stopped, and sample slices never outlive ReleaseBuffer.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(|error| format!("No se pudo inicializar WASAPI: {error}"))?;
            let result = (|| -> Result<(), String> {
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|error| {
                        format!("No se pudo consultar la salida de audio: {error}")
                    })?;
                let chosen = output.and_then(|name| render_endpoint_named(&enumerator, name));
                let device = match chosen {
                    Some(device) => device,
                    None => enumerator.GetDefaultAudioEndpoint(eRender, eConsole).map_err(|error| {
                        format!("No hay una salida de audio predeterminada: {error}")
                    })?,
                };
                let client: IAudioClient = device
                    .Activate(CLSCTX_ALL, None)
                    .map_err(|error| format!("No se pudo abrir la salida de audio: {error}"))?;
                let format_ptr = client.GetMixFormat().map_err(|error| {
                    format!("No se pudo consultar el formato de salida: {error}")
                })?;
                let format: WAVEFORMATEX = *format_ptr;
                let format_tag = format.wFormatTag;
                let bits_per_sample = format.wBitsPerSample;
                let extensible = (format_tag == 0xfffe && format.cbSize >= 22)
                    .then(|| *(format_ptr.cast::<WAVEFORMATEXTENSIBLE>()));
                let extensible_subformat = extensible.map(|extensible| extensible.SubFormat);
                // Which speaker each channel feeds: a 7.1 headset carries the
                // call in its front pair only.
                let channel_mask = extensible.map(|extensible| extensible.dwChannelMask).filter(|mask| *mask != 0);
                let is_float = format_tag == WAVE_FORMAT_IEEE_FLOAT as u16
                    || extensible_subformat == Some(KSDATAFORMAT_SUBTYPE_IEEE_FLOAT);
                let is_pcm = format_tag == WAVE_FORMAT_PCM as u16
                    || extensible_subformat
                        == Some(windows::core::GUID::from_u128(
                            0x00000001_0000_0010_8000_00aa00389b71,
                        ));
                if !is_float && !is_pcm {
                    CoTaskMemFree(Some(format_ptr.cast()));
                    return Err(format!("Formato WASAPI no soportado: {format_tag}."));
                }
                client
                    .Initialize(
                        AUDCLNT_SHAREMODE_SHARED,
                        AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                        1_000_000,
                        0,
                        format_ptr,
                        None,
                    )
                    .map_err(|error| format!("No se pudo activar WASAPI loopback: {error}"))?;
                CoTaskMemFree(Some(format_ptr.cast()));
                let capture: IAudioCaptureClient = client
                    .GetService()
                    .map_err(|error| format!("No se pudo crear el lector WASAPI: {error}"))?;
                client
                    .Start()
                    .map_err(|error| format!("No se pudo iniciar WASAPI loopback: {error}"))?;
                let _ = ready.send(Ok(()));
                let mut resampler = StreamResampler::with_channel_mask(format.nChannels, channel_mask, format.nSamplesPerSec);
                while !stop.load(Ordering::Acquire) {
                    let mut packet_size = capture
                        .GetNextPacketSize()
                        .map_err(|error| format!("No se pudo leer WASAPI: {error}"))?;
                    while packet_size > 0 {
                        let mut data = std::ptr::null_mut();
                        let mut frames = 0;
                        let mut flags = 0;
                        capture
                            .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                            .map_err(|error| format!("No se pudo obtener audio WASAPI: {error}"))?;
                        if !paused.load(Ordering::Acquire) {
                            let sample_count = frames as usize * format.nChannels as usize;
                            let normalized = if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                                vec![0.0; sample_count]
                            } else if is_float {
                                slice::from_raw_parts(data.cast::<f32>(), sample_count).to_vec()
                            } else if bits_per_sample == 16 {
                                slice::from_raw_parts(data.cast::<i16>(), sample_count)
                                    .iter()
                                    .map(|value| *value as f32 / i16::MAX as f32)
                                    .collect()
                            } else if bits_per_sample == 24 {
                                slice::from_raw_parts(data, sample_count * 3)
                                    .chunks_exact(3)
                                    .map(|bytes| {
                                        let signed = i32::from_le_bytes([
                                            bytes[0],
                                            bytes[1],
                                            bytes[2],
                                            if bytes[2] & 0x80 == 0 { 0 } else { 0xff },
                                        ]);
                                        signed as f32 / 8_388_607.0
                                    })
                                    .collect()
                            } else if bits_per_sample == 32 {
                                slice::from_raw_parts(data.cast::<i32>(), sample_count)
                                    .iter()
                                    .map(|value| *value as f32 / i32::MAX as f32)
                                    .collect()
                            } else {
                                capture.ReleaseBuffer(frames).ok();
                                return Err(format!(
                                    "PCM WASAPI de {bits_per_sample} bits no soportado."
                                ));
                            };
                            let samples = resampler.process(&normalized);
                            if let Ok(mut target) = mixer.lock() {
                                target.push_system(samples);
                            }
                        }
                        capture.ReleaseBuffer(frames).map_err(|error| {
                            format!("No se pudo liberar el buffer WASAPI: {error}")
                        })?;
                        packet_size = capture.GetNextPacketSize().map_err(|error| {
                            format!("No se pudo continuar la captura WASAPI: {error}")
                        })?;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                client.Stop().ok();
                Ok(())
            })();
            CoUninitialize();
            result
        }
    }

    /// What the default output plays, read from its monitor source through
    /// `parec` (PulseAudio, or PipeWire with pipewire-pulse), which already
    /// delivers 16 kHz mono float samples: no resampling on this side.
    #[cfg(target_os = "linux")]
    struct LinuxMonitorCapture {
        child: std::process::Child,
        thread: Option<JoinHandle<()>>,
    }

    #[cfg(target_os = "linux")]
    impl LinuxMonitorCapture {
        /// Time `parec` has to fail (no server, no monitor) before the capture counts as open.
        const STARTUP_GRACE: std::time::Duration = std::time::Duration::from_millis(300);

        fn start(mixer: Arc<Mutex<MeetingMixer>>, paused: Arc<AtomicBool>) -> Result<Self, String> {
            use std::io::Read;
            use std::process::{Command, Stdio};
            let mut child = Command::new("parec")
                .args([
                    "--device=@DEFAULT_MONITOR@",
                    "--format=float32le",
                    &format!("--rate={}", super::SPEECH_SAMPLE_RATE),
                    "--channels=1",
                    "--raw",
                    "--latency-msec=50",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|error| match error.kind() {
                    std::io::ErrorKind::NotFound => {
                        "Para capturar el audio de la computadora hace falta parec (paquete libpulse o pulseaudio-utils).".to_string()
                    }
                    _ => format!("No se pudo iniciar la captura del audio del sistema: {error}"),
                })?;
            let mut stdout = child
                .stdout
                .take()
                .ok_or_else(|| "parec no entregó su salida de audio.".to_string())?;
            std::thread::sleep(Self::STARTUP_GRACE);
            if let Ok(Some(status)) = child.try_wait() {
                return Err(format!(
                    "No se pudo abrir el monitor de la salida de audio (parec terminó con {status})."
                ));
            }
            let thread = std::thread::Builder::new()
                .name("notia-pulse-monitor".to_string())
                .spawn(move || {
                    let mut buffer = [0u8; 4 * 1_600];
                    let mut pending = 0usize;
                    loop {
                        let read = match stdout.read(&mut buffer[pending..]) {
                            Ok(0) => break,
                            Ok(read) => read,
                            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                            Err(error) => {
                                log::error!("[notia:speech_audio] lectura del monitor de salida: {error}");
                                break;
                            }
                        };
                        let available = pending + read;
                        let whole = available - available % 4;
                        if !paused.load(Ordering::Acquire) {
                            let samples: Vec<f32> = buffer[..whole]
                                .chunks_exact(4)
                                .map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                                .collect();
                            if let Ok(mut target) = mixer.lock() {
                                target.push_system(samples);
                            }
                        }
                        buffer.copy_within(whole..available, 0);
                        pending = available - whole;
                    }
                })
                .map_err(|error| format!("No se pudo iniciar la captura del audio del sistema: {error}"))?;
            Ok(Self { child, thread: Some(thread) })
        }
    }

    #[cfg(target_os = "linux")]
    impl Drop for LinuxMonitorCapture {
        fn drop(&mut self) {
            // Killing parec closes its output, which ends the reading thread.
            let _ = self.child.kill();
            let _ = self.child.wait();
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// The active output whose name Windows shows as `name`.
    #[cfg(target_os = "windows")]
    fn render_endpoint_named(
        enumerator: &windows::Win32::Media::Audio::IMMDeviceEnumerator,
        name: &str,
    ) -> Option<windows::Win32::Media::Audio::IMMDevice> {
        use windows::Win32::Foundation::PROPERTYKEY;
        use windows::Win32::Media::Audio::{eRender, DEVICE_STATE_ACTIVE};
        use windows::Win32::System::Com::STGM_READ;
        // PKEY_Device_FriendlyName.
        const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
            fmtid: windows::core::GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
            pid: 14,
        };
        // SAFETY: the collection, the devices and their property stores are
        // COM objects owned by this thread; the value is a PROPVARIANT that
        // clears itself when dropped.
        unsafe {
            let devices = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).ok()?;
            for index in 0..devices.GetCount().ok()? {
                let Ok(device) = devices.Item(index) else { continue };
                let Ok(store) = device.OpenPropertyStore(STGM_READ) else { continue };
                let Ok(value) = store.GetValue(&FRIENDLY_NAME) else { continue };
                if value.to_string() == name {
                    return Some(device);
                }
            }
            None
        }
    }
}

/// The microphone of this computer. On Linux it goes through ALSA, a system
/// library the headless server neither needs nor has: only the window
/// enables the `microphone` feature.
#[cfg(any(target_os = "windows", target_os = "android", all(target_os = "linux", feature = "microphone")))]
mod microphone {
    use super::native::MeetingMixer;
    use super::SpeechAudioInputStatusDto;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{PauseStreamError, PlayStreamError, SampleFormat, Stream, StreamConfig, SupportedStreamConfig};
    use notia_backend_core::audio_resample::StreamResampler;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    pub struct Microphone(Stream);

    impl Microphone {
        /// Opens the microphone called `name`, or the default one, and feeds
        /// `mixer` with it.
        pub fn open(name: Option<&str>, paused: &Arc<AtomicBool>, mixer: &Arc<Mutex<MeetingMixer>>) -> Result<Self, String> {
            let host = cpal::default_host();
            let chosen = name.and_then(|name| {
                host.input_devices()
                    .ok()?
                    .find(|device| device.name().is_ok_and(|device_name| device_name == name))
            });
            let device = chosen
                .or_else(|| host.default_input_device())
                .ok_or_else(|| "El sistema no informa un microfono predeterminado.".to_string())?;
            let supported_config = device
                .default_input_config()
                .map_err(|error| format!("No se pudo consultar el formato del microfono: {error}"))?;
            let stream_config: StreamConfig = supported_config.clone().into();
            build_stream(&device, &supported_config, &stream_config, paused, mixer).map(Self)
        }

        pub fn play(&self) -> Result<(), PlayStreamError> {
            self.0.play()
        }

        pub fn pause(&self) -> Result<(), PauseStreamError> {
            self.0.pause()
        }
    }

    fn build_stream(
        device: &cpal::Device,
        supported_config: &SupportedStreamConfig,
        config: &StreamConfig,
        paused: &Arc<AtomicBool>,
        buffer: &Arc<Mutex<MeetingMixer>>,
    ) -> Result<Stream, String> {
        let channels = config.channels;
        let sample_rate = config.sample_rate.0;
        let error_callback =
            |error| log::error!("[notia:speech_audio] input stream error: {error}");
        macro_rules! build_input_stream {
            ($sample_type:ty, $convert:expr) => {{
                let paused = Arc::clone(paused);
                let mixer = Arc::clone(buffer);
                let mut resampler = StreamResampler::new(channels, sample_rate);
                device.build_input_stream(
                    config,
                    move |data: &[$sample_type], _| {
                        if paused.load(Ordering::Acquire) {
                            return;
                        }
                        let normalized: Vec<f32> = data.iter().copied().map($convert).collect();
                        let samples = resampler.process(&normalized);
                        if let Ok(mut target) = mixer.lock() {
                            target.push_microphone(samples);
                        }
                    },
                    error_callback,
                    None,
                )
            }};
        }

        let result = match supported_config.sample_format() {
            SampleFormat::F32 => build_input_stream!(f32, |value: f32| value),
            SampleFormat::I16 => {
                build_input_stream!(i16, |value: i16| value as f32 / i16::MAX as f32)
            }
            SampleFormat::U16 => {
                build_input_stream!(u16, |value: u16| (value as f32 / u16::MAX as f32) * 2.0
                    - 1.0)
            }
            format => return Err(format!("Formato de microfono no soportado: {format:?}.")),
        };
        result.map_err(|error| format!("No se pudo abrir el microfono: {error}"))
    }

    pub fn probe() -> SpeechAudioInputStatusDto {
        let host = cpal::default_host();
        let Some(device) = host.default_input_device() else {
            return unavailable("El sistema no informa un microfono predeterminado.");
        };
        let device_label = device.name().ok().filter(|value| !value.trim().is_empty());
        match device.default_input_config() {
            Ok(config) => SpeechAudioInputStatusDto {
                supported: true,
                available: true,
                device_label,
                sample_rate: Some(config.sample_rate().0),
                channels: Some(config.channels()),
                error_message: None,
            },
            Err(error) => unavailable(&format!("No se pudo consultar el microfono: {error}")),
        }
    }

    fn unavailable(message: &str) -> SpeechAudioInputStatusDto {
        SpeechAudioInputStatusDto {
            supported: true,
            available: false,
            device_label: None,
            sample_rate: None,
            channels: None,
            error_message: Some(message.to_string()),
        }
    }
}

/// The headless server for Linux: there is no microphone to open.
#[cfg(all(target_os = "linux", not(feature = "microphone")))]
mod microphone {
    use super::native::MeetingMixer;
    use super::SpeechAudioInputStatusDto;
    use std::convert::Infallible;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};

    const WITHOUT_MICROPHONE: &str = "Este servidor de Notia no captura el microfono de la computadora.";

    /// Never built: `open` always answers an error.
    pub enum Microphone {}

    impl Microphone {
        pub fn open(_name: Option<&str>, _paused: &Arc<AtomicBool>, _mixer: &Arc<Mutex<MeetingMixer>>) -> Result<Self, String> {
            Err(WITHOUT_MICROPHONE.to_string())
        }

        pub fn play(&self) -> Result<(), Infallible> {
            match *self {}
        }

        pub fn pause(&self) -> Result<(), Infallible> {
            match *self {}
        }
    }

    pub fn probe() -> SpeechAudioInputStatusDto {
        SpeechAudioInputStatusDto {
            supported: false,
            available: false,
            device_label: None,
            sample_rate: None,
            channels: None,
            error_message: Some(WITHOUT_MICROPHONE.to_string()),
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "android", target_os = "linux"))]
pub use microphone::probe as probe_audio_input;
#[cfg(any(target_os = "windows", target_os = "android", target_os = "linux"))]
pub use native::PlatformAudioCapture;

#[cfg(not(any(target_os = "windows", target_os = "android", target_os = "linux")))]
pub fn probe_audio_input() -> SpeechAudioInputStatusDto {
    SpeechAudioInputStatusDto {
        supported: false,
        available: false,
        device_label: None,
        sample_rate: None,
        channels: None,
        error_message: Some(
            "La captura nativa de voz todavia no esta integrada en esta plataforma.".to_string(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{perceived_level, BoundedPcmBuffer, CaptureMeter, CaptureSources};

    #[test]
    fn the_meter_keeps_the_loudest_chunk_until_read_and_counts_delivered_audio() {
        let meter = CaptureMeter::default();
        meter.record_microphone(&[0.01; 160]);
        meter.record_microphone(&[0.5; 160]);
        meter.record_system(&[]);
        meter.add_delivered(16_000);
        let (microphone, system) = meter.take_levels();
        assert!((microphone - perceived_level(0.5)).abs() < 1e-6);
        assert_eq!(system, 0.0);
        assert_eq!(meter.take_levels(), (0.0, 0.0));
        assert_eq!(meter.position_ms(), 1_000);
        assert_eq!(perceived_level(1.0), 1.0);
        assert_eq!(perceived_level(0.0005), 0.0);
    }

    #[test]
    fn capture_sources_need_one_source_and_the_computer_only_on_the_desktop() {
        assert!(CaptureSources::resolve(false, false).is_err());
        let both = CaptureSources::resolve(true, true).expect("microphone");
        assert!(both.microphone);
        assert_eq!(both.system, super::SYSTEM_AUDIO_SUPPORTED);
        assert_eq!(CaptureSources::resolve(false, true).is_ok(), super::SYSTEM_AUDIO_SUPPORTED);
    }

    /// The build of a Linux server: it has no ALSA, so asking for the
    /// microphone is an error to show, not a capture that stays silent.
    #[cfg(all(target_os = "linux", not(feature = "microphone")))]
    #[test]
    fn a_server_without_microphone_says_so_instead_of_recording() {
        let status = super::probe_audio_input();
        assert!(!status.supported && !status.available);
        let error = super::PlatformAudioCapture::start(
            None,
            CaptureSources { microphone: true, system: false },
            None,
            &Default::default(),
        )
        .err()
        .expect("there is no microphone to open");
        assert_eq!(Some(error), status.error_message);
    }

    #[test]
    fn bounded_buffer_drops_oldest_samples() {
        let mut buffer = BoundedPcmBuffer::with_capacity(3).expect("valid buffer");
        buffer.push([0.0, 0.5, 1.0, -0.5]);
        assert_eq!(buffer.stats().dropped_samples, 1);
        assert_eq!(buffer.drain(10), vec![0.5, 1.0, -0.5]);
    }

    #[test]
    fn rejects_invalid_buffer_capacity() {
        assert!(BoundedPcmBuffer::with_capacity(0).is_err());
    }
}

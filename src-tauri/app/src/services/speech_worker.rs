use crate::services::speech_audio::{SharedPcmBuffer, SPEECH_SAMPLE_RATE};
use std::fs::{self, File};
use std::io::BufWriter;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const PCM_CHUNK_SAMPLES: usize = SPEECH_SAMPLE_RATE as usize / 5;
const CONTROL_POLL_INTERVAL: Duration = Duration::from_millis(20);
// Queued audio beyond which the recognizer skips previews to catch up.
const BACKLOG_SAMPLES: usize = SPEECH_SAMPLE_RATE as usize;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(60);
#[cfg(test)]
const DEFAULT_MAX_DURATION_SECONDS: u32 = 15 * 60;

#[derive(Debug, PartialEq, Eq)]
pub struct RecordedAudio {
    path: std::path::PathBuf,
    sample_count: usize,
    /// The temporary recording goes away with it; a file of the library
    /// (`open_kept`) stays.
    owned: bool,
}

impl RecordedAudio {
    /// A recording kept as a WAV file (16 kHz mono, 16 bit) that is not
    /// removed when this is dropped: a meeting audio of the library.
    pub fn open_kept(path: &std::path::Path) -> Result<Self, String> {
        let reader = hound::WavReader::open(path).map_err(|error| format!("No se pudo leer el audio de la reunión: {error}"))?;
        let spec = reader.spec();
        if spec.channels != 1 || spec.sample_rate != SPEECH_SAMPLE_RATE || spec.bits_per_sample != 16 {
            return Err("El audio de la reunión no tiene el formato de una grabación de Notia.".to_string());
        }
        Ok(Self { path: path.to_path_buf(), sample_count: reader.len() as usize, owned: false })
    }

    /// The WAV file of the recording.
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn sample_count(&self) -> usize {
        self.sample_count
    }

    pub fn duration_ms(&self) -> u64 {
        (self.sample_count as u64)
            .saturating_mul(1_000)
            .checked_div(u64::from(SPEECH_SAMPLE_RATE))
            .unwrap_or(0)
    }

    /// Reads the recording window by window, holding one window in memory.
    /// `ends` are the samples where the windows end, ascending; the callback
    /// gets the first sample of each window and its audio. Audio after the
    /// last end forms one more window.
    pub fn for_each_window<F>(&self, ends: &[usize], mut callback: F) -> Result<(), String>
    where
        F: FnMut(usize, &[f32]) -> Result<(), String>,
    {
        let reader = hound::WavReader::open(&self.path)
            .map_err(|error| format!("No se pudo leer el audio temporal: {error}"))?;
        let mut ends = ends.iter().copied().peekable();
        let mut start = 0;
        let mut samples = Vec::new();
        for (index, sample) in reader.into_samples::<i16>().enumerate() {
            let sample = sample.map_err(|error| {
                format!("No se pudo leer una muestra del audio temporal: {error}")
            })?;
            samples.push(f32::from(sample) / f32::from(i16::MAX));
            while ends.next_if(|end| *end <= index + 1).is_some_and(|end| end > start) {
                callback(start, &samples)?;
                start = index + 1;
                samples.clear();
            }
        }
        if !samples.is_empty() {
            callback(start, &samples)?;
        }
        Ok(())
    }
}

impl Drop for RecordedAudio {
    fn drop(&mut self) {
        if self.owned {
            let _ = fs::remove_file(&self.path);
        }
    }
}

struct AudioArchive {
    path: std::path::PathBuf,
    writer: Option<hound::WavWriter<BufWriter<File>>>,
    sample_count: usize,
    max_samples: usize,
    keep_file: bool,
}

impl AudioArchive {
    fn new(max_duration_seconds: u32) -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!("notia-speech-{}.wav", uuid::Uuid::new_v4()));
        let writer = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 1,
                sample_rate: SPEECH_SAMPLE_RATE,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .map_err(|error| format!("No se pudo crear el audio temporal: {error}"))?;
        Ok(Self {
            path,
            writer: Some(writer),
            sample_count: 0,
            max_samples: (SPEECH_SAMPLE_RATE as usize)
                .saturating_mul(max_duration_seconds as usize),
            keep_file: false,
        })
    }

    /// Samples that still fit under the duration limit.
    fn room(&self) -> usize {
        self.max_samples.saturating_sub(self.sample_count)
    }

    fn append(&mut self, samples: &[f32]) -> Result<(), String> {
        if self.sample_count.saturating_add(samples.len()) > self.max_samples {
            return Err("La sesión alcanzó el límite máximo de duración.".to_string());
        }
        let writer = self
            .writer
            .as_mut()
            .ok_or_else(|| "El archivo temporal de audio ya fue cerrado.".to_string())?;
        for sample in samples {
            let sample = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
            writer
                .write_sample(sample)
                .map_err(|error| format!("No se pudo guardar el audio temporal: {error}"))?;
        }
        self.sample_count = self
            .sample_count
            .checked_add(samples.len())
            .ok_or_else(|| "El audio de la sesión excede el límite permitido.".to_string())?;
        Ok(())
    }

    fn finish(mut self) -> Result<RecordedAudio, String> {
        let writer = self
            .writer
            .take()
            .ok_or_else(|| "El archivo temporal de audio ya fue cerrado.".to_string())?;
        writer
            .finalize()
            .map_err(|error| format!("No se pudo cerrar el audio temporal: {error}"))?;
        self.keep_file = true;
        Ok(RecordedAudio {
            owned: true,
            path: self.path.clone(),
            sample_count: self.sample_count,
        })
    }
}

impl Drop for AudioArchive {
    fn drop(&mut self) {
        if !self.keep_file {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Samples of the session an utterance spans, counted from its start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleSpan {
    pub start: u64,
    pub end: u64,
}

impl SampleSpan {
    pub fn start_ms(&self) -> u64 {
        samples_to_ms(self.start)
    }

    pub fn end_ms(&self) -> u64 {
        samples_to_ms(self.end)
    }
}

pub fn samples_to_ms(samples: u64) -> u64 {
    samples.saturating_mul(1_000) / u64::from(SPEECH_SAMPLE_RATE)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecognitionUpdate {
    pub text: String,
    pub endpoint_detected: bool,
    /// Audio of the confirmed utterances, when the recognizer knows it.
    pub span: Option<SampleSpan>,
}

pub trait StreamingRecognizer {
    fn accept_waveform(&mut self, samples: &[f32]) -> Result<RecognitionUpdate, String>;
    fn finish(&mut self) -> Result<RecognitionUpdate, String>;
    fn reset_after_endpoint(&mut self) -> Result<(), String>;
    fn reset_session(&mut self) -> Result<(), String>;
    /// The capture is ahead of recognition: skip what only previews the
    /// ongoing utterance until it catches up.
    fn set_backlogged(&mut self, _backlogged: bool) {}
}

#[derive(Debug, PartialEq, Eq)]
pub enum SpeechWorkerEvent {
    Ready,
    Partial(RecognitionUpdate),
    Finished {
        update: RecognitionUpdate,
        audio: RecordedAudio,
    },
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkerCommand {
    Pause,
    Resume,
    Stop,
    Cancel,
}

pub struct SpeechWorker {
    command_tx: Sender<WorkerCommand>,
    join_handle: Option<JoinHandle<()>>,
}

impl SpeechWorker {
    #[cfg(test)]
    pub fn start<R, F, C>(
        buffer: SharedPcmBuffer,
        recognizer_factory: F,
        event_callback: C,
    ) -> Result<Self, String>
    where
        R: StreamingRecognizer + 'static,
        F: FnOnce() -> Result<R, String> + Send + 'static,
        C: Fn(SpeechWorkerEvent) + Send + 'static,
    {
        Self::start_with_recycler(
            buffer,
            DEFAULT_MAX_DURATION_SECONDS,
            recognizer_factory,
            event_callback,
            drop,
        )
    }

    pub fn start_with_recycler<R, F, C, D>(
        buffer: SharedPcmBuffer,
        max_duration_seconds: u32,
        recognizer_factory: F,
        event_callback: C,
        recognizer_recycler: D,
    ) -> Result<Self, String>
    where
        R: StreamingRecognizer + 'static,
        F: FnOnce() -> Result<R, String> + Send + 'static,
        C: Fn(SpeechWorkerEvent) + Send + 'static,
        D: FnOnce(R) + Send + 'static,
    {
        let (command_tx, command_rx) = mpsc::channel();
        let (startup_tx, startup_rx) = mpsc::sync_channel(1);
        let join_handle = thread::Builder::new()
            .name("notia-speech-asr".to_string())
            .spawn(move || {
                crate::host::threads::lower_priority();
                run_worker(
                    buffer,
                    max_duration_seconds,
                    command_rx,
                    startup_tx,
                    recognizer_factory,
                    event_callback,
                    recognizer_recycler,
                )
            })
            .map_err(|error| format!("No se pudo iniciar el worker de voz: {error}"))?;
        let worker = Self {
            command_tx,
            join_handle: Some(join_handle),
        };
        match startup_rx.recv_timeout(STARTUP_TIMEOUT) {
            Ok(Ok(())) => Ok(worker),
            Ok(Err(error)) => Err(error),
            Err(_) => Err("El reconocedor de voz excedio el tiempo de inicio.".to_string()),
        }
    }

    pub fn pause(&self) -> Result<(), String> {
        self.send(WorkerCommand::Pause)
    }

    pub fn resume(&self) -> Result<(), String> {
        self.send(WorkerCommand::Resume)
    }

    pub fn stop(&self) -> Result<(), String> {
        self.send(WorkerCommand::Stop)
    }

    pub fn cancel(&self) -> Result<(), String> {
        self.send(WorkerCommand::Cancel)
    }

    pub fn join(mut self) -> Result<(), String> {
        self.join_inner()
    }

    /// Lets a worker that already reported its end finish on its own. Its
    /// session is released from the worker thread, which cannot join itself.
    pub fn detach(mut self) {
        self.join_handle.take();
    }

    fn send(&self, command: WorkerCommand) -> Result<(), String> {
        self.command_tx
            .send(command)
            .map_err(|_| "El worker de voz ya no esta disponible.".to_string())
    }

    fn join_inner(&mut self) -> Result<(), String> {
        let Some(handle) = self.join_handle.take() else {
            return Ok(());
        };
        handle
            .join()
            .map_err(|_| "El worker de voz finalizo de forma inesperada.".to_string())
    }
}

impl Drop for SpeechWorker {
    fn drop(&mut self) {
        if self.join_handle.is_some() {
            let _ = self.command_tx.send(WorkerCommand::Cancel);
            let _ = self.join_inner();
        }
    }
}

fn run_worker<R, F, C, D>(
    buffer: SharedPcmBuffer,
    max_duration_seconds: u32,
    command_rx: Receiver<WorkerCommand>,
    startup_tx: SyncSender<Result<(), String>>,
    recognizer_factory: F,
    event_callback: C,
    recognizer_recycler: D,
) where
    R: StreamingRecognizer,
    F: FnOnce() -> Result<R, String>,
    C: Fn(SpeechWorkerEvent),
    D: FnOnce(R),
{
    let recognizer = match recognizer_factory() {
        Ok(recognizer) => recognizer,
        Err(error) => {
            let _ = startup_tx.send(Err(error));
            return;
        }
    };
    let mut recognizer = RecycledRecognizer::new(recognizer, recognizer_recycler);
    let mut audio_archive = match AudioArchive::new(max_duration_seconds) {
        Ok(archive) => archive,
        Err(error) => {
            let _ = startup_tx.send(Err(error));
            return;
        }
    };
    if startup_tx.send(Ok(())).is_err() {
        return;
    }
    event_callback(SpeechWorkerEvent::Ready);
    let mut paused = false;
    let mut previews = PreviewFilter::default();
    let mut queue = QueueWatch::default();
    loop {
        // With audio waiting, the next chunk is processed right away.
        let wait = if !paused && queue.backlog >= PCM_CHUNK_SAMPLES {
            Duration::ZERO
        } else {
            CONTROL_POLL_INTERVAL
        };
        match command_rx.recv_timeout(wait) {
            Ok(WorkerCommand::Pause) => paused = true,
            Ok(WorkerCommand::Resume) => paused = false,
            Ok(WorkerCommand::Cancel) | Err(RecvTimeoutError::Disconnected) => return,
            Ok(WorkerCommand::Stop) => {
                finish_session(&buffer, recognizer, &mut previews, &event_callback, audio_archive);
                return;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        if paused {
            continue;
        }
        match take_ready_chunk(&buffer, &mut queue) {
            Ok(samples) if samples.is_empty() => {}
            Ok(mut samples) => {
                // At the duration limit the session ends as if it was stopped,
                // keeping everything recorded until then.
                let limit_reached = samples.len() >= audio_archive.room();
                samples.truncate(audio_archive.room());
                recognizer
                    .get_mut()
                    .set_backlogged(queue.backlog > BACKLOG_SAMPLES);
                if let Err(error) = archive_samples(&mut audio_archive, &samples).and_then(|()| {
                    previews.process(recognizer.get_mut(), &samples, &event_callback)
                }) {
                    event_callback(SpeechWorkerEvent::Error(error));
                    return;
                }
                if limit_reached {
                    log::info!("[notia:speech] the session reached its duration limit and finishes");
                    recognizer.get_mut().set_backlogged(true);
                    match recognizer.get_mut().finish() {
                        Ok(update) => emit_finished(recognizer, update, audio_archive, &event_callback),
                        Err(error) => event_callback(SpeechWorkerEvent::Error(error)),
                    }
                    return;
                }
            }
            Err(error) => {
                event_callback(SpeechWorkerEvent::Error(error));
                return;
            }
        }
    }
}

/// Recognizes what is left in the queue and reports the finished session.
fn finish_session<R, C, D>(
    buffer: &SharedPcmBuffer,
    mut recognizer: RecycledRecognizer<R, D>,
    previews: &mut PreviewFilter,
    event_callback: &C,
    mut audio_archive: AudioArchive,
) where
    R: StreamingRecognizer,
    C: Fn(SpeechWorkerEvent),
    D: FnOnce(R),
{
    recognizer.get_mut().set_backlogged(true);
    if let Err(error) = drain_all(
        buffer,
        recognizer.get_mut(),
        previews,
        event_callback,
        &mut audio_archive,
    ) {
        event_callback(SpeechWorkerEvent::Error(error));
        return;
    }
    match recognizer.get_mut().finish() {
        Ok(update) => emit_finished(recognizer, update, audio_archive, event_callback),
        Err(error) => event_callback(SpeechWorkerEvent::Error(error)),
    }
}

/// Returns the recognizer to its cache before reporting the result, so the
/// speaker separation that follows can use it.
fn emit_finished<R, C, D>(
    mut recognizer: RecycledRecognizer<R, D>,
    update: RecognitionUpdate,
    audio_archive: AudioArchive,
    event_callback: &C,
) where
    R: StreamingRecognizer,
    C: Fn(SpeechWorkerEvent),
    D: FnOnce(R),
{
    let result = recognizer
        .recycle_now()
        .and_then(|()| audio_archive.finish());
    match result {
        Ok(audio) => event_callback(SpeechWorkerEvent::Finished { update, audio }),
        Err(error) => event_callback(SpeechWorkerEvent::Error(error)),
    }
}

struct RecycledRecognizer<R: StreamingRecognizer, D: FnOnce(R)> {
    recognizer: Option<R>,
    recycler: Option<D>,
}

impl<R: StreamingRecognizer, D: FnOnce(R)> RecycledRecognizer<R, D> {
    fn new(recognizer: R, recycler: D) -> Self {
        Self {
            recognizer: Some(recognizer),
            recycler: Some(recycler),
        }
    }

    fn get_mut(&mut self) -> &mut R {
        self.recognizer.as_mut().expect("recognizer is present")
    }

    fn recycle_now(&mut self) -> Result<(), String> {
        let Some(mut recognizer) = self.recognizer.take() else {
            return Ok(());
        };
        recognizer.reset_session()?;
        if let Some(recycler) = self.recycler.take() {
            recycler(recognizer);
        }
        Ok(())
    }
}

impl<R: StreamingRecognizer, D: FnOnce(R)> Drop for RecycledRecognizer<R, D> {
    fn drop(&mut self) {
        let Some(mut recognizer) = self.recognizer.take() else {
            return;
        };
        if recognizer.reset_session().is_ok() {
            if let Some(recycler) = self.recycler.take() {
                recycler(recognizer);
            }
        }
    }
}

fn drain_all<R, C>(
    buffer: &SharedPcmBuffer,
    recognizer: &mut R,
    previews: &mut PreviewFilter,
    callback: &C,
    audio_archive: &mut AudioArchive,
) -> Result<(), String>
where
    R: StreamingRecognizer,
    C: Fn(SpeechWorkerEvent),
{
    loop {
        // Audio past the duration limit is not recorded.
        let samples = take_samples(buffer, PCM_CHUNK_SAMPLES.min(audio_archive.room()))?;
        if samples.is_empty() {
            return Ok(());
        }
        archive_samples(audio_archive, &samples)?;
        previews.process(recognizer, &samples, callback)?;
    }
}

fn archive_samples(target: &mut AudioArchive, samples: &[f32]) -> Result<(), String> {
    target.append(samples)
}

/// Reports each preview once: a chunk that leaves it unchanged (silence, or
/// speech between two decodes) emits nothing.
#[derive(Default)]
struct PreviewFilter {
    last_preview: Option<String>,
}

impl PreviewFilter {
    fn process<R, C>(&mut self, recognizer: &mut R, samples: &[f32], callback: &C) -> Result<(), String>
    where
        R: StreamingRecognizer,
        C: Fn(SpeechWorkerEvent),
    {
        let update = recognizer.accept_waveform(samples)?;
        let endpoint = update.endpoint_detected;
        if endpoint {
            // The confirmed text clears the preview.
            self.last_preview = Some(String::new());
        } else if self.last_preview.as_deref() == Some(update.text.as_str()) {
            return Ok(());
        } else {
            self.last_preview = Some(update.text.clone());
        }
        callback(SpeechWorkerEvent::Partial(update));
        if endpoint {
            recognizer.reset_after_endpoint()?;
        }
        Ok(())
    }
}

/// What is left in the capture queue and the audio it discarded because
/// recognition fell too far behind.
#[derive(Default)]
struct QueueWatch {
    backlog: usize,
    dropped_samples: u64,
}

fn take_samples(buffer: &SharedPcmBuffer, max_samples: usize) -> Result<Vec<f32>, String> {
    buffer
        .lock()
        .map_err(|_| "No se pudo bloquear la cola PCM del worker.".to_string())
        .map(|mut buffer| buffer.drain(max_samples))
}

fn take_ready_chunk(buffer: &SharedPcmBuffer, queue: &mut QueueWatch) -> Result<Vec<f32>, String> {
    let mut buffer = buffer
        .lock()
        .map_err(|_| "No se pudo bloquear la cola PCM del worker.".to_string())?;
    let stats = buffer.stats();
    if stats.dropped_samples > queue.dropped_samples {
        // Error level: the logger hides warnings, and this audio is lost.
        log::error!(
            "[notia:speech] recognition fell behind; the capture queue discarded {} ms of audio",
            (stats.dropped_samples - queue.dropped_samples).saturating_mul(1_000)
                / u64::from(SPEECH_SAMPLE_RATE),
        );
        queue.dropped_samples = stats.dropped_samples;
    }
    let chunk = if stats.buffered_samples < PCM_CHUNK_SAMPLES {
        Vec::new()
    } else {
        buffer.drain(PCM_CHUNK_SAMPLES)
    };
    queue.backlog = stats.buffered_samples - chunk.len();
    Ok(chunk)
}

#[cfg(test)]
mod tests {
    use super::{
        AudioArchive, RecognitionUpdate, SpeechWorker, SpeechWorkerEvent, StreamingRecognizer,
        DEFAULT_MAX_DURATION_SECONDS, PCM_CHUNK_SAMPLES, SPEECH_SAMPLE_RATE,
    };
    use crate::services::speech_audio::BoundedPcmBuffer;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct FakeRecognizer {
        accepted_samples: usize,
    }

    #[test]
    fn recorded_audio_round_trips_in_bounded_chunks_and_cleans_up() {
        let mut archive = AudioArchive::new(1).expect("create test archive");
        archive
            .append(&[0.0, 1.0, -1.0])
            .expect("append test audio");
        let path = archive.path.clone();
        let audio = archive.finish().expect("finish test archive");
        let mut windows = Vec::new();
        let mut chunks = Vec::new();

        audio
            .for_each_window(&[2], |start, samples| {
                windows.push((start, samples.len()));
                chunks.extend_from_slice(samples);
                Ok(())
            })
            .expect("read test archive");

        assert_eq!(windows, vec![(0, 2), (2, 1)]);
        assert_eq!(chunks.len(), 3);
        assert!(chunks[1] > 0.99);
        assert!(chunks[2] < -0.99);
        assert!(path.is_file());
        drop(audio);
        assert!(!path.exists());
    }

    #[test]
    fn audio_archive_rejects_samples_past_its_duration_limit() {
        let mut archive = AudioArchive::new(1).expect("create test archive");
        let samples = vec![0.0; SPEECH_SAMPLE_RATE as usize + 1];

        assert!(archive.append(&samples).is_err());
    }

    impl StreamingRecognizer for FakeRecognizer {
        fn accept_waveform(&mut self, samples: &[f32]) -> Result<RecognitionUpdate, String> {
            self.accepted_samples += samples.len();
            Ok(RecognitionUpdate {
                text: self.accepted_samples.to_string(),
                endpoint_detected: false,
                span: None,
            })
        }

        fn finish(&mut self) -> Result<RecognitionUpdate, String> {
            Ok(RecognitionUpdate {
                text: format!("final:{}", self.accepted_samples),
                endpoint_detected: false,
                span: None,
            })
        }

        fn reset_after_endpoint(&mut self) -> Result<(), String> {
            Ok(())
        }

        fn reset_session(&mut self) -> Result<(), String> {
            self.accepted_samples = 0;
            Ok(())
        }
    }

    #[test]
    fn stop_drains_pcm_and_emits_a_final_result() {
        let mut pcm = BoundedPcmBuffer::with_capacity(16).expect("valid test buffer");
        pcm.push([0.1, 0.2, 0.3]);
        let pcm = Arc::new(Mutex::new(pcm));
        let events = Arc::new(Mutex::new(Vec::new()));
        let callback_events = Arc::clone(&events);
        let worker = SpeechWorker::start(
            pcm,
            || Ok(FakeRecognizer::default()),
            move |event| {
                callback_events.lock().expect("event lock").push(event);
            },
        )
        .expect("start worker");
        worker.stop().expect("stop worker");
        worker.join().expect("join worker");
        let events = events.lock().expect("read events");
        assert!(events.iter().any(|event| matches!(
            event,
            SpeechWorkerEvent::Finished { update, audio } if update.text == "final:3" && audio.sample_count() == 3
        )));
    }

    /// Repeats the same preview for every chunk, like a recognizer between
    /// two decodes.
    struct RepeatingRecognizer;

    impl StreamingRecognizer for RepeatingRecognizer {
        fn accept_waveform(&mut self, _samples: &[f32]) -> Result<RecognitionUpdate, String> {
            Ok(RecognitionUpdate {
                text: "hola".to_string(),
                endpoint_detected: false,
                span: None,
            })
        }

        fn finish(&mut self) -> Result<RecognitionUpdate, String> {
            Ok(RecognitionUpdate {
                text: String::new(),
                endpoint_detected: false,
                span: None,
            })
        }

        fn reset_after_endpoint(&mut self) -> Result<(), String> {
            Ok(())
        }

        fn reset_session(&mut self) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn an_unchanged_preview_is_reported_once() {
        let mut pcm = BoundedPcmBuffer::with_capacity(PCM_CHUNK_SAMPLES * 4).expect("valid test buffer");
        pcm.push(vec![0.1; PCM_CHUNK_SAMPLES * 3]);
        let pcm = Arc::new(Mutex::new(pcm));
        let events = Arc::new(Mutex::new(Vec::new()));
        let callback_events = Arc::clone(&events);
        let worker = SpeechWorker::start(
            pcm,
            || Ok(RepeatingRecognizer),
            move |event| {
                callback_events.lock().expect("event lock").push(event);
            },
        )
        .expect("start worker");
        worker.stop().expect("stop worker");
        worker.join().expect("join worker");
        let previews = events
            .lock()
            .expect("read events")
            .iter()
            .filter(|event| matches!(event, SpeechWorkerEvent::Partial(_)))
            .count();
        assert_eq!(previews, 1);
    }

    #[test]
    fn the_duration_limit_finishes_the_session_with_what_was_recorded() {
        let mut pcm = BoundedPcmBuffer::with_capacity(PCM_CHUNK_SAMPLES * 8).expect("valid test buffer");
        pcm.push(vec![0.1; PCM_CHUNK_SAMPLES * 7]);
        let pcm = Arc::new(Mutex::new(pcm));
        let events = Arc::new(Mutex::new(Vec::new()));
        let callback_events = Arc::clone(&events);
        let worker = SpeechWorker::start_with_recycler(
            pcm,
            1,
            || Ok(FakeRecognizer::default()),
            move |event| {
                callback_events.lock().expect("event lock").push(event);
            },
            drop,
        )
        .expect("start worker");
        // No stop: the worker ends by itself at one second.
        worker.join().expect("join worker");
        let events = events.lock().expect("read events");
        assert!(events.iter().any(|event| matches!(
            event,
            SpeechWorkerEvent::Finished { update, audio }
                if audio.sample_count() == SPEECH_SAMPLE_RATE as usize && update.text == format!("final:{}", SPEECH_SAMPLE_RATE)
        )));
        assert!(!events.iter().any(|event| matches!(event, SpeechWorkerEvent::Error(_))));
    }

    #[test]
    fn cancel_does_not_finalize_recognition() {
        let pcm = Arc::new(Mutex::new(
            BoundedPcmBuffer::with_capacity(16).expect("valid test buffer"),
        ));
        let events = Arc::new(Mutex::new(Vec::new()));
        let callback_events = Arc::clone(&events);
        let worker = SpeechWorker::start(
            pcm,
            || Ok(FakeRecognizer::default()),
            move |event| {
                callback_events.lock().expect("event lock").push(event);
            },
        )
        .expect("start worker");
        worker.pause().expect("pause worker");
        worker.resume().expect("resume worker");
        worker.cancel().expect("cancel worker");
        worker.join().expect("join worker");
        assert!(!events
            .lock()
            .expect("read events")
            .iter()
            .any(|event| matches!(event, SpeechWorkerEvent::Finished { .. })));
    }

    #[test]
    fn cancel_resets_and_recycles_recognizer() {
        let pcm = Arc::new(Mutex::new(
            BoundedPcmBuffer::with_capacity(16).expect("valid test buffer"),
        ));
        let recycled = Arc::new(Mutex::new(None));
        let recycled_result = Arc::clone(&recycled);
        let worker = SpeechWorker::start_with_recycler(
            pcm,
            DEFAULT_MAX_DURATION_SECONDS,
            || {
                Ok(FakeRecognizer {
                    accepted_samples: 7,
                })
            },
            |_| {},
            move |recognizer| {
                *recycled_result.lock().expect("recycle lock") = Some(recognizer);
            },
        )
        .expect("start worker");

        worker.cancel().expect("cancel worker");
        worker.join().expect("join worker");

        assert_eq!(
            recycled
                .lock()
                .expect("read recycled recognizer")
                .as_ref()
                .expect("recognizer was recycled")
                .accepted_samples,
            0
        );
    }

    #[test]
    fn stop_recycles_recognizer_before_emitting_finished() {
        let mut pcm = BoundedPcmBuffer::with_capacity(16).expect("valid test buffer");
        pcm.push([0.1, 0.2, 0.3]);
        let pcm = Arc::new(Mutex::new(pcm));
        let recycled = Arc::new(Mutex::new(false));
        let callback_recycled = Arc::clone(&recycled);
        let recycler_recycled = Arc::clone(&recycled);
        let observed = Arc::new(Mutex::new(false));
        let callback_observed = Arc::clone(&observed);
        let worker = SpeechWorker::start_with_recycler(
            pcm,
            DEFAULT_MAX_DURATION_SECONDS,
            || Ok(FakeRecognizer::default()),
            move |event| {
                if matches!(event, SpeechWorkerEvent::Finished { .. }) {
                    *callback_observed.lock().expect("observation lock") =
                        *callback_recycled.lock().expect("recycle lock");
                }
            },
            move |_| *recycler_recycled.lock().expect("recycle lock") = true,
        )
        .expect("start worker");

        worker.stop().expect("stop worker");
        worker.join().expect("join worker");

        assert!(*observed.lock().expect("read observation"));
    }
}

//! The final pass of meetings recorded on a phone. Android has no final
//! pass (large-v3 runs on a computer's GPU), so a copy keeps the meeting's
//! audio in the library with a request, and the computer that runs the
//! library's services transcribes it again when it arrives with the sync:
//!
//! - **Phone** (`queue_recording`): `.notia/meeting-audio/<id>.wav` (the
//!   recording, 16 kHz mono) and `<id>.json` (`MeetingAudioRequest`,
//!   `status: "pending"`), written into the copy. Only on a copy, and while
//!   «Mejorar las reuniones en la computadora» is on (device preference
//!   `meetingSecondPass.onComputer`, on by default).
//! - **Computer** (`process_pending`, every two minutes): the first pending
//!   request whose audio is there, while no recording is running: speakers
//!   separated and every window transcribed again with large-v3
//!   (`speech_service::second_pass_transcript`). The result is a new note
//!   next to the meeting's note, «<nota> (transcripción mejorada).md»
//!   (in `Reuniones/` when the meeting was not saved); the meeting's own
//!   note is never rewritten. The request becomes `done` with the note's
//!   path (or `failed` with the reason) and the audio is removed.

use serde::{Deserialize, Serialize};

use crate::host::AppHandle;

/// Folder of the requests and audios, inside the library.
const FOLDER: &str = ".notia/meeting-audio";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MeetingAudioRequest {
    meeting_id: String,
    language: String,
    #[serde(default)]
    expected_speakers: Option<u32>,
    duration_ms: u64,
    created_at_ms: i64,
    /// `pending`, `done` or `failed`.
    status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or_default()
}

/// A meeting id as it may name a file.
fn safe_id(id: &str) -> Option<&str> {
    (!id.is_empty() && id.len() <= 80 && id.chars().all(|character| character.is_ascii_alphanumeric() || character == '-')).then_some(id)
}

/// Whether this device leaves its meetings for the computer's final pass.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn wanted(app: &AppHandle) -> bool {
    crate::connection::is_client(app)
        && crate::device_preferences::section(app, "meetingSecondPass")["onComputer"].as_bool().unwrap_or(true)
}

/// Leaves the finished recording `wav` of `meeting_id` in the copy, for the
/// computer's final pass. Copies it aside first (the recording is removed
/// when the session ends) and writes it into the copy on its own thread.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn queue_recording(
    app: &AppHandle,
    meeting_id: &str,
    wav: &std::path::Path,
    language: &str,
    expected_speakers: Option<u32>,
    duration_ms: u64,
) {
    use crate::host::Manager;
    let Some(id) = safe_id(meeting_id) else { return };
    if !wanted(app) || duration_ms == 0 {
        return;
    }
    let Ok(folder) = app.path().app_data_dir().map(|folder| folder.join("meeting-audio-pending")) else { return };
    if std::fs::create_dir_all(&folder).is_err() {
        return;
    }
    let aside = folder.join(format!("{id}.wav"));
    if std::fs::copy(wav, &aside).is_err() {
        log::warn!("[notia:meeting] the meeting audio could not be kept for the computer's final pass");
        return;
    }
    let request = MeetingAudioRequest {
        meeting_id: id.to_string(),
        language: language.to_string(),
        expected_speakers,
        duration_ms,
        created_at_ms: now_ms(),
        status: "pending".to_string(),
        note_path: None,
        error: None,
    };
    let app = app.clone();
    let spawned = std::thread::Builder::new().name("notia-meeting-audio".into()).spawn(move || {
        crate::host::threads::lower_priority();
        let written = std::fs::read(&aside)
            .map_err(|_| "No se pudo leer el audio de la reunión.".to_string())
            .and_then(|bytes| {
                crate::host_mirror::write_into_copy(&app, &format!("{FOLDER}/{}.wav", request.meeting_id), &bytes).map_err(|error| error.message)
            })
            .and_then(|()| {
                let text = serde_json::to_string_pretty(&request).unwrap_or_default();
                crate::host_mirror::write_into_copy(&app, &format!("{FOLDER}/{}.json", request.meeting_id), text.as_bytes()).map_err(|error| error.message)
            });
        if let Err(message) = written {
            log::warn!("[notia:meeting] the meeting audio did not reach the copy: {message}");
        }
        let _ = std::fs::remove_file(&aside);
    });
    if spawned.is_err() {
        log::warn!("[notia:meeting] the meeting audio thread did not start");
    }
}

/// The startup hook of the computer side.
pub(crate) fn init() -> crate::host::plugin::TauriPlugin<crate::host::Wry> {
    crate::host::plugin::Builder::new("meeting-second-pass")
        .setup(|app, _api| {
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            {
                let app = app.clone();
                let every = std::time::Duration::from_secs(120);
                crate::host::async_runtime::every("meeting-second-pass", every, every, move || process_pending(&app));
            }
            #[cfg(not(any(target_os = "windows", target_os = "linux")))]
            let _ = app;
            Ok(())
        })
        .build()
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn process_pending(app: &AppHandle) {
    use crate::host::Manager;
    if !crate::device_role::runs_services(app) {
        return;
    }
    let idle = app
        .state::<crate::services::speech_service::SpeechRuntimeState>()
        .phase
        .lock()
        .map(|phase| !phase.is_active())
        .unwrap_or(false);
    if !idle {
        return;
    }
    let Some(library) = crate::library_catalog::selected_library(app) else { return };
    let folder = std::path::Path::new(&library.path).join(".notia").join("meeting-audio");
    let Ok(entries) = std::fs::read_dir(&folder) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
            continue;
        }
        let Some(mut request) = std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str::<MeetingAudioRequest>(&text).ok()) else {
            continue;
        };
        let Some(id) = safe_id(&request.meeting_id).map(str::to_owned) else { continue };
        let wav = folder.join(format!("{id}.wav"));
        if request.status != "pending" || !wav.is_file() {
            continue;
        }
        log::info!("[notia:meeting] final pass of a meeting recorded on a phone");
        match transcribe(app, &library.id, &id, &wav, &request) {
            Ok(note_path) => {
                request.status = "done".to_string();
                request.note_path = Some(note_path);
                let _ = std::fs::remove_file(&wav);
            }
            Err(message) => {
                log::warn!("[notia:meeting] the final pass of a phone's meeting failed: {message}");
                request.status = "failed".to_string();
                request.error = Some(message);
            }
        }
        let _ = std::fs::write(&path, serde_json::to_string_pretty(&request).unwrap_or_default());
        // One per turn: a long meeting holds the GPU for a while.
        return;
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn transcribe(app: &AppHandle, library_id: &str, id: &str, wav: &std::path::Path, request: &MeetingAudioRequest) -> Result<String, String> {
    use crate::host::Manager;
    let audio = crate::services::speech_worker::RecordedAudio::open_kept(wav)?;
    let session = format!("second-pass-{id}");
    let transcript = crate::services::speech_service::second_pass_transcript(app, &session, &audio, &request.language, request.expected_speakers)?;
    let (folder, stem) = note_place(app, library_id, id, request.created_at_ms);
    let path = format!("{folder}/{stem} (transcripción mejorada).md");
    let markdown = improved_note(&stem, &transcript);
    let locator = crate::backend::DocumentLocatorDto::new(library_id, &path, None, None).map_err(|error| error.message)?;
    let registry = app.state::<crate::library_registry::LibraryBindingRegistry>();
    let picker = app.state::<crate::mobile_directory_picker::AndroidDirectoryPickerState>();
    let adapter = crate::filesystem::adapter::TauriFilesystemDocumentAdapter::for_library(registry.inner(), library_id, picker.inner())
        .map_err(|error| error.message)?;
    adapter.upsert_text_locator(&locator, &markdown).map_err(|error| error.message)?;
    Ok(path)
}

/// The folder and name of the meeting's note when it was saved; otherwise
/// `Reuniones` and a name from its date.
#[cfg(any(target_os = "windows", target_os = "linux"))]
fn note_place(app: &AppHandle, library_id: &str, id: &str, created_at_ms: i64) -> (String, String) {
    let saved = crate::library_catalog::selected_library(app)
        .filter(|library| library.id == library_id)
        .and_then(|library| std::fs::read_to_string(std::path::Path::new(&library.path).join(".notia").join("meetings").join(format!("{id}.json"))).ok())
        .and_then(|text| notia_backend_core::meeting::MeetingArchive::parse(&text).ok())
        .and_then(|archive| archive.record.saved_note.map(|note| note.logical_path));
    if let Some(path) = saved {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path.as_str()));
        let stem = name.strip_suffix(".md").unwrap_or(name);
        if !folder.is_empty() {
            return (folder.to_string(), stem.to_string());
        }
    }
    let date = chrono::DateTime::from_timestamp_millis(created_at_ms)
        .map(|date| date.with_timezone(&chrono::Local).format("%Y-%m-%d %H%M").to_string())
        .unwrap_or_default();
    ("Reuniones".to_string(), format!("Reunión {date}"))
}

/// The transcript as a note: one paragraph per turn, with its speaker and
/// time.
fn improved_note(stem: &str, transcript: &crate::dto::speech::DiarizedTranscriptDto) -> String {
    let mut speakers: Vec<String> = Vec::new();
    let mut body = format!(
        "# {stem} — transcripción mejorada\n\n> Segunda pasada con Whisper large-v3 hecha en la computadora sobre el audio grabado en el teléfono.\n\n"
    );
    for segment in &transcript.segments {
        let text = segment.text.trim();
        if text.is_empty() {
            continue;
        }
        let speaker = match &segment.speaker_id {
            Some(id) => {
                let index = speakers.iter().position(|known| known == id).unwrap_or_else(|| {
                    speakers.push(id.clone());
                    speakers.len() - 1
                });
                format!("Hablante {}", index + 1)
            }
            None => "Sin identificar".to_string(),
        };
        let seconds = segment.start_ms / 1000;
        body.push_str(&format!("**{speaker}** · {:02}:{:02}  \n{text}\n\n", seconds / 60, seconds % 60));
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::speech::{DiarizedTranscriptDto, SpeechTranscriptSegmentDto};

    #[test]
    fn the_improved_note_names_each_speaker_in_order() {
        let segment = |speaker: &str, start_ms: u64, text: &str| SpeechTranscriptSegmentDto {
            id: format!("s{start_ms}"),
            start_ms,
            end_ms: start_ms + 1_000,
            speaker_id: Some(speaker.to_string()),
            text: text.to_string(),
            is_final: true,
        };
        let transcript = DiarizedTranscriptDto {
            text: String::new(),
            segments: vec![segment("b", 0, "Hola."), segment("a", 65_000, "Buenas."), segment("b", 70_000, "Sigamos.")],
            speaker_count: 2,
        };
        let note = improved_note("Reunión", &transcript);
        assert!(note.contains("**Hablante 1** · 00:00  \nHola."));
        assert!(note.contains("**Hablante 2** · 01:05  \nBuenas."));
        assert!(note.contains("**Hablante 1** · 01:10  \nSigamos."));
    }

    #[test]
    fn only_plain_meeting_ids_name_files() {
        assert_eq!(safe_id("4f1c-aa"), Some("4f1c-aa"));
        assert_eq!(safe_id("../x"), None);
        assert_eq!(safe_id(""), None);
    }
}

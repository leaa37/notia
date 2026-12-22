use crate::dto::speech::{
    SpeechModelFileStatusDto, SpeechModelProfileStatusDto, SpeechModelStatusDto,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;
use crate::host::{AppHandle, Manager};

const MODEL_MANIFEST_JSON: &str = include_str!("../../../resources/speech/model-manifest.json");
const MODEL_DIRECTORY_NAME: &str = "speech-models";
/// Marks a profile Android extracted from the APK and verified once.
#[cfg(target_os = "android")]
const ANDROID_VERIFIED_STAMP: &str = ".notia-verified";
const WHISPER_PROFILE_ID: &str = "whisper-large-v3-turbo";
static MODEL_HASH_CACHE: OnceLock<Mutex<std::collections::HashMap<PathBuf, CachedModelHash>>> =
    OnceLock::new();

#[derive(Clone)]
struct CachedModelHash {
    bytes: u64,
    modified: Option<SystemTime>,
    sha256: String,
}
const SUPPORTED_MANIFEST_SCHEMA_VERSION: u32 = 1;
const MAX_MODEL_FILE_BYTES: u64 = 5 * 1024 * 1024 * 1024;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SpeechModelManifest {
    schema_version: u32,
    profiles: Vec<SpeechModelProfile>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SpeechModelProfile {
    profile_id: String,
    language: String,
    #[serde(default)]
    asr: Option<SpeechAsrConfig>,
    #[serde(default)]
    diarization: Option<SpeechDiarizationConfig>,
    #[serde(default)]
    final_pass: Option<SpeechFinalPassConfig>,
    files: Vec<SpeechModelFile>,
}

/// The model that transcribes a whole recording again once it ends.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum SpeechFinalPassConfig {
    WhisperGgml { model: String },
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum SpeechDiarizationConfig {
    Pyannote {
        segmentation: String,
        embedding: String,
    },
}

#[cfg(any(target_os = "windows", target_os = "android", target_os = "linux"))]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ResolvedDiarizationModel {
    pub segmentation: PathBuf,
    pub embedding: PathBuf,
    pub num_threads: i32,
    /// Cosine distance under which the clustering joins two voices; it
    /// depends on the embedding model.
    pub clustering_threshold: f32,
}

/// Clustering threshold of the packaged embedding model.
#[cfg(any(target_os = "windows", target_os = "android", target_os = "linux"))]
pub const DIARIZATION_CLUSTERING_THRESHOLD: f32 = 0.5;
/// Threads of speaker separation: it runs after the meeting, so it takes the
/// fast cores up to this many and leaves the rest to the interface.
const MAX_DIARIZATION_THREADS: usize = 4;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum SpeechAsrConfig {
    /// A whisper.cpp model and the Silero VAD that delimits its utterances.
    WhisperGgml { model: String, vad: String },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SpeechModelFile {
    relative_path: String,
    bytes: u64,
    sha256: String,
}

pub fn inspect_installed_models(app: &AppHandle) -> Result<SpeechModelStatusDto, String> {
    let roots = model_roots(app)?;
    inspect_manifest_metadata(MODEL_MANIFEST_JSON, &roots)
}

/// Directories that may hold model profiles, by priority. Each profile is
/// read from the first directory that contains all of its files, so an
/// incomplete private install never hides a complete bundled profile.
fn model_roots(app: &AppHandle) -> Result<Vec<PathBuf>, String> {
    let mut roots = Vec::with_capacity(3);
    // En desarrollo, los recursos del checkout son la fuente de verdad. Esto
    // evita que una instalación anterior en AppData oculte modelos
    // actualizados del proyecto al ejecutar `npm run dev:tauri:windows`.
    #[cfg(debug_assertions)]
    roots.push(
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/.."))
            .join("resources")
            .join("speech")
            .join("models"),
    );
    roots.push(
        app.path()
            .app_data_dir()
            .map_err(|error| {
                format!("No se pudo resolver el directorio privado de modelos: {error}")
            })?
            .join(MODEL_DIRECTORY_NAME),
    );
    roots.push(
        app.path()
            .resource_dir()
            .map_err(|error| format!("No se pudo resolver el directorio de recursos: {error}"))?
            .join("resources")
            .join("speech")
            .join("models"),
    );
    Ok(roots)
}

/// The first root holding every declared file of the profile, or the last
/// (bundled) root so that missing files are reported against it.
fn profile_models_root<'a>(roots: &'a [PathBuf], profile: &SpeechModelProfile) -> &'a Path {
    roots
        .iter()
        .find(|root| {
            profile
                .files
                .iter()
                .all(|file| root.join(&profile.profile_id).join(&file.relative_path).is_file())
        })
        .or(roots.last())
        .map_or(Path::new(""), PathBuf::as_path)
}

/// The Whisper profile, the only speech recognition model.
#[cfg(any(target_os = "windows", target_os = "android", target_os = "linux"))]
pub fn resolve_asr_model(
    app: &AppHandle,
    language: &str,
) -> Result<crate::services::whisper_recognizer::WhisperAsrConfig, String> {
    let manifest = parse_manifest()?;
    let profile = manifest
        .profiles
        .iter()
        .find(|profile| profile.profile_id == WHISPER_PROFILE_ID)
        .ok_or_else(|| "No hay un modelo Whisper configurado.".to_string())?;
    let profile_root = verified_profile_root(app, profile)?;
    let Some(SpeechAsrConfig::WhisperGgml { model, vad }) = profile.asr.as_ref() else {
        return Err("El perfil Whisper no declara un modelo whisper.cpp.".to_string());
    };
    let num_threads =
        crate::host::threads::performance_cores().min(crate::services::whisper_recognizer::MAX_ASR_THREADS as usize) as i32;
    Ok(crate::services::whisper_recognizer::WhisperAsrConfig {
        model: resolve_verified_role_path(&profile_root, model)?,
        vad: resolve_verified_role_path(&profile_root, vad)?,
        num_threads,
        language: language.to_string(),
    })
}

/// The Whisper model of the final pass (large-v3), when it is installed and
/// passes its check. Only the desktop (Windows and Linux) bundles it, to run
/// it on the GPU; without it there is no final pass.
/// The final pass model a worker process received already verified from
/// its parent (`speech_service::isolated`): it is not hashed again there.
#[cfg(any(target_os = "windows", target_os = "linux"))]
pub(crate) static FINAL_PASS_OVERRIDE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[cfg(any(target_os = "windows", target_os = "linux"))]
pub fn resolve_final_pass_model(app: &AppHandle) -> Option<PathBuf> {
    if let Some(path) = FINAL_PASS_OVERRIDE.get() {
        return Some(path.clone());
    }
    let manifest = parse_manifest().ok()?;
    let profile = manifest.profiles.iter().find(|profile| profile.final_pass.is_some())?;
    let Some(SpeechFinalPassConfig::WhisperGgml { model }) = profile.final_pass.as_ref() else {
        return None;
    };
    let models_root = match ready_models_root(app, profile) {
        Ok(Some(root)) => root,
        Ok(None) => return None,
        Err(message) => {
            log::error!("[notia:speech] the final pass model could not be checked: {message}");
            return None;
        }
    };
    resolve_verified_role_path(&models_root.join(&profile.profile_id), model).ok()
}

fn parse_manifest() -> Result<SpeechModelManifest, String> {
    let manifest: SpeechModelManifest = serde_json::from_str(MODEL_MANIFEST_JSON)
        .map_err(|error| format!("El manifiesto de modelos de voz no es valido: {error}"))?;
    validate_manifest(&manifest)?;
    Ok(manifest)
}

/// Directory of an ASR profile whose files pass the size and SHA-256 check.
#[cfg(any(target_os = "windows", target_os = "android", target_os = "linux"))]
fn verified_profile_root(app: &AppHandle, profile: &SpeechModelProfile) -> Result<PathBuf, String> {
    let models_root = ready_models_root(app, profile)?.ok_or_else(|| {
        format!("El modelo ASR {} no esta instalado o no supera su verificacion.", profile.profile_id)
    })?;
    Ok(models_root.join(&profile.profile_id))
}

/// The models root holding every file of `profile` verified by size and
/// SHA-256, or `None` when no root does.
#[cfg(any(target_os = "windows", target_os = "linux"))]
fn ready_models_root(app: &AppHandle, profile: &SpeechModelProfile) -> Result<Option<PathBuf>, String> {
    let roots = model_roots(app)?;
    let models_root = profile_models_root(&roots, profile);
    Ok(inspect_profile(models_root, profile)?.ready.then(|| models_root.to_path_buf()))
}

/// Android packs the models inside the APK, where the native recognizer
/// cannot open them: the first time a profile is needed, its files are
/// copied to the app's private models folder (`speech-models`) and checked
/// once by size and SHA-256. A stamp then spares the hashing (hundreds of
/// megabytes) on later loads while every size still matches; a file that
/// changed size is copied again. Before copying, the folders of profiles the
/// manifest no longer declares are removed, so a replaced model does not keep
/// its space on the device.
#[cfg(target_os = "android")]
fn ready_models_root(app: &AppHandle, profile: &SpeechModelProfile) -> Result<Option<PathBuf>, String> {
    let root = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("No se pudo resolver el directorio privado de modelos: {error}"))?
        .join(MODEL_DIRECTORY_NAME);
    let directory = root.join(&profile.profile_id);
    let stamp = directory.join(ANDROID_VERIFIED_STAMP);
    let size_matches = |file: &SpeechModelFile| {
        directory.join(&file.relative_path).metadata().is_ok_and(|metadata| metadata.len() == file.bytes)
    };
    if stamp.is_file() && profile.files.iter().all(size_matches) {
        return Ok(inspect_profile_with_hashes(&root, profile, false)?.ready.then_some(root));
    }
    let _ = fs::remove_file(&stamp);
    remove_undeclared_profiles(&root, &parse_manifest()?);
    let state = app.state::<crate::mobile_speech_permission::AndroidSpeechPermissionState>();
    for file in profile.files.iter().filter(|file| !size_matches(file)) {
        let asset = format!("resources/speech/models/{}/{}", profile.profile_id, file.relative_path);
        let copied = crate::mobile_speech_permission::extract_asset(&state, &asset, &directory.join(&file.relative_path))?;
        if copied != file.bytes {
            return Err("Un modelo de voz del paquete no tiene el tamaño esperado.".to_string());
        }
    }
    if !inspect_profile_with_hashes(&root, profile, true)?.ready {
        return Err("Los modelos de voz del paquete no superan su verificacion.".to_string());
    }
    fs::write(&stamp, b"").map_err(|_| "No se pudo marcar los modelos de voz como verificados.".to_string())?;
    Ok(Some(root))
}

/// Removes the folders of `root` that no profile of `manifest` declares:
/// models an older version extracted and no longer reads. Only Android
/// writes this folder, and only with extracted models.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn remove_undeclared_profiles(root: &Path, manifest: &SpeechModelManifest) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let declared = manifest
            .profiles
            .iter()
            .any(|profile| entry.file_name() == profile.profile_id.as_str());
        // `file_type` does not follow links: a link is never followed into.
        if declared || !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        if let Err(error) = fs::remove_dir_all(entry.path()) {
            log::error!("[notia:speech] an unused model folder could not be removed: {error}");
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "android", target_os = "linux"))]
pub fn resolve_diarization_model(
    app: &AppHandle,
    language: &str,
) -> Result<ResolvedDiarizationModel, String> {
    let manifest = parse_manifest()?;
    let profile = manifest
        .profiles
        .iter()
        .find(|profile| profile.diarization.is_some())
        .ok_or_else(|| format!("No hay un modelo de diarizacion para el idioma {language}."))?;
    let models_root = ready_models_root(app, profile)?
        .ok_or_else(|| "El perfil de diarizacion no supera su verificacion.".to_string())?;
    let (segmentation, embedding) = match profile.diarization.as_ref() {
        Some(SpeechDiarizationConfig::Pyannote {
            segmentation,
            embedding,
        }) => (segmentation, embedding),
        None => return Err("El perfil no declara diarizacion.".to_string()),
    };
    let profile_root = models_root.join(&profile.profile_id);
    Ok(ResolvedDiarizationModel {
        segmentation: resolve_verified_role_path(&profile_root, segmentation)?,
        embedding: resolve_verified_role_path(&profile_root, embedding)?,
        num_threads: crate::host::threads::performance_cores().clamp(1, MAX_DIARIZATION_THREADS) as i32,
        clustering_threshold: DIARIZATION_CLUSTERING_THRESHOLD,
    })
}

#[cfg(test)]
fn inspect_manifest(manifest_json: &str, root: &Path) -> Result<SpeechModelStatusDto, String> {
    inspect_manifest_with_hashes(manifest_json, &[root.to_path_buf()], true)
}

fn inspect_manifest_metadata(
    manifest_json: &str,
    roots: &[PathBuf],
) -> Result<SpeechModelStatusDto, String> {
    inspect_manifest_with_hashes(manifest_json, roots, false)
}

fn inspect_manifest_with_hashes(
    manifest_json: &str,
    roots: &[PathBuf],
    verify_hashes: bool,
) -> Result<SpeechModelStatusDto, String> {
    let manifest: SpeechModelManifest = serde_json::from_str(manifest_json)
        .map_err(|error| format!("El manifiesto de modelos de voz no es valido: {error}"))?;
    validate_manifest(&manifest)?;

    let profiles = manifest
        .profiles
        .iter()
        .map(|profile| {
            inspect_profile_with_hashes(
                profile_models_root(roots, profile),
                profile,
                verify_hashes,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SpeechModelStatusDto {
        schema_version: manifest.schema_version,
        profiles,
    })
}

fn validate_manifest(manifest: &SpeechModelManifest) -> Result<(), String> {
    if manifest.schema_version != SUPPORTED_MANIFEST_SCHEMA_VERSION {
        return Err(format!(
            "Version de manifiesto de voz no soportada: {}.",
            manifest.schema_version
        ));
    }
    let mut profile_ids = std::collections::HashSet::new();
    for profile in &manifest.profiles {
        validate_identifier(&profile.profile_id, "perfil")?;
        validate_identifier(&profile.language, "idioma")?;
        if !profile_ids.insert(profile.profile_id.as_str()) {
            return Err("El manifiesto contiene identificadores de perfil duplicados.".to_string());
        }
        if profile.files.is_empty() {
            return Err(format!(
                "El perfil de voz {} no declara archivos.",
                profile.profile_id
            ));
        }
        let mut declared_paths = std::collections::HashSet::new();
        for model_file in &profile.files {
            validate_relative_path(&model_file.relative_path)?;
            if !declared_paths.insert(model_file.relative_path.as_str()) {
                return Err(format!(
                    "El perfil {} declara un archivo duplicado.",
                    profile.profile_id
                ));
            }
            if model_file.bytes == 0 || model_file.bytes > MAX_MODEL_FILE_BYTES {
                return Err(format!(
                    "El tamano declarado para {} no es valido.",
                    model_file.relative_path
                ));
            }
            if model_file.sha256.len() != 64
                || !model_file
                    .sha256
                    .bytes()
                    .all(|value| value.is_ascii_hexdigit())
            {
                return Err(format!(
                    "El SHA-256 declarado para {} no es valido.",
                    model_file.relative_path
                ));
            }
        }
        if let Some(asr) = &profile.asr {
            validate_asr_roles(asr, &declared_paths)?;
        }
        if let Some(diarization) = &profile.diarization {
            validate_diarization_roles(diarization, &declared_paths)?;
        }
        if let Some(SpeechFinalPassConfig::WhisperGgml { model }) = &profile.final_pass {
            validate_relative_path(model)?;
            if !declared_paths.contains(model.as_str()) {
                return Err(format!("El modelo de la pasada final {model} no esta declarado."));
            }
        }
    }
    Ok(())
}

fn validate_diarization_roles(
    config: &SpeechDiarizationConfig,
    declared_paths: &std::collections::HashSet<&str>,
) -> Result<(), String> {
    let SpeechDiarizationConfig::Pyannote {
        segmentation,
        embedding,
    } = config;
    if segmentation == embedding {
        return Err("Los modelos de segmentacion y embedding deben ser distintos.".to_string());
    }
    for path in [segmentation, embedding] {
        validate_relative_path(path)?;
        if !declared_paths.contains(path.as_str()) {
            return Err(format!("El rol de diarizacion {path} no esta declarado."));
        }
    }
    Ok(())
}

fn validate_asr_roles(
    config: &SpeechAsrConfig,
    declared_paths: &std::collections::HashSet<&str>,
) -> Result<(), String> {
    let SpeechAsrConfig::WhisperGgml { model, vad } = config;
    let mut unique_roles = std::collections::HashSet::new();
    for path in [model, vad] {
        validate_relative_path(path)?;
        if !declared_paths.contains(path.as_str()) {
            return Err(format!(
                "El rol ASR {path} no corresponde a un archivo declarado."
            ));
        }
        if !unique_roles.insert(path.as_str()) {
            return Err("Los roles del modelo ASR deben usar archivos distintos.".to_string());
        }
    }
    Ok(())
}

fn validate_identifier(value: &str, label: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 80
        || !value.bytes().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, b'-' | b'_' | b'.')
        })
    {
        return Err(format!("El identificador de {label} no es valido."));
    }
    Ok(())
}

fn validate_relative_path(value: &str) -> Result<(), String> {
    let path = Path::new(value);
    if value.is_empty()
        || value.len() > 240
        || path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err("El manifiesto contiene una ruta de modelo no segura.".to_string());
    }
    Ok(())
}

// Android loads only the profiles it extracted and verified itself.
#[cfg_attr(target_os = "android", allow(dead_code))]
fn inspect_profile(
    root: &Path,
    profile: &SpeechModelProfile,
) -> Result<SpeechModelProfileStatusDto, String> {
    inspect_profile_with_hashes(root, profile, true)
}

fn inspect_profile_with_hashes(
    root: &Path,
    profile: &SpeechModelProfile,
    verify_hashes: bool,
) -> Result<SpeechModelProfileStatusDto, String> {
    let profile_root = root.join(&profile.profile_id);
    let files = profile
        .files
        .iter()
        .map(|model_file| inspect_file(&profile_root, model_file, verify_hashes))
        .collect::<Result<Vec<_>, _>>()?;
    let ready = files.iter().all(|file| file.valid);
    Ok(SpeechModelProfileStatusDto {
        profile_id: profile.profile_id.clone(),
        language: profile.language.clone(),
        ready,
        asr_ready: ready && profile.asr.is_some(),
        diarization_ready: ready && profile.diarization.is_some(),
        files,
    })
}

fn inspect_file(
    root: &Path,
    model_file: &SpeechModelFile,
    verify_hash: bool,
) -> Result<SpeechModelFileStatusDto, String> {
    let path = root.join(&model_file.relative_path);
    let metadata = match path.symlink_metadata() {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => metadata,
        Ok(_) | Err(_) => {
            return Ok(file_status(model_file, false, false));
        }
    };
    let canonical_root = fs::canonicalize(root)
        .map_err(|error| format!("No se pudo validar el directorio del perfil de voz: {error}"))?;
    let canonical_path = fs::canonicalize(&path)
        .map_err(|error| format!("No se pudo validar la ruta de un modelo de voz: {error}"))?;
    if !canonical_path.starts_with(&canonical_root) {
        return Err("Un modelo de voz resuelve fuera de su perfil autorizado.".to_string());
    }
    if metadata.len() != model_file.bytes {
        return Ok(file_status(model_file, true, false));
    }
    if !verify_hash {
        return Ok(file_status(model_file, true, true));
    }
    let actual_sha256 = hash_file(&path)?;
    Ok(file_status(
        model_file,
        true,
        actual_sha256.eq_ignore_ascii_case(&model_file.sha256),
    ))
}

fn resolve_verified_role_path(root: &Path, relative_path: &str) -> Result<PathBuf, String> {
    let canonical_root = fs::canonicalize(root)
        .map_err(|error| format!("No se pudo validar el directorio del perfil de voz: {error}"))?;
    let path = root.join(relative_path);
    let metadata = path
        .symlink_metadata()
        .map_err(|_| "Falta un archivo requerido por el modelo ASR.".to_string())?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err("Un archivo requerido por el modelo ASR no es regular.".to_string());
    }
    let canonical_path = fs::canonicalize(path)
        .map_err(|error| format!("No se pudo validar un archivo del modelo ASR: {error}"))?;
    if !canonical_path.starts_with(canonical_root) {
        return Err("Un archivo del modelo ASR resuelve fuera de su perfil.".to_string());
    }
    Ok(canonical_path)
}

fn file_status(
    model_file: &SpeechModelFile,
    installed: bool,
    valid: bool,
) -> SpeechModelFileStatusDto {
    SpeechModelFileStatusDto {
        relative_path: model_file.relative_path.clone(),
        expected_bytes: model_file.bytes,
        installed,
        valid,
    }
}

fn hash_file(path: &PathBuf) -> Result<String, String> {
    let metadata = path
        .metadata()
        .map_err(|error| format!("No se pudo inspeccionar un modelo de voz: {error}"))?;
    let modified = metadata.modified().ok();
    let cache = MODEL_HASH_CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    if let Ok(cache) = cache.lock() {
        if let Some(cached) = cache.get(path) {
            if cached.bytes == metadata.len() && cached.modified == modified {
                return Ok(cached.sha256.clone());
            }
        }
    }
    // Hundreds of megabytes: read on a thread of its own with low priority,
    // so the threads that answer the interface keep the CPU.
    let digest = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("notia-model-hash".into())
            .spawn_scoped(scope, || {
                crate::host::threads::lower_priority();
                sha256_of(path)
            })
            .map_err(|error| format!("No se pudo validar un modelo de voz: {error}"))?
            .join()
            .map_err(|_| "No se pudo validar un modelo de voz.".to_string())?
    })?;
    let sha256 = digest;
    if let Ok(mut cache) = cache.lock() {
        cache.insert(
            path.clone(),
            CachedModelHash {
                bytes: metadata.len(),
                modified,
                sha256: sha256.clone(),
            },
        );
    }
    Ok(sha256)
}

fn sha256_of(path: &PathBuf) -> Result<String, String> {
    let file = File::open(path).map_err(|error| format!("No se pudo abrir un modelo de voz: {error}"))?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|error| format!("No se pudo validar un modelo de voz: {error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::{inspect_manifest, inspect_manifest_metadata};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_root() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "notia-speech-model-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("valid clock")
                .as_nanos()
        ))
    }

    #[test]
    fn each_profile_uses_the_first_root_that_holds_all_its_files() {
        let profile: super::SpeechModelProfile = serde_json::from_str(r#"{"profileId":"es-test","language":"es","files":[{"relativePath":"model.onnx","bytes":3,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}]}"#).expect("valid profile");
        let base = temporary_root();
        let private = base.join("private");
        let bundled = base.join("bundled");
        fs::create_dir_all(bundled.join("es-test")).expect("create bundled profile");
        fs::write(bundled.join("es-test").join("model.onnx"), b"abc").expect("write model");
        let roots = [private.clone(), bundled.clone()];
        assert_eq!(super::profile_models_root(&roots, &profile), bundled.as_path());

        fs::create_dir_all(private.join("es-test")).expect("create private profile");
        fs::write(private.join("es-test").join("model.onnx"), b"abc").expect("write model");
        assert_eq!(super::profile_models_root(&roots, &profile), private.as_path());

        let missing = [base.join("a"), base.join("b")];
        assert_eq!(super::profile_models_root(&missing, &profile), missing[1].as_path());
        fs::remove_dir_all(base).expect("remove test roots");
    }

    #[test]
    fn rejects_path_traversal() {
        let manifest = r#"{"schemaVersion":1,"profiles":[{"profileId":"es","language":"es","files":[{"relativePath":"../model.onnx","bytes":3,"sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}]}]}"#;
        assert!(inspect_manifest(manifest, &temporary_root()).is_err());
    }

    #[test]
    fn verifies_size_and_sha256() {
        let root = temporary_root();
        let profile_root = root.join("es-test");
        fs::create_dir_all(&profile_root).expect("create test model directory");
        fs::write(profile_root.join("model.onnx"), b"abc").expect("write test model");
        let manifest = r#"{"schemaVersion":1,"profiles":[{"profileId":"es-test","language":"es","files":[{"relativePath":"model.onnx","bytes":3,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}]}]}"#;
        let status = inspect_manifest(manifest, &root).expect("inspect valid manifest");
        assert!(status.profiles[0].ready);
        fs::remove_dir_all(root).expect("remove test model directory");
    }

    #[test]
    fn metadata_inspection_does_not_hash_large_models() {
        let root = temporary_root();
        let profile_root = root.join("es-test");
        std::fs::create_dir_all(&profile_root).expect("create profile");
        std::fs::write(profile_root.join("model.onnx"), b"xyz").expect("write model");
        let manifest = r#"{"schemaVersion":1,"profiles":[{"profileId":"es-test","language":"es","files":[{"relativePath":"model.onnx","bytes":3,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}]}]}"#;

        let metadata =
            inspect_manifest_metadata(manifest, &[root.clone()]).expect("inspect metadata");
        let verified = inspect_manifest(manifest, &root).expect("inspect hashes");

        assert!(metadata.profiles[0].ready);
        assert!(!verified.profiles[0].ready);
    }

    #[test]
    fn marks_missing_files_without_creating_directories() {
        let root = temporary_root();
        let manifest = r#"{"schemaVersion":1,"profiles":[{"profileId":"es-test","language":"es","files":[{"relativePath":"model.onnx","bytes":3,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}]}]}"#;
        let status = inspect_manifest(manifest, &root).expect("inspect missing model");
        assert!(!status.profiles[0].ready);
        assert!(!root.exists());
    }

    #[test]
    fn rejects_asr_roles_that_are_not_declared_files() {
        let manifest = r#"{"schemaVersion":1,"profiles":[{"profileId":"es-test","language":"es","asr":{"type":"whisperGgml","model":"model.bin","vad":"silero_vad.onnx"},"files":[{"relativePath":"model.bin","bytes":3,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}]}]}"#;
        assert!(inspect_manifest(manifest, &temporary_root()).is_err());
    }

    #[test]
    fn accepts_declared_whisper_roles() {
        let manifest = r#"{"schemaVersion":1,"profiles":[{"profileId":"es-test","language":"es","asr":{"type":"whisperGgml","model":"model.bin","vad":"silero_vad.onnx"},"files":[{"relativePath":"model.bin","bytes":3,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"},{"relativePath":"silero_vad.onnx","bytes":3,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}]}]}"#;
        let status = inspect_manifest(manifest, &temporary_root()).expect("valid ASR roles");
        assert!(!status.profiles[0].ready);
    }

    #[test]
    fn removes_only_the_folders_of_undeclared_profiles() {
        let manifest: super::SpeechModelManifest = serde_json::from_str(r#"{"schemaVersion":1,"profiles":[{"profileId":"es-test","language":"es","files":[{"relativePath":"model.onnx","bytes":3,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}]}]}"#).expect("valid manifest");
        let root = temporary_root();
        fs::create_dir_all(root.join("es-test")).expect("create declared profile");
        fs::create_dir_all(root.join("old-profile").join("nested")).expect("create undeclared profile");
        fs::write(root.join("old-profile").join("encoder.onnx"), b"abc").expect("write old model");
        fs::write(root.join("notes.txt"), b"abc").expect("write loose file");
        super::remove_undeclared_profiles(&root, &manifest);
        assert!(root.join("es-test").is_dir());
        assert!(!root.join("old-profile").exists());
        assert!(root.join("notes.txt").is_file());
        // A missing folder is not an error.
        super::remove_undeclared_profiles(&root.join("missing"), &manifest);
        fs::remove_dir_all(root).expect("remove test root");
    }

    #[test]
    fn the_bundled_manifest_declares_the_whisper_profile() {
        let manifest = super::parse_manifest().expect("bundled manifest is valid");
        let whisper = manifest
            .profiles
            .iter()
            .find(|profile| profile.profile_id == super::WHISPER_PROFILE_ID)
            .expect("Whisper profile");
        assert!(matches!(whisper.asr, Some(super::SpeechAsrConfig::WhisperGgml { .. })));
    }
}

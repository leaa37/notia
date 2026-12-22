// Only the window build (feature `app`) prepares bundles and Android sources.
#![cfg_attr(not(feature = "app"), allow(dead_code))]

fn main() {
    // The headless-only build (`--no-default-features`) bundles no window,
    // no Android project and no speech models.
    #[cfg(feature = "app")]
    {
        validate_bundled_speech_models();
        prepare_android_speech_runtime();
        prepare_android_directory_picker_plugin();
        prepare_android_database_plugin();
        prepare_android_continuity_plugin();
        prepare_android_biometric_plugin();
        prepare_android_location_plugin();
        prepare_android_backend_process();
        tauri_build::build()
    }
}

fn prepare_android_directory_picker_plugin() {
    if std::env::var_os("CARGO_CFG_TARGET_OS").as_deref() != Some(std::ffi::OsStr::new("android")) {
        return;
    }
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .expect("CARGO_MANIFEST_DIR is required");
    let source = manifest_dir
        .join("resources")
        .join("directory-picker")
        .join("android")
        .join("DirectoryPickerPlugin.kt");
    let destination = manifest_dir
        .join("gen/android/app/src/main/java/com/gabriel/notia/DirectoryPickerPlugin.kt");
    println!("cargo:rerun-if-changed={}", source.display());
    let parent = destination
        .parent()
        .expect("Android directory picker destination has a parent");
    std::fs::create_dir_all(parent).expect("failed to create Android directory picker directory");
    std::fs::copy(source, destination).expect("failed to install Android directory picker source");
}

fn prepare_android_database_plugin() {
    if std::env::var_os("CARGO_CFG_TARGET_OS").as_deref() != Some(std::ffi::OsStr::new("android")) {
        return;
    }
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .expect("CARGO_MANIFEST_DIR is required");
    let source = manifest_dir
        .join("resources")
        .join("database")
        .join("android")
        .join("LibraryDatabasePlugin.kt");
    let destination = manifest_dir
        .join("gen")
        .join("android")
        .join("app")
        .join("src")
        .join("main")
        .join("java")
        .join("com")
        .join("gabriel")
        .join("notia")
        .join("LibraryDatabasePlugin.kt");
    println!("cargo:rerun-if-changed={}", source.display());
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)
            .expect("failed to create Android database plugin directory");
    }
    std::fs::copy(source, destination).expect("failed to install Android database plugin source");
}

fn prepare_android_continuity_plugin() {
    if std::env::var_os("CARGO_CFG_TARGET_OS").as_deref() != Some(std::ffi::OsStr::new("android")) {
        return;
    }
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .expect("CARGO_MANIFEST_DIR is required");
    let source = manifest_dir
        .join("resources")
        .join("continuity")
        .join("android")
        .join("ContinuityPlugin.kt");
    let destination = manifest_dir
        .join("gen")
        .join("android")
        .join("app")
        .join("src")
        .join("main")
        .join("java")
        .join("com")
        .join("gabriel")
        .join("notia")
        .join("ContinuityPlugin.kt");
    println!("cargo:rerun-if-changed={}", source.display());
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)
            .expect("failed to create Android continuity plugin directory");
    }
    std::fs::copy(source, destination).expect("failed to install Android continuity plugin source");
}

fn prepare_android_biometric_plugin() {
    if std::env::var_os("CARGO_CFG_TARGET_OS").as_deref() != Some(std::ffi::OsStr::new("android")) {
        return;
    }
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .expect("CARGO_MANIFEST_DIR is required");
    let source = manifest_dir
        .join("resources")
        .join("biometric")
        .join("android")
        .join("BiometricPlugin.kt");
    let destination = manifest_dir
        .join("gen/android/app/src/main/java/com/gabriel/notia/BiometricPlugin.kt");
    println!("cargo:rerun-if-changed={}", source.display());
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).expect("failed to create Android biometric plugin directory");
    }
    std::fs::copy(source, destination).expect("failed to install Android biometric plugin source");
}

/// «Compartir la ubicación de este dispositivo»: the plugin that reads the
/// position and the permissions it needs (in use and «todo el tiempo»).
fn prepare_android_location_plugin() {
    if std::env::var_os("CARGO_CFG_TARGET_OS").as_deref() != Some(std::ffi::OsStr::new("android")) {
        return;
    }
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .expect("CARGO_MANIFEST_DIR is required");
    let source = manifest_dir.join("resources/location/android/LocationPlugin.kt");
    let app = manifest_dir.join("gen/android/app");
    let destination = app.join("src/main/java/com/gabriel/notia/LocationPlugin.kt");
    println!("cargo:rerun-if-changed={}", source.display());
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).expect("failed to create Android location plugin directory");
    }
    std::fs::copy(source, destination).expect("failed to install Android location plugin source");

    let manifest_path = app.join("src/main/AndroidManifest.xml");
    if let Ok(contents) = std::fs::read_to_string(&manifest_path) {
        let mut updated = contents.clone();
        for permission in [
            "android.permission.ACCESS_COARSE_LOCATION",
            "android.permission.ACCESS_FINE_LOCATION",
            "android.permission.ACCESS_BACKGROUND_LOCATION",
        ] {
            let quoted = format!("\"{permission}\"");
            if updated.contains(&quoted) {
                continue;
            }
            if let Some(start) = updated.find("<manifest") {
                if let Some(relative_end) = updated[start..].find('>') {
                    updated.insert_str(start + relative_end + 1, &format!("\n    <uses-permission android:name={quoted} />"));
                }
            }
        }
        if updated != contents {
            std::fs::write(&manifest_path, updated).expect("failed to add the location permissions to the Android manifest");
        }
    }
}

/// «Backend en un proceso aparte»: the service of the process
/// `:notia_backend`, the activity that binds it, the network configuration
/// that lets the WebView reach it on 127.0.0.1 in release, the ProGuard
/// rules of its JNI entry points and Jackson to compile its bridge (Tauri
/// ships it at runtime).
fn prepare_android_backend_process() {
    if std::env::var_os("CARGO_CFG_TARGET_OS").as_deref() != Some(std::ffi::OsStr::new("android")) {
        return;
    }
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .expect("CARGO_MANIFEST_DIR is required");
    let source = manifest_dir.join("resources/backend-process/android");
    let app = manifest_dir.join("gen/android/app");
    let copies = [
        ("NotiaBackendProcess.kt", "src/main/java/com/gabriel/notia/NotiaBackendProcess.kt"),
        ("MainActivity.kt", "src/main/java/com/gabriel/notia/MainActivity.kt"),
        ("network_security_config.xml", "src/main/res/xml/network_security_config.xml"),
        ("network_security_config_debug.xml", "src/debug/res/xml/network_security_config.xml"),
        ("proguard-notia-backend.pro", "proguard-notia-backend.pro"),
    ];
    for (from, to) in copies {
        let from = source.join(from);
        let to = app.join(to);
        println!("cargo:rerun-if-changed={}", from.display());
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).expect("failed to create an Android backend process directory");
        }
        std::fs::copy(&from, &to).expect("failed to install an Android backend process file");
    }

    let manifest_path = app.join("src/main/AndroidManifest.xml");
    if let Ok(contents) = std::fs::read_to_string(&manifest_path) {
        let mut updated = contents.clone();
        if !updated.contains("android:networkSecurityConfig") {
            if let Some(start) = updated.find("<application") {
                updated.insert_str(start + "<application".len(), "\n        android:networkSecurityConfig=\"@xml/network_security_config\"");
            }
        }
        if !updated.contains("NotiaBackendService") {
            let service = "\n        <service\n            android:name=\".NotiaBackendService\"\n            android:process=\":notia_backend\"\n            android:exported=\"false\"\n            android:foregroundServiceType=\"microphone|dataSync\" />";
            if let Some(end) = updated.find("</application>") {
                updated.insert_str(end, service);
            }
        }
        if updated != contents {
            std::fs::write(&manifest_path, updated).expect("failed to declare the Android backend process");
        }
    }

    // Jackson to compile the bridge (Tauri ships it); WorkManager for the
    // periodic sync of the backend's process.
    let gradle_path = app.join("build.gradle.kts");
    if let Ok(contents) = std::fs::read_to_string(&gradle_path) {
        let mut updated = contents.clone();
        for dependency in [
            "compileOnly(\"com.fasterxml.jackson.core:jackson-databind:2.15.3\")",
            "implementation(\"androidx.work:work-runtime-ktx:2.10.0\")",
        ] {
            if !updated.contains(dependency) {
                if let Some(start) = updated.find("dependencies {") {
                    updated.insert_str(start + "dependencies {".len(), &format!("\n    {dependency}"));
                }
            }
        }
        if updated != contents {
            std::fs::write(&gradle_path, updated).expect("failed to add the backend process dependencies to the Android build");
        }
    }
}

/// Los modelos base se distribuyen dentro del bundle de la aplicación. Fallar
/// durante el build evita generar un APK/EXE que luego pida una instalación
/// manual en AppData.
fn validate_bundled_speech_models() {
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .expect("CARGO_MANIFEST_DIR is required");
    let models = manifest_dir.join("resources").join("speech").join("models");
    let whisper = models.join("whisper-large-v3-turbo");
    let required = [
        whisper.join("ggml-large-v3-turbo-q8_0.bin"),
        whisper.join("silero_vad.onnx"),
        models
            .join("speaker-diarization-v2")
            .join("segmentation.onnx"),
        models.join("speaker-diarization-v2").join("embedding.onnx"),
    ];
    // Only Windows bundles Whisper large-v3: the final pass runs on its GPU.
    let windows = std::env::var_os("CARGO_CFG_TARGET_OS").as_deref() == Some(std::ffi::OsStr::new("windows"));
    let final_pass = windows.then(|| models.join("whisper-large-v3").join("ggml-large-v3-q5_0.bin"));
    for path in required.into_iter().chain(final_pass) {
        if !path.is_file() {
            panic!(
                "missing bundled speech model: {}. Run scripts/install-speech.sh.",
                path.display()
            );
        }
        println!("cargo:rerun-if-changed={}", path.display());
    }
}

fn prepare_android_speech_runtime() {
    if std::env::var_os("CARGO_CFG_TARGET_OS").as_deref() != Some(std::ffi::OsStr::new("android")) {
        return;
    }
    let manifest_dir = match std::env::var_os("CARGO_MANIFEST_DIR") {
        Some(value) => std::path::PathBuf::from(value),
        None => return,
    };
    let generated_app = manifest_dir.join("gen").join("android").join("app");
    let kotlin_source = manifest_dir
        .join("resources")
        .join("speech")
        .join("android")
        .join("SpeechPermissionPlugin.kt");
    let kotlin_destination = generated_app
        .join("src")
        .join("main")
        .join("java")
        .join("com")
        .join("gabriel")
        .join("notia")
        .join("SpeechPermissionPlugin.kt");
    if kotlin_source.is_file() {
        if let Some(parent) = kotlin_destination.parent() {
            std::fs::create_dir_all(parent)
                .expect("failed to create the Android speech plugin source directory");
        }
        std::fs::copy(&kotlin_source, &kotlin_destination)
            .expect("failed to install the Android speech permission plugin source");
    }
    let manifest_path = generated_app
        .join("src")
        .join("main")
        .join("AndroidManifest.xml");
    if let Ok(contents) = std::fs::read_to_string(&manifest_path) {
        let mut updated = contents.clone();
        let permissions = [
            "\n    <uses-permission android:name=\"android.permission.RECORD_AUDIO\" />",
            "\n    <uses-permission android:name=\"android.permission.FOREGROUND_SERVICE\" />",
            "\n    <uses-permission android:name=\"android.permission.FOREGROUND_SERVICE_MICROPHONE\" />",
            "\n    <uses-permission android:name=\"android.permission.FOREGROUND_SERVICE_DATA_SYNC\" />",
            "\n    <uses-permission android:name=\"android.permission.POST_NOTIFICATIONS\" />",
            // ColdPass unlocks with the fingerprint (BiometricPlugin).
            "\n    <uses-permission android:name=\"android.permission.USE_BIOMETRIC\" />",
            // The continuity plugin learns when the network comes and goes.
            "\n    <uses-permission android:name=\"android.permission.ACCESS_NETWORK_STATE\" />",
        ];
        for permission_tag in permissions {
            let permission_name = permission_tag
                .replace("\n    <uses-permission android:name=\"", "")
                .replace("\" />", "");
            if !updated.contains(&permission_name) {
                if let Some(manifest_start) = updated.find("<manifest") {
                    if let Some(relative_end) = updated[manifest_start..].find('>') {
                        updated.insert_str(manifest_start + relative_end + 1, permission_tag);
                    }
                }
            }
        }
        let service_declaration = "\n        <service\n            android:name=\".ContinuityPlugin$ContinuityService\"\n            android:exported=\"false\"\n            android:foregroundServiceType=\"microphone|dataSync\" />";
        if !updated.contains("ContinuityService") {
            if let Some(application_start) = updated.find("</application>") {
                updated.insert_str(application_start, service_declaration);
            }
        }
        if updated != contents {
            std::fs::write(&manifest_path, updated)
                .expect("failed to add continuity permissions to the generated Android manifest");
        }
    }
    let source_dir = manifest_dir
        .join("resources")
        .join("speech")
        .join("runtime")
        .join("android-arm64-v8a");
    if source_dir.is_dir() {
        let destination_dir = generated_app
            .join("src")
            .join("main")
            .join("jniLibs")
            .join("arm64-v8a");
        std::fs::create_dir_all(&destination_dir)
            .expect("failed to create the Android speech native library directory");
        if let Ok(entries) = std::fs::read_dir(source_dir) {
            for entry in entries.flatten() {
                let source = entry.path();
                if source.is_file()
                    && source.extension().and_then(|value| value.to_str()) == Some("so")
                {
                    if let Some(file_name) = source.file_name() {
                        std::fs::copy(&source, destination_dir.join(file_name))
                            .expect("failed to copy an Android sherpa-onnx library");
                    }
                }
            }
        }
    }
    // whisper.cpp: the bridge and its ggml backends, loaded by library name.
    let whisper_runtime_dir = manifest_dir
        .join("resources")
        .join("whisper")
        .join("runtime")
        .join("android-arm64-v8a");
    if !whisper_runtime_dir.join("libnotia_whisper.so").is_file() {
        panic!(
            "missing Android whisper.cpp runtime in {}. Run scripts/build-whisper-runtime.ps1 -Platform android.",
            whisper_runtime_dir.display()
        );
    }
    let destination_dir = generated_app
        .join("src")
        .join("main")
        .join("jniLibs")
        .join("arm64-v8a");
    std::fs::create_dir_all(&destination_dir)
        .expect("failed to create the Android whisper.cpp native library directory");
    for entry in std::fs::read_dir(&whisper_runtime_dir).expect("failed to list Android whisper.cpp libraries") {
        let source = entry.expect("failed to read Android whisper.cpp library entry").path();
        if source.extension().and_then(|value| value.to_str()) == Some("so") {
            let file_name = source.file_name().expect("whisper.cpp library without filename");
            println!("cargo:rerun-if-changed={}", source.display());
            std::fs::copy(&source, destination_dir.join(file_name))
                .expect("failed to copy an Android whisper.cpp library");
        }
    }
    let qwen_runtime_dir = manifest_dir
        .join("resources")
        .join("qwen3-tts")
        .join("runtime")
        .join("android-arm64-v8a");
    if qwen_runtime_dir.is_dir() {
        let destination_dir = generated_app
            .join("src")
            .join("main")
            .join("jniLibs")
            .join("arm64-v8a");
        std::fs::create_dir_all(&destination_dir)
            .expect("failed to create the Android Qwen3-TTS native library directory");
        for entry in
            std::fs::read_dir(qwen_runtime_dir).expect("failed to list Android Qwen3-TTS libraries")
        {
            let source = entry
                .expect("failed to read Android Qwen3-TTS library entry")
                .path();
            if source.extension().and_then(|value| value.to_str()) == Some("so") {
                let file_name = source
                    .file_name()
                    .expect("Qwen3-TTS library without filename");
                std::fs::copy(&source, destination_dir.join(file_name))
                    .expect("failed to copy an Android Qwen3-TTS library");
            }
        }
    }
}

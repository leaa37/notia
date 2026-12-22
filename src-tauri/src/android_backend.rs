//! The backend's own Android process (`:notia_backend`), when «Backend en
//! un proceso aparte» is on (see `notia_app::server::android_process`).
//!
//! `NotiaBackendService` (Kotlin) loads this library in that process and
//! calls `nativeStart` once: the application starts there without Tauri and
//! serves the window on 127.0.0.1. Rust reaches the Kotlin plugins through
//! `NotiaBackendBridge.call` and they answer channels through
//! `NotiaBackendBridge.nativeChannelSend`. JSON travels as text both ways;
//! no URI, path or content is logged.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::sys::{jlong, jstring};
use jni::{JNIEnv, JavaVM};
use notia_app::host::ipc::{ChannelCallback, InvokeResponseBody};
use serde_json::Value;

/// Where Tauri says the bundled resources are on Android (`getResourcesDir`).
const ANDROID_RESOURCES: &str = "asset://localhost/";
const BRIDGE_CLASS: &str = "com/gabriel/notia/NotiaBackendBridge";
const CHANNEL_PREFIX: &str = "__CHANNEL__:";

struct Bridge {
    vm: JavaVM,
    /// `NotiaBackendBridge`, found on the Java thread that started the
    /// backend: threads attached from Rust only see the system's classes.
    class: GlobalRef,
    /// The service's application context, kept for `ndk_context`.
    _context: GlobalRef,
}

static BRIDGE: OnceLock<Bridge> = OnceLock::new();

/// `NotiaBackendService.nativeStart(context, dataDir)`: starts the backend
/// of this process once. `null` when it runs (or already ran); otherwise
/// what went wrong, for the service to log before stopping.
#[no_mangle]
pub extern "system" fn Java_com_gabriel_notia_NotiaBackendService_nativeStart<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    context: JObject<'local>,
    data_dir: JString<'local>,
) -> jstring {
    let started = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| start(&mut env, &context, &data_dir)));
    let failure = match started {
        Ok(Ok(())) => return std::ptr::null_mut(),
        Ok(Err(message)) => message,
        Err(_) => "El backend falló al iniciar.".to_string(),
    };
    env.new_string(failure).map(JString::into_raw).unwrap_or(std::ptr::null_mut())
}

fn start(env: &mut JNIEnv, context: &JObject, data_dir: &JString) -> Result<(), String> {
    notia_app::diagnostics::init_logging();
    if BRIDGE.get().is_some() {
        // The service was created again in a process that kept the backend.
        return Ok(());
    }
    let jni_error = |_| "No se pudo preparar el puente nativo.".to_string();
    let data_dir: String = env.get_string(data_dir).map_err(jni_error)?.into();
    let vm = env.get_java_vm().map_err(jni_error)?;
    let context = env.new_global_ref(context).map_err(jni_error)?;
    let class = env.find_class(BRIDGE_CLASS).map_err(jni_error)?;
    let class = env.new_global_ref(class).map_err(jni_error)?;
    // cpal and the other crates that ask Android for its context find it
    // here, as tao sets it in the window's process.
    // SAFETY: the VM and the global reference stay alive for the process.
    unsafe {
        ndk_context::initialize_android_context(vm.get_java_vm_pointer().cast(), context.as_obj().as_raw().cast());
    }
    if BRIDGE.set(Bridge { vm, class, _context: context }).is_err() {
        return Ok(());
    }
    notia_app::host::ipc::set_channel_factory(Box::new(open_channel));
    std::thread::Builder::new()
        .name("notia-backend-process".into())
        .spawn(move || {
            let served = notia_app::server::android_process::serve(PathBuf::from(data_dir), Some(PathBuf::from(ANDROID_RESOURCES)), Arc::new(JniCalls));
            let reason = served.err();
            if let Some(reason) = &reason {
                log::error!("[notia:process] the backend stopped: {reason}");
            } else {
                log::info!("[notia:process] the backend was asked to stop");
            }
            notify_stopped(reason.as_deref());
        })
        .map(|_| ())
        .map_err(|_| "No se pudo iniciar el backend.".to_string())
}

/// The Kotlin plugins of this process, through `NotiaBackendBridge.call`.
struct JniCalls;

impl notia_app::server::android_process::NativeCalls for JniCalls {
    fn call(&self, class: &str, command: &str, payload: Value) -> Result<Value, String> {
        let bridge = BRIDGE.get().ok_or_else(|| "El puente nativo no está listo.".to_string())?;
        let mut env = bridge.vm.attach_current_thread_permanently().map_err(|_| "No se pudo usar el puente nativo.".to_string())?;
        let args = payload.to_string();
        // Each call frees its local references: pool threads stay attached.
        let reply = env.with_local_frame(8, |env| -> Result<String, jni::errors::Error> {
            let plugin = env.new_string(class)?;
            let command = env.new_string(command)?;
            let args = env.new_string(&args)?;
            let class: &JClass = bridge.class.as_obj().into();
            let answer = env
                .call_static_method(
                    class,
                    "call",
                    "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                    &[JValue::Object(&plugin), JValue::Object(&command), JValue::Object(&args)],
                )?
                .l()?;
            let answer = JString::from(answer);
            let text: String = env.get_string(&answer)?.into();
            Ok(text)
        });
        let reply = match reply {
            Ok(reply) => reply,
            Err(_) => {
                if env.exception_check().unwrap_or(false) {
                    let _ = env.exception_clear();
                }
                return Err(format!("La llamada nativa {command} falló."));
            }
        };
        envelope(&reply)
    }
}

/// `{ "ok": true, "data": … }` or `{ "ok": false, "error": "…" }`.
fn envelope(reply: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(reply).map_err(|_| "Respuesta nativa inválida.".to_string())?;
    if value["ok"].as_bool() == Some(true) {
        Ok(value.get("data").cloned().unwrap_or(Value::Null))
    } else {
        Err(value["error"].as_str().unwrap_or("La llamada nativa falló.").to_string())
    }
}

fn notify_stopped(reason: Option<&str>) {
    let Some(bridge) = BRIDGE.get() else { return };
    let Ok(mut env) = bridge.vm.attach_current_thread_permanently() else { return };
    let _ = env.with_local_frame(4, |env| -> Result<(), jni::errors::Error> {
        let reason = match reason {
            Some(reason) => JObject::from(env.new_string(reason)?),
            None => JObject::null(),
        };
        let class: &JClass = bridge.class.as_obj().into();
        env.call_static_method(class, "stopped", "(Ljava/lang/String;)V", &[JValue::Object(&reason)])?;
        Ok(())
    });
}

/// `NotiaBackendBridge.nativeSyncOnce()`: one sync for Android's periodic
/// work (`NotiaSyncWorker`), on the worker's thread; whether it finished.
#[no_mangle]
pub extern "system" fn Java_com_gabriel_notia_NotiaBackendBridge_nativeSyncOnce<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jni::sys::jboolean {
    let finished = std::panic::catch_unwind(notia_app::server::android_process::sync_once).unwrap_or(false);
    jni::sys::jboolean::from(finished)
}

// ---------- Channels the plugins answer through ----------

type Channels = HashMap<u64, Arc<ChannelCallback>>;

fn channels() -> &'static Mutex<Channels> {
    static CHANNELS: OnceLock<Mutex<Channels>> = OnceLock::new();
    CHANNELS.get_or_init(Default::default)
}

/// Removes its channel when the application lets it go.
struct ChannelGuard(u64);

impl Drop for ChannelGuard {
    fn drop(&mut self) {
        channels().lock().unwrap_or_else(|error| error.into_inner()).remove(&self.0);
    }
}

/// A channel identified as Tauri identifies them (`__CHANNEL__:<id>`), so
/// the plugins read it unchanged.
fn open_channel(callback: ChannelCallback) -> (Value, Arc<dyn std::any::Any + Send + Sync>) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    channels().lock().unwrap_or_else(|error| error.into_inner()).insert(id, Arc::new(callback));
    (Value::String(format!("{CHANNEL_PREFIX}{id}")), Arc::new(ChannelGuard(id)))
}

/// `NotiaBackendBridge.nativeChannelSend(id, data)`: a message of a plugin.
#[no_mangle]
pub extern "system" fn Java_com_gabriel_notia_NotiaBackendBridge_nativeChannelSend<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    id: jlong,
    data: JString<'local>,
) {
    let Ok(text) = env.get_string(&data).map(String::from) else { return };
    let callback = channels().lock().unwrap_or_else(|error| error.into_inner()).get(&(id as u64)).cloned();
    if let Some(callback) = callback {
        if callback(InvokeResponseBody::Json(text)).is_err() {
            log::warn!("[notia:process] a channel message was rejected");
        }
    }
}

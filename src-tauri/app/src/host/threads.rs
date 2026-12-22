//! Priority of the threads that work in the background.

/// Lowers the priority of the calling thread, so background work (the sync
/// of a copy, speech recognition, hashing models) never takes the CPU from
/// the threads that answer the interface. Best effort: a system that refuses
/// leaves the thread as it was.
pub fn lower_priority() {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: plain system calls on the calling thread's own id.
    unsafe {
        let thread = libc::gettid();
        let _ = libc::setpriority(libc::PRIO_PROCESS as _, thread as libc::id_t, BACKGROUND_NICE);
    }
    #[cfg(target_os = "windows")]
    // SAFETY: the pseudo handle of the current thread needs no closing.
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

/// Lowers the priority of this whole process, for a worker process that only
/// does background work (`notia --worker diarize`). On Linux the threads it
/// creates afterwards inherit the calling thread's priority; on Windows the
/// priority class covers every thread.
pub fn lower_process_priority() {
    lower_priority();
    #[cfg(target_os = "windows")]
    // SAFETY: the pseudo handle of the current process needs no closing.
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentProcess, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS};
        let _ = SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
    }
}

/// How many threads heavy work (speech recognition, diarization, synthesis)
/// should use: the fast cores of the processor. On phones the efficiency
/// cores slow a split job down, since every step waits for the slowest
/// thread. Linux and Android tell them apart by their top frequency, Windows
/// by the efficiency class of each logical processor (Intel's hybrid chips).
/// When the system does not say, every core counts.
pub fn performance_cores() -> usize {
    let all = std::thread::available_parallelism().map_or(1, |count| count.get());
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Some(fast) = fast_core_count(&core_top_frequencies(all)) {
        return fast.min(all);
    }
    #[cfg(target_os = "windows")]
    if let Some(fast) = fast_core_count(&windows_efficiency_classes()) {
        return fast.min(all);
    }
    all
}

/// The efficiency class of each logical processor, as Windows reports its
/// CPU sets (`GetSystemCpuSetInformation`); a higher class is a faster core.
#[cfg(target_os = "windows")]
fn windows_efficiency_classes() -> Vec<u64> {
    use windows::Win32::System::SystemInformation::GetSystemCpuSetInformation;
    let mut needed = 0_u32;
    // SAFETY: a size query with no buffer.
    let _ = unsafe { GetSystemCpuSetInformation(None, 0, &mut needed, None, None) };
    if needed == 0 {
        return Vec::new();
    }
    // u64 words keep the entries aligned.
    let mut buffer = vec![0_u64; (needed as usize).div_ceil(8)];
    let mut returned = 0_u32;
    // SAFETY: the buffer holds `needed` bytes and outlives the call.
    let filled = unsafe { GetSystemCpuSetInformation(Some(buffer.as_mut_ptr().cast()), needed, &mut returned, None, None) };
    if !filled.as_bool() {
        return Vec::new();
    }
    // SAFETY: the u64 buffer is at least `returned` bytes long.
    let bytes = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), (returned as usize).min(buffer.len() * 8)) };
    cpu_set_efficiency_classes(bytes)
}

/// Reads the efficiency classes out of a `SYSTEM_CPU_SET_INFORMATION` list:
/// each entry starts with its size (u32) and type (u32, 0 = CPU set); the
/// class is the byte at offset 18. Entries that do not fit are ignored.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn cpu_set_efficiency_classes(bytes: &[u8]) -> Vec<u64> {
    const CLASS_OFFSET: usize = 18;
    let mut classes = Vec::new();
    let mut offset = 0;
    while offset + CLASS_OFFSET < bytes.len() {
        let word = |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
        let size = word(offset) as usize;
        if size <= CLASS_OFFSET || offset + size > bytes.len() {
            break;
        }
        if word(offset + 4) == 0 {
            classes.push(u64::from(bytes[offset + CLASS_OFFSET]));
        }
        offset += size;
    }
    classes
}

/// The top frequency of each core, as Linux publishes it.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn core_top_frequencies(cores: usize) -> Vec<u64> {
    (0..cores)
        .filter_map(|core| {
            std::fs::read_to_string(format!("/sys/devices/system/cpu/cpu{core}/cpufreq/cpuinfo_max_freq")).ok()
        })
        .filter_map(|text| text.trim().parse().ok())
        .collect()
}

/// The cores faster than the slowest cluster; every core when they are all
/// alike. `None` without a frequency to compare.
#[cfg_attr(not(any(target_os = "linux", target_os = "android", test)), allow(dead_code))]
fn fast_core_count(frequencies: &[u64]) -> Option<usize> {
    let slowest = *frequencies.iter().min()?;
    let fast = frequencies.iter().filter(|&&frequency| frequency > slowest).count();
    Some(if fast == 0 { frequencies.len() } else { fast })
}

/// Nice value of background threads: below the interface (0), above idle.
#[cfg(any(target_os = "linux", target_os = "android"))]
const BACKGROUND_NICE: libc::c_int = 10;

/// Guards of the thread model (`README-TECH`, «Modelo de hilos»): a thread
/// that sleeps in a loop or blocks on the async runtime holds an OS thread
/// doing nothing. The ones that exist are counted per file and may only
/// go down; a new one fails here and must use the async runtime (`interval`,
/// `.await`) or a wait that can be woken (`Condvar`, a channel).
#[cfg(test)]
mod tests {
    use super::fast_core_count;

    #[test]
    fn windows_cpu_sets_tell_the_efficiency_class() {
        // Two CPU sets of 32 bytes: a performance core (class 1) and an
        // efficiency core (class 0), then a truncated entry.
        let entry = |class: u8| {
            let mut bytes = vec![0_u8; 32];
            bytes[0..4].copy_from_slice(&32_u32.to_le_bytes());
            bytes[18] = class;
            bytes
        };
        let mut list = [entry(1), entry(0), entry(1)].concat();
        list.truncate(80);
        let classes = super::cpu_set_efficiency_classes(&list);
        assert_eq!(classes, vec![1, 0]);
        assert_eq!(fast_core_count(&classes), Some(1));
        assert!(super::cpu_set_efficiency_classes(&[0; 8]).is_empty());
    }

    #[test]
    fn the_efficiency_cores_are_left_out() {
        // 2 efficiency + 5 performance + 1 prime, like a Snapdragon 8 Gen 3.
        let phone = [2_265_600, 2_265_600, 3_148_800, 3_148_800, 3_148_800, 2_956_800, 2_956_800, 3_302_400];
        assert_eq!(fast_core_count(&phone), Some(6));
        assert_eq!(fast_core_count(&[3_000_000; 4]), Some(4));
        assert_eq!(fast_core_count(&[]), None);
    }
}

#[cfg(test)]
mod guards {
    use std::path::Path;

    /// `(file, thread::sleep, block_on)` allowed today.
    const ALLOWED: &[(&str, usize, usize)] = &[
        ("agenda_sync.rs", 0, 6),
        ("agent_autonomy.rs", 0, 2),
        ("agent_knowledge.rs", 1, 0),
        ("agent_scripts.rs", 1, 0),
        ("ai_chat.rs", 1, 0),
        ("ai_task_runner.rs", 2, 2),
        ("app_lifecycle.rs", 0, 1),
        ("backend_runtime.rs", 0, 4),
        ("backend_tauri.rs", 1, 0),
        ("filesystem/desktop.rs", 1, 0),
        ("gym.rs", 0, 1),
        ("host/async_runtime.rs", 0, 1),
        ("host_mirror.rs", 0, 1),
        ("image_generation.rs", 3, 1),
        ("library_graph.rs", 1, 0),
        ("mail_accounts.rs", 1, 0),
        ("mail_tools.rs", 0, 4),
        ("node_packages.rs", 1, 0),
        ("public_spaces.rs", 1, 0),
        ("public_spaces/server.rs", 1, 0),
        ("secret_clipboard.rs", 2, 0),
        // One sync per periodic work, on a thread the worker waits for.
        ("server/android_process.rs", 0, 1),
        ("server/api.rs", 0, 1),
        // Only after a failed `accept`, never while waiting.
        ("server/stop.rs", 1, 0),
        ("services/audio_devices.rs", 1, 0),
        ("services/bluetooth_service.rs", 2, 0),
        ("services/speech_audio.rs", 2, 0),
        ("services/speech_file.rs", 1, 0),
        ("services/speech_levels.rs", 1, 0),
        ("task_manager_publication.rs", 4, 0),
        ("task_manager_publication_source.rs", 1, 0),
        ("telegram_worker.rs", 5, 22),
        ("terminal.rs", 3, 0),
        ("weather.rs", 0, 1),
    ];

    fn count(directory: &Path, root: &Path, found: &mut Vec<(String, usize, usize)>) {
        let Ok(entries) = std::fs::read_dir(directory) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                count(&path, root, found);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                // Tests may wait as they like: only the code before them counts.
                let code = text.split("#[cfg(test)]\nmod ").next().unwrap_or_default();
                let sleeps = code.matches("thread::sleep(").count();
                let blocks = code.matches("block_on(").count();
                // This guard names what it counts.
                if sleeps + blocks > 0 && !path.ends_with("host/threads.rs") {
                    let name = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
                    found.push((name, sleeps, blocks));
                }
            }
        }
    }

    #[test]
    fn no_new_sleeping_or_blocking_threads() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        count(&root, &root, &mut found);
        let mut grown = Vec::new();
        for (file, sleeps, blocks) in &found {
            let allowed = ALLOWED.iter().find(|(name, _, _)| name == file).map_or((0, 0), |(_, sleeps, blocks)| (*sleeps, *blocks));
            if *sleeps > allowed.0 || *blocks > allowed.1 {
                grown.push(format!("{file}: thread::sleep {sleeps} (allowed {}), block_on {blocks} (allowed {})", allowed.0, allowed.1));
            }
        }
        assert!(grown.is_empty(), "new sleeping or blocking threads:\n{}", grown.join("\n"));
    }
}

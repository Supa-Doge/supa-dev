//! GPU/RAM detection and the local model recommendation shown in the model picker.
use serde_json::Value;
use std::sync::OnceLock;

const GIB: f64 = 1024. * 1024. * 1024.;
/// Memory left to the OS and other apps when experts spill into RAM.
const SYSTEM_RESERVE: f64 = 8. * GIB;

#[derive(Clone, Debug, Default)]
pub struct Hardware {
    pub gpu: Option<(String, f64)>,
    pub ram: f64,
}
static DETECTED: OnceLock<Hardware> = OnceLock::new();

/// Blocking: nvidia-smi can take a second; call once from a background thread.
pub fn detect() -> &'static Hardware {
    DETECTED.get_or_init(|| Hardware {
        gpu: nvidia(),
        ram: ram(),
    })
}
pub fn detected() -> Option<&'static Hardware> {
    DETECTED.get()
}
/// Like the loader, only NVIDIA GPU 0 counts: other GPUs run the model on CPU.
fn nvidia() -> Option<(String, f64)> {
    let output = crate::config::command(if cfg!(windows) {
        "nvidia-smi.exe"
    } else {
        "nvidia-smi"
    })
    .args([
        "--id=0",
        "--query-gpu=name,memory.total",
        "--format=csv,noheader,nounits",
    ])
    .output()
    .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let (name, mib) = text.lines().next()?.rsplit_once(',')?;
    let mib: f64 = mib.trim().parse().ok()?;
    Some((name.trim().to_string(), mib * 1024. * 1024.))
}
#[cfg(windows)]
fn ram() -> f64 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return 0.;
    }
    status.ullTotalPhys as f64
}
#[cfg(not(windows))]
fn ram() -> f64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| {
            let line = text.lines().find(|line| line.starts_with("MemTotal:"))?;
            line.split_whitespace().nth(1)?.parse::<f64>().ok()
        })
        .map_or(0., |kib| kib * 1024.)
}

/// Memory one model needs at `context` tokens: resident weights, KV cache and the loader's budget.
pub fn need(registry: &Value, model: &Value, context: f64) -> f64 {
    let mib = |key: &str| registry[key].as_f64().unwrap_or_default() * 1024. * 1024.;
    model["residentBytes"].as_f64().unwrap_or_default()
        + model["kvBytesPerToken"].as_f64().unwrap_or_default() * context
        + mib("computeBudgetMiB")
        + mib("vramReserveMiB")
}
/// The registry-order model that fits entirely in VRAM; otherwise the smallest MoE model whose
/// experts can spill into RAM; otherwise none. Returns the model id and a one-line reason.
pub fn recommend(registry: &Value, hardware: &Hardware, context: f64) -> (Option<String>, String) {
    let models: Vec<&Value> = registry["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|model| model["sha256"].is_string())
        .collect();
    let id = |model: &Value| model["id"].as_str().map(str::to_string);
    let vram = hardware.gpu.as_ref().map_or(0., |gpu| gpu.1);
    if let Some(model) = models
        .iter()
        .find(|model| need(registry, model, context) <= vram)
    {
        return (
            id(model),
            "целиком помещается в видеопамять — самый быстрый вариант".into(),
        );
    }
    let spill = models
        .iter()
        .filter(|model| model["expertLayers"].as_u64().unwrap_or_default() > 0)
        .filter(|model| need(registry, model, context) <= vram + hardware.ram - SYSTEM_RESERVE)
        .min_by(|a, b| need(registry, a, context).total_cmp(&need(registry, b, context)));
    match spill {
        Some(model) if vram > 0. => (
            id(model),
            "часть экспертов MoE останется в оперативной памяти".into(),
        ),
        Some(model) => (
            id(model),
            "без NVIDIA модель работает на CPU — заметно медленнее".into(),
        ),
        None => (
            None,
            "памяти мало для локальных моделей — лучше режим «Облако напрямую»".into(),
        ),
    }
}
/// «NVIDIA GeForce RTX 4090, 24 ГБ видеопамяти; ОЗУ 64 ГБ».
pub fn summary(hardware: &Hardware) -> String {
    let gb = |bytes: f64| format!("{:.0} ГБ", bytes / GIB);
    match &hardware.gpu {
        Some((name, vram)) => format!(
            "{name}, {} видеопамяти; ОЗУ {}",
            gb(*vram),
            gb(hardware.ram)
        ),
        None => format!("Видеокарта NVIDIA не найдена; ОЗУ {}", gb(hardware.ram)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pick(vram_gib: f64, ram_gib: f64, context: f64) -> Option<String> {
        let hardware = Hardware {
            gpu: (vram_gib > 0.).then(|| ("GPU".into(), vram_gib * GIB)),
            ram: ram_gib * GIB,
        };
        recommend(&crate::config::local_models(), &hardware, context).0
    }
    #[test]
    fn recommendation_follows_gpu_and_ram() {
        // RTX 4090 reports 24564 MiB.
        assert_eq!(
            pick(23.99, 64., 65536.).as_deref(),
            Some("qwen4-35b-a3b-mix33")
        );
        assert_eq!(
            pick(16., 64., 65536.).as_deref(),
            Some("qwen4-35b-a3b-mix31")
        );
        assert_eq!(
            pick(8., 32., 65536.).as_deref(),
            Some("qwen4-35b-a3b-mix31")
        );
        assert_eq!(
            pick(0., 64., 65536.).as_deref(),
            Some("qwen4-35b-a3b-mix31")
        );
        assert_eq!(pick(0., 16., 65536.), None);
        assert_eq!(pick(8., 16., 65536.), None);
    }
    #[test]
    fn larger_context_needs_more_memory() {
        let registry = crate::config::local_models();
        let model = &registry["models"][0];
        assert!(need(&registry, model, 131072.) > need(&registry, model, 65536.));
    }
}

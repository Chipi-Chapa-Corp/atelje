use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VramProfile {
    Lazy,
    #[default]
    Hybrid,
    Speed,
}

impl VramProfile {
    pub fn label(self) -> &'static str {
        match self {
            Self::Lazy => "Eco",
            Self::Hybrid => "Balanced",
            Self::Speed => "Instant",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Lazy => "1.5 GB VRAM — loads heavy erase model on demand, unloads right after",
            Self::Hybrid => "6 GB VRAM — keeps fast tools ready; erase loads from OS disk cache",
            Self::Speed => "13.5 GB VRAM — keeps all local AI models hot in VRAM for zero wait",
        }
    }

    pub fn estimated_gb(self) -> f32 {
        match self {
            Self::Lazy => 1.5,
            Self::Hybrid => 6.3,
            Self::Speed => 13.5,
        }
    }

    pub fn recommended_for_vram(vram_gb: f32) -> Self {
        if vram_gb >= 20.0 {
            Self::Speed
        } else if vram_gb >= 12.0 {
            Self::Hybrid
        } else {
            Self::Lazy
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    MonoChalk,
    StudioLight,
    RoseSilk,
    NordicSage,
    DynamicDark,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::MonoChalk => "Mono Chalk",
            Self::StudioLight => "Light",
            Self::RoseSilk => "Rose Silk",
            Self::NordicSage => "Nordic Sage",
            Self::DynamicDark => "Dynamic",
        }
    }

    pub fn is_dark(self) -> bool {
        !matches!(self, Self::StudioLight)
    }

    pub fn is_dynamic(self) -> bool {
        matches!(self, Self::DynamicDark)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WindowControlsMode {
    #[default]
    Auto,
    Show,
    Hide,
}

impl WindowControlsMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Show => "Show",
            Self::Hide => "Hide",
        }
    }

    pub fn should_show(self) -> bool {
        match self {
            Self::Show => true,
            Self::Hide => false,
            Self::Auto => !is_tiling_wm(),
        }
    }
}

fn is_tiling_wm() -> bool {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let session = std::env::var("DESKTOP_SESSION")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let combined = format!("{desktop} {session}");
    ["hyprland", "sway", "i3", "niri", "river", "bspwm", "dwm"]
        .iter()
        .any(|wm| combined.contains(wm))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyPreset {
    #[default]
    Asdf,
    Arrows,
}

impl HotkeyPreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::Asdf => "ASDF (Left hand)",
            Self::Arrows => "Arrows (Right hand)",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HotkeyMap {
    pub preset: HotkeyPreset,
    pub prev_frame: String,
    pub next_frame: String,
    pub keep: String,
    pub drop: String,
    pub edit: String,
    pub next_stack: String,
    pub undo: String,
}

impl Default for HotkeyMap {
    fn default() -> Self {
        Self::from_preset(HotkeyPreset::Asdf)
    }
}

impl HotkeyMap {
    pub fn from_preset(preset: HotkeyPreset) -> Self {
        match preset {
            HotkeyPreset::Asdf => Self {
                preset,
                prev_frame: "a".into(),
                next_frame: "d".into(),
                keep: "f".into(),
                drop: "s".into(),
                edit: "e".into(),
                next_stack: "tab".into(),
                undo: "z".into(),
            },
            HotkeyPreset::Arrows => Self {
                preset,
                prev_frame: "left".into(),
                next_frame: "right".into(),
                keep: "up".into(),
                drop: "down".into(),
                edit: "enter".into(),
                next_stack: "tab".into(),
                undo: "backspace".into(),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AiToolchain {
    pub sd_cli_path: Option<PathBuf>,
    pub flux_fill_gguf: Option<PathBuf>,
    pub flux_vae_path: Option<PathBuf>,
    pub removal_lora_path: Option<PathBuf>,
    #[serde(default)]
    pub flux2_klein_gguf: Option<PathBuf>,
    #[serde(default)]
    pub flux2_llm_gguf: Option<PathBuf>,
    #[serde(default)]
    pub flux2_vae_path: Option<PathBuf>,
    pub llama_server_path: Option<PathBuf>,
    pub qwen_vl_gguf: Option<PathBuf>,
}

impl AiToolchain {
    pub fn discover() -> Self {
        let mut tool = Self::default();
        let mut search_roots = Vec::new();
        if let Some(data) = dirs::data_local_dir() {
            search_roots.push(data.join("atelje"));
            search_roots.push(data.join("atelje/models"));
        }
        if let Some(home) = dirs::home_dir() {
            search_roots.push(home.join(".local/share/atelje"));
            search_roots.push(home.join(".t3/scratch/2026-12-22-dcim-camera-11-4bec974d/bench"));
        }
        for root in search_roots {
            if !root.exists() {
                continue;
            }
            if tool.sd_cli_path.is_none() {
                let p = root.join("native/sd/sd-cli");
                if p.exists() {
                    tool.sd_cli_path = Some(p);
                }
            }
            if tool.flux_vae_path.is_none() {
                let p = root.join("models/flux_fill/ae.safetensors");
                if p.exists() {
                    tool.flux_vae_path = Some(p);
                }
            }
            if tool.flux2_vae_path.is_none() {
                let p = root.join("models/flux2/flux2_ae.safetensors");
                if p.exists() {
                    tool.flux2_vae_path = Some(p);
                }
            }
            if tool.removal_lora_path.is_none() {
                let p = root.join("models/loras/objectRemovalv1_r32.safetensors");
                if p.exists() {
                    tool.removal_lora_path = Some(p);
                }
            }
            if tool.llama_server_path.is_none() {
                let p = root.join("native/llama/llama-b13654/llama-server");
                if p.exists() {
                    tool.llama_server_path = Some(p);
                }
            }
        }
        if let Some(home) = dirs::home_dir() {
            let hf = home.join(".cache/huggingface/hub");
            if tool.flux_fill_gguf.is_none() {
                tool.flux_fill_gguf = find_file_with_suffix(&hf, "flux1-fill-dev-Q4_K_S.gguf")
                    .or_else(|| find_file_with_suffix(&hf, "FLUX.1-Fill-dev-Q4_K_S.gguf"));
            }
            if tool.qwen_vl_gguf.is_none() {
                tool.qwen_vl_gguf = find_file_with_suffix(&hf, "Qwen3-VL-4B-Instruct-Q4_K_M.gguf");
            }
            if tool.flux2_klein_gguf.is_none() {
                tool.flux2_klein_gguf = find_file_with_suffix(&hf, "flux-2-klein-4b-Q8_0.gguf")
                    .or_else(|| find_file_with_suffix(&hf, "flux-2-klein-4b-Q4_0.gguf"))
                    .or_else(|| find_file_with_suffix(&hf, "flux-2-klein-4b-Q4_K_M.gguf"));
            }
            if tool.flux2_llm_gguf.is_none() {
                tool.flux2_llm_gguf = find_file_with_suffix(&hf, "Qwen3-4B-Q4_K_M.gguf")
                    .or_else(|| find_file_with_suffix(&hf, "Qwen3-4B-Q8_0.gguf"));
            }
            if tool.flux2_vae_path.is_none() {
                let bfl = hf.join("models--black-forest-labs--FLUX.2-klein-4B/snapshots");
                tool.flux2_vae_path = find_nested_file(&bfl, "vae", "diffusion_pytorch_model.safetensors");
            }
        }
        tool
    }

    pub fn has_flux_erase(&self) -> bool {
        self.sd_cli_path.is_some()
            && self.flux_fill_gguf.is_some()
            && self.flux_vae_path.is_some()
    }

    pub fn has_flux2_edit(&self) -> bool {
        self.sd_cli_path.is_some()
            && self.flux2_klein_gguf.is_some()
            && self.flux2_llm_gguf.is_some()
            && self.flux2_vae_path.is_some()
    }
}

fn find_nested_file(snapshots_dir: &Path, sub: &str, filename: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(snapshots_dir).ok()?;
    for entry in entries.flatten() {
        let candidate = entry.path().join(sub).join(filename);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn find_file_with_suffix(root: &Path, filename: &str) -> Option<PathBuf> {
    if !root.exists() {
        return None;
    }
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() {
            if p.file_name().and_then(|n| n.to_str()) == Some(filename) {
                return Some(p);
            }
        } else if p.is_dir() {
            let depth_name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if depth_name.contains("flux")
                || depth_name.contains("FLUX")
                || depth_name.contains("Qwen3")
                || depth_name == "snapshots"
            {
                if let Some(found) = find_file_with_suffix(&p, filename) {
                    return Some(found);
                }
            } else if root.file_name().and_then(|n| n.to_str()) == Some("snapshots")
                && let Some(found) = find_file_with_suffix(&p, filename)
            {
                return Some(found);
            }
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct GpuInfo {
    pub name: String,
    pub vram_gb: f32,
}

impl GpuInfo {
    pub fn detect() -> Self {
        #[cfg(target_os = "linux")]
        {
            if let Ok(cards) = fs::read_dir("/sys/class/drm") {
                let mut best_vram = 0u64;
                let mut best_name = String::new();
                for card in cards.flatten() {
                    let dev = card.path().join("device");
                    let vram_path = dev.join("mem_info_vram_total");
                    if let Ok(raw) = fs::read_to_string(&vram_path)
                        && let Ok(bytes) = raw.trim().parse::<u64>()
                        && bytes > best_vram
                    {
                        best_vram = bytes;
                        best_name = fs::read_to_string(dev.join("product_name"))
                            .ok()
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "AMD / Vulkan GPU".into());
                    }
                }
                if best_vram > 0 {
                    let gb = (best_vram as f64 / (1024.0 * 1024.0 * 1024.0)) as f32;
                    return Self {
                        name: best_name,
                        vram_gb: (gb * 10.0).round() / 10.0,
                    };
                }
            }
        }
        Self {
            name: "Local GPU".into(),
            vram_gb: 16.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub vram_profile: VramProfile,
    pub theme_mode: ThemeMode,
    pub window_controls: WindowControlsMode,
    pub hotkeys: HotkeyMap,
    pub recent_folders: Vec<PathBuf>,
    pub last_folder: Option<PathBuf>,
    #[serde(default)]
    pub gphotos_slot: Option<usize>,
    pub similarity_threshold: f32,
    pub ai: AiToolchain,
}

impl Default for Config {
    fn default() -> Self {
        let gpu = GpuInfo::detect();
        Self {
            vram_profile: VramProfile::recommended_for_vram(gpu.vram_gb),
            theme_mode: ThemeMode::MonoChalk,
            window_controls: WindowControlsMode::Auto,
            hotkeys: HotkeyMap::default(),
            recent_folders: Vec::new(),
            last_folder: None,
            gphotos_slot: None,
            similarity_threshold: 0.87,
            ai: AiToolchain::discover(),
        }
    }
}

impl Config {
    pub fn config_dir() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("atelje")
    }

    pub fn data_dir() -> PathBuf {
        dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("atelje")
    }

    pub fn default_path() -> PathBuf {
        Self::config_dir().join("config.toml")
    }

    pub fn log_file_path() -> PathBuf {
        Self::data_dir().join("atelje.log")
    }

    pub fn load_or_create(path: &Path) -> Result<Self> {
        if path.exists() {
            let text = fs::read_to_string(path)?;
            if let Ok(mut cfg) = toml::from_str::<Self>(&text) {
                if cfg.ai.sd_cli_path.is_none() || cfg.ai.flux2_klein_gguf.is_none() {
                    cfg.ai = AiToolchain::discover();
                }
                return Ok(cfg);
            }
        }
        let cfg = Self::default();
        let _ = cfg.save(path);
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let encoded = toml::to_string_pretty(self)?;
        fs::write(path, encoded)?;
        Ok(())
    }

    pub fn record_recent_folder(&mut self, folder: PathBuf) {
        self.last_folder = Some(folder.clone());
        self.recent_folders.retain(|p| p != &folder);
        self.recent_folders.insert(0, folder);
        self.recent_folders.truncate(8);
    }
}

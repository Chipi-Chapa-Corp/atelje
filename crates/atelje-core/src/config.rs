use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VramProfile {
    Potato,
    #[serde(alias = "lazy")]
    Eco,
    #[default]
    #[serde(alias = "hybrid")]
    Balanced,
    Pro,
    #[serde(alias = "speed")]
    Monster,
}

impl VramProfile {
    pub const ALL: [Self; 5] = [
        Self::Potato,
        Self::Eco,
        Self::Balanced,
        Self::Pro,
        Self::Monster,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Potato => "Potato",
            Self::Eco => "Eco",
            Self::Balanced => "Balanced",
            Self::Pro => "Pro",
            Self::Monster => "Monster",
        }
    }

    pub fn vram_badge(self) -> &'static str {
        match self {
            Self::Potato => "<4 GB",
            Self::Eco => "8 GB",
            Self::Balanced => "16 GB",
            Self::Pro => "24 GB",
            Self::Monster => "48+ GB",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Potato => "CPU / <4 GB — 640px offloaded Q4, zero background VRAM kept",
            Self::Eco => "6–8 GB — 896px Q4_0 with CPU offload, unloads after 1 min idle",
            Self::Balanced => "12–16 GB — 1024px warm engine + prompt cache, unloads after 5 min",
            Self::Pro => "24 GB — 1280px eager warm engine, supports FLUX.2 9B / Qwen 2.1",
            Self::Monster => "48–80 GB — up to 2048px pinned in VRAM permanently, zero unload",
        }
    }

    pub fn max_edit_side(self, is_refine: bool) -> f32 {
        match (self, is_refine) {
            (Self::Potato, false) => 640.0,
            (Self::Potato, true) => 768.0,
            (Self::Eco, false) => 896.0,
            (Self::Eco, true) => 1024.0,
            (Self::Balanced, false) => 1024.0,
            (Self::Balanced, true) => 1152.0,
            (Self::Pro, false) => 1280.0,
            (Self::Pro, true) => 1536.0,
            (Self::Monster, false) => 1536.0,
            (Self::Monster, true) => 2048.0,
        }
    }

    pub fn offload_to_cpu(self) -> bool {
        matches!(self, Self::Potato | Self::Eco)
    }

    pub fn prefers_q4(self) -> bool {
        matches!(self, Self::Potato | Self::Eco)
    }

    pub fn eager_load(self) -> bool {
        matches!(self, Self::Balanced | Self::Pro | Self::Monster)
    }

    pub fn weight_residency_ttl(self) -> i32 {
        match self {
            Self::Potato => 0,
            Self::Eco => 60,
            Self::Balanced => 300,
            Self::Pro => 900,
            Self::Monster => -1,
        }
    }

    pub fn sample_steps(self, base_steps: u32) -> u32 {
        match self {
            Self::Potato if base_steps >= 4 => base_steps - 1,
            _ => base_steps,
        }
    }

    pub fn recommended_for_vram(vram_gb: f32) -> Self {
        if vram_gb >= 40.0 {
            Self::Monster
        } else if vram_gb >= 22.0 {
            Self::Pro
        } else if vram_gb >= 11.0 {
            Self::Balanced
        } else if vram_gb >= 5.5 {
            Self::Eco
        } else {
            Self::Potato
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ComputeBackend {
    #[default]
    Auto,
    Rocm,
    Vulkan,
    Cpu,
}

impl ComputeBackend {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Rocm, Self::Vulkan, Self::Cpu];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Rocm => "ROCm",
            Self::Vulkan => "Vulkan",
            Self::Cpu => "CPU",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AiModelChoice {
    #[default]
    Fibo2EditTurbo,
    Flux2Klein4B,
    Flux2Klein9B,
    QwenImage21Turbo,
}

impl AiModelChoice {
    pub const ALL: [Self; 3] = [
        Self::Fibo2EditTurbo,
        Self::Flux2Klein4B,
        Self::QwenImage21Turbo,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fibo2EditTurbo => "Fibo 2.0",
            Self::Flux2Klein4B => "FLUX.2 4B",
            Self::Flux2Klein9B => "FLUX.2 9B",
            Self::QwenImage21Turbo => "Qwen 2.1",
        }
    }

    pub fn default_steps(self) -> u32 {
        match self {
            Self::Fibo2EditTurbo | Self::Flux2Klein4B | Self::Flux2Klein9B => 4,
            Self::QwenImage21Turbo => 8,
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
    #[serde(default)]
    pub sd_server_path: Option<PathBuf>,
    #[serde(default)]
    pub sd_rocm_dir: Option<PathBuf>,
    pub flux_fill_gguf: Option<PathBuf>,
    pub flux_vae_path: Option<PathBuf>,
    #[serde(default)]
    pub flux_clip_l_path: Option<PathBuf>,
    #[serde(default)]
    pub flux_t5xxl_path: Option<PathBuf>,
    pub removal_lora_path: Option<PathBuf>,
    #[serde(default)]
    pub fibo2_edit_path: Option<PathBuf>,
    #[serde(default)]
    pub fibo2_llm_gguf: Option<PathBuf>,
    #[serde(default)]
    pub fibo2_mmproj_gguf: Option<PathBuf>,
    #[serde(default)]
    pub fibo2_vae_path: Option<PathBuf>,
    #[serde(default)]
    pub flux2_klein_gguf: Option<PathBuf>,
    #[serde(default)]
    pub flux2_klein_q4_gguf: Option<PathBuf>,
    #[serde(default)]
    pub flux2_klein_9b_gguf: Option<PathBuf>,
    #[serde(default)]
    pub qwen_image_21_gguf: Option<PathBuf>,
    #[serde(default)]
    pub qwen21_llm_gguf: Option<PathBuf>,
    #[serde(default)]
    pub qwen21_mmproj_gguf: Option<PathBuf>,
    #[serde(default)]
    pub qwen21_vae_path: Option<PathBuf>,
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
            if tool.sd_server_path.is_none() {
                let p = root.join("native/sd/sd-server");
                if p.exists() {
                    tool.sd_server_path = Some(p);
                }
            }
            if tool.sd_rocm_dir.is_none() {
                let d = root.join("native/sd-rocm");
                if d.join("sd-server").exists() && d.join("libggml-hip.so").exists() {
                    tool.sd_rocm_dir = Some(d);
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
            let f2 = root.join("models/fibo2");
            if f2.is_dir() {
                if tool.fibo2_edit_path.is_none() {
                    for name in [
                        "fibo2_edit_turbo_int8_convrot.safetensors",
                        "fibo2_edit_turbo-Q4_K_M.gguf",
                        "fibo2_edit_turbo-Q5_K_M.gguf",
                        "fibo2_edit_turbo-Q8_0.gguf",
                    ] {
                        let p = f2.join(name);
                        if p.exists() {
                            tool.fibo2_edit_path = Some(p);
                            break;
                        }
                    }
                }
                if tool.fibo2_llm_gguf.is_none() {
                    for name in [
                        "Qwen3VL-4B-Instruct-Q4_K_M.gguf",
                        "Qwen3VL-4B-Instruct-Q8_0.gguf",
                    ] {
                        let p = f2.join(name);
                        if p.exists() {
                            tool.fibo2_llm_gguf = Some(p);
                            break;
                        }
                    }
                }
                if tool.fibo2_mmproj_gguf.is_none() {
                    for name in [
                        "mmproj-Qwen3VL-4B-Instruct-Q8_0.gguf",
                        "mmproj-Qwen3VL-4B-Instruct-F16.gguf",
                    ] {
                        let p = f2.join(name);
                        if p.exists() {
                            tool.fibo2_mmproj_gguf = Some(p);
                            break;
                        }
                    }
                }
                if tool.fibo2_vae_path.is_none() {
                    for name in ["flux2_ae.safetensors", "flux2-vae.safetensors"] {
                        let p = f2.join(name);
                        if p.exists() {
                            tool.fibo2_vae_path = Some(p);
                            break;
                        }
                    }
                }
            }
            let q21 = root.join("models/qwen21");
            if q21.is_dir() {
                if tool.qwen_image_21_gguf.is_none() {
                    for name in [
                        "qwen-image-2.1-turbo-Q4_K_M.gguf",
                        "qwen-image-2.1-turbo-Q5_K_M.gguf",
                        "qwen-image-2.1-turbo-Q8_0.gguf",
                    ] {
                        let p = q21.join(name);
                        if p.exists() {
                            tool.qwen_image_21_gguf = Some(p);
                            break;
                        }
                    }
                }
                if tool.qwen21_llm_gguf.is_none() {
                    for name in [
                        "Qwen3VL-8B-Instruct-Q4_K_M.gguf",
                        "Qwen3VL-8B-Instruct-Q8_0.gguf",
                    ] {
                        let p = q21.join(name);
                        if p.exists() {
                            tool.qwen21_llm_gguf = Some(p);
                            break;
                        }
                    }
                }
                if tool.qwen21_mmproj_gguf.is_none() {
                    for name in [
                        "mmproj-Qwen3VL-8B-Instruct-F16.gguf",
                        "mmproj-Qwen3VL-8B-Instruct-Q8_0.gguf",
                    ] {
                        let p = q21.join(name);
                        if p.exists() {
                            tool.qwen21_mmproj_gguf = Some(p);
                            break;
                        }
                    }
                }
                if tool.qwen21_vae_path.is_none() {
                    let p = q21.join("qwen_image_2.1_vae_bf16.safetensors");
                    if p.exists() {
                        tool.qwen21_vae_path = Some(p);
                    }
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
            if tool.flux_clip_l_path.is_none() {
                tool.flux_clip_l_path = find_file_with_suffix(&hf, "clip_l.safetensors");
            }
            if tool.flux_t5xxl_path.is_none() {
                tool.flux_t5xxl_path =
                    find_file_with_suffix(&hf, "t5-v1_1-xxl-encoder-Q4_K_M.gguf")
                        .or_else(|| find_file_with_suffix(&hf, "t5xxl_fp8_e4m3fn.safetensors"));
            }
            if tool.qwen_vl_gguf.is_none() {
                tool.qwen_vl_gguf = find_file_with_suffix(&hf, "Qwen3-VL-4B-Instruct-Q4_K_M.gguf");
            }
            if tool.flux2_klein_gguf.is_none() {
                tool.flux2_klein_gguf = find_file_with_suffix(&hf, "flux-2-klein-4b-Q8_0.gguf")
                    .or_else(|| find_file_with_suffix(&hf, "flux-2-klein-4b-Q4_0.gguf"))
                    .or_else(|| find_file_with_suffix(&hf, "flux-2-klein-4b-Q4_K_M.gguf"));
            }
            if tool.flux2_klein_q4_gguf.is_none() {
                tool.flux2_klein_q4_gguf = find_file_with_suffix(&hf, "flux-2-klein-4b-Q4_0.gguf")
                    .or_else(|| find_file_with_suffix(&hf, "flux-2-klein-4b-Q4_K_M.gguf"));
            }
            if tool.flux2_klein_9b_gguf.is_none() {
                tool.flux2_klein_9b_gguf = find_file_with_suffix(&hf, "flux-2-klein-9b-Q4_0.gguf")
                    .or_else(|| find_file_with_suffix(&hf, "flux-2-klein-9b-Q4_K_M.gguf"))
                    .or_else(|| find_file_with_suffix(&hf, "flux-2-klein-9b-Q8_0.gguf"));
            }
            if tool.qwen_image_21_gguf.is_none() {
                tool.qwen_image_21_gguf =
                    find_file_with_suffix(&hf, "qwen-image-2.1-turbo-Q4_K_M.gguf")
                        .or_else(|| find_file_with_suffix(&hf, "qwen-image-2.1-turbo-Q5_K_M.gguf"))
                        .or_else(|| find_file_with_suffix(&hf, "qwen-image-2.1-turbo-Q8_0.gguf"));
            }
            if tool.flux2_llm_gguf.is_none() {
                tool.flux2_llm_gguf = find_file_with_suffix(&hf, "Qwen3-4B-Q4_K_M.gguf")
                    .or_else(|| find_file_with_suffix(&hf, "Qwen3-4B-Q8_0.gguf"));
            }
            if tool.fibo2_llm_gguf.is_none() {
                tool.fibo2_llm_gguf = find_file_with_suffix(&hf, "Qwen3VL-4B-Instruct-Q4_K_M.gguf")
                    .or_else(|| find_file_with_suffix(&hf, "Qwen3VL-4B-Instruct-Q8_0.gguf"));
            }
            if tool.fibo2_mmproj_gguf.is_none() {
                tool.fibo2_mmproj_gguf =
                    find_file_with_suffix(&hf, "mmproj-Qwen3VL-4B-Instruct-Q8_0.gguf")
                        .or_else(|| find_file_with_suffix(&hf, "mmproj-Qwen3VL-4B-Instruct-F16.gguf"));
            }
            if tool.fibo2_vae_path.is_none() {
                tool.fibo2_vae_path = tool.flux2_vae_path.clone();
            }
            if tool.flux2_vae_path.is_none() {
                let bfl = hf.join("models--black-forest-labs--FLUX.2-klein-4B/snapshots");
                tool.flux2_vae_path = find_nested_file(&bfl, "vae", "diffusion_pytorch_model.safetensors");
                if tool.fibo2_vae_path.is_none() {
                    tool.fibo2_vae_path = tool.flux2_vae_path.clone();
                }
            }
        }
        tool
    }

    pub fn has_rocm(&self) -> bool {
        self.sd_rocm_dir.is_some() && Path::new("/dev/kfd").exists()
    }

    pub fn resolve_backend(&self, requested: ComputeBackend) -> ComputeBackend {
        match requested {
            ComputeBackend::Auto => {
                if self.has_rocm() {
                    ComputeBackend::Rocm
                } else if self.sd_cli_path.is_some() || self.sd_server_path.is_some() {
                    ComputeBackend::Vulkan
                } else {
                    ComputeBackend::Cpu
                }
            }
            ComputeBackend::Rocm => {
                if self.has_rocm() {
                    ComputeBackend::Rocm
                } else {
                    ComputeBackend::Vulkan
                }
            }
            other => other,
        }
    }

    pub fn sd_cli_for(&self, backend: ComputeBackend) -> Option<PathBuf> {
        match self.resolve_backend(backend) {
            ComputeBackend::Rocm => self
                .sd_rocm_dir
                .as_ref()
                .map(|d| d.join("sd-cli"))
                .filter(|p| p.exists())
                .or_else(|| self.sd_cli_path.clone()),
            _ => self.sd_cli_path.clone(),
        }
    }

    pub fn sd_server_for(&self, backend: ComputeBackend) -> Option<PathBuf> {
        match self.resolve_backend(backend) {
            ComputeBackend::Rocm => self
                .sd_rocm_dir
                .as_ref()
                .map(|d| d.join("sd-server"))
                .filter(|p| p.exists())
                .or_else(|| self.sd_server_path.clone()),
            _ => self.sd_server_path.clone(),
        }
    }

    pub fn has_model(&self, model: AiModelChoice) -> bool {
        match model {
            AiModelChoice::Fibo2EditTurbo => {
                self.fibo2_edit_path.is_some()
                    && self.fibo2_llm_gguf.is_some()
                    && self.fibo2_mmproj_gguf.is_some()
                    && self.fibo2_vae_path.as_ref().or(self.flux2_vae_path.as_ref()).is_some()
            }
            AiModelChoice::Flux2Klein4B => {
                (self.flux2_klein_gguf.is_some() || self.flux2_klein_q4_gguf.is_some())
                    && self.flux2_llm_gguf.is_some()
                    && self.flux2_vae_path.is_some()
            }
            AiModelChoice::Flux2Klein9B => {
                self.flux2_klein_9b_gguf.is_some()
                    && self.flux2_llm_gguf.is_some()
                    && self.flux2_vae_path.is_some()
            }
            AiModelChoice::QwenImage21Turbo => {
                self.qwen_image_21_gguf.is_some()
                    && self.qwen21_llm_gguf.is_some()
                    && self.qwen21_mmproj_gguf.is_some()
                    && self.qwen21_vae_path.is_some()
            }
        }
    }

    pub fn diffusion_model_for(
        &self,
        model: AiModelChoice,
        tier: VramProfile,
        backend: ComputeBackend,
    ) -> Option<&PathBuf> {
        match model {
            AiModelChoice::Fibo2EditTurbo => self
                .fibo2_edit_path
                .as_ref()
                .or(self.flux2_klein_gguf.as_ref()),
            AiModelChoice::Flux2Klein9B => self
                .flux2_klein_9b_gguf
                .as_ref()
                .or(self.flux2_klein_gguf.as_ref()),
            AiModelChoice::QwenImage21Turbo => self
                .qwen_image_21_gguf
                .as_ref()
                .or(self.flux2_klein_gguf.as_ref()),
            AiModelChoice::Flux2Klein4B => {
                let use_q4 =
                    tier.prefers_q4() || self.resolve_backend(backend) == ComputeBackend::Vulkan;
                if use_q4 {
                    self.flux2_klein_q4_gguf
                        .as_ref()
                        .or(self.flux2_klein_gguf.as_ref())
                } else {
                    self.flux2_klein_gguf
                        .as_ref()
                        .or(self.flux2_klein_q4_gguf.as_ref())
                }
            }
        }
    }

    pub fn has_flux_erase(&self) -> bool {
        (self.sd_cli_path.is_some() || self.sd_rocm_dir.is_some())
            && self.flux_fill_gguf.is_some()
            && self.flux_vae_path.is_some()
            && self.flux_clip_l_path.is_some()
            && self.flux_t5xxl_path.is_some()
    }

    pub fn has_flux2_edit(&self) -> bool {
        (self.sd_cli_path.is_some() || self.sd_rocm_dir.is_some())
            && (self.has_model(AiModelChoice::Fibo2EditTurbo)
                || self.has_model(AiModelChoice::Flux2Klein4B)
                || self.has_model(AiModelChoice::QwenImage21Turbo))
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
                || depth_name.contains("Qwen")
                || depth_name.contains("t5")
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

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub vram_profile: VramProfile,
    #[serde(default)]
    pub compute_backend: ComputeBackend,
    #[serde(default)]
    pub ai_model: AiModelChoice,
    #[serde(default = "default_true")]
    pub warm_ai_server: bool,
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
        let ai = AiToolchain::discover();
        let vram_profile = VramProfile::recommended_for_vram(gpu.vram_gb);
        let ai_model = if ai.has_model(AiModelChoice::Fibo2EditTurbo) {
            AiModelChoice::Fibo2EditTurbo
        } else if ai.has_model(AiModelChoice::Flux2Klein4B) {
            AiModelChoice::Flux2Klein4B
        } else if ai.has_model(AiModelChoice::QwenImage21Turbo) {
            AiModelChoice::QwenImage21Turbo
        } else {
            AiModelChoice::Fibo2EditTurbo
        };
        Self {
            vram_profile,
            compute_backend: ComputeBackend::Auto,
            ai_model,
            warm_ai_server: true,
            theme_mode: ThemeMode::MonoChalk,
            window_controls: WindowControlsMode::Auto,
            hotkeys: HotkeyMap::default(),
            recent_folders: Vec::new(),
            last_folder: None,
            gphotos_slot: None,
            similarity_threshold: 0.87,
            ai,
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
                let stale_paths = cfg
                    .ai
                    .flux2_vae_path
                    .as_ref()
                    .is_some_and(|p| !p.exists())
                    || cfg
                        .ai
                        .fibo2_edit_path
                        .as_ref()
                        .is_some_and(|p| !p.exists())
                    || cfg.ai.sd_rocm_dir.as_ref().is_some_and(|p| !p.exists());
                if stale_paths
                    || cfg.ai.fibo2_edit_path.is_none()
                    || cfg.ai.sd_cli_path.is_none()
                    || cfg.ai.sd_server_path.is_none()
                    || cfg.ai.sd_rocm_dir.is_none()
                    || cfg.ai.flux2_klein_gguf.is_none()
                    || cfg.ai.flux2_klein_q4_gguf.is_none()
                    || cfg.ai.qwen_image_21_gguf.is_none()
                    || cfg.ai.qwen21_llm_gguf.is_none()
                    || cfg.ai.flux_clip_l_path.is_none()
                    || cfg.ai.flux_t5xxl_path.is_none()
                {
                    let had_fibo = cfg.ai.has_model(AiModelChoice::Fibo2EditTurbo);
                    cfg.ai = AiToolchain::discover();
                    if !had_fibo && cfg.ai.has_model(AiModelChoice::Fibo2EditTurbo) {
                        cfg.ai_model = AiModelChoice::Fibo2EditTurbo;
                    }
                }
                if !cfg.ai.has_model(cfg.ai_model) && cfg.ai.has_model(AiModelChoice::Fibo2EditTurbo) {
                    cfg.ai_model = AiModelChoice::Fibo2EditTurbo;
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

use crate::catalog::HardwareSelection;
use crate::params::{AiBackendPreference, ChainParams};
use directories::{BaseDirs, ProjectDirs};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProfileError {
    #[error("could not resolve application config directory")]
    NoConfigDir,
    #[error("io error accessing profile: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to parse profile TOML: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("failed to serialize profile TOML: {0}")]
    Serialize(#[from] toml::ser::Error),
}

/// Active persisted MagicMic configuration (`%APPDATA%\MagicMic\profile.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserProfile {
    pub profile_name: String,
    pub input_device_id: Option<String>,
    pub input_device_name: Option<String>,
    pub output_device_id: Option<String>,
    pub output_device_name: Option<String>,
    pub monitor_device_id: Option<String>,
    pub monitor_device_name: Option<String>,
    pub hardware: HardwareSelection,
    pub chain: ChainParams,
    /// Snapshot of the last Guided Setup-calculated chain for one-click reset.
    pub calibrated_chain: Option<ChainParams>,
    pub ai_preference: AiBackendPreference,
    pub start_with_windows: bool,
    pub auto_check_updates: bool,
    pub dismissed_update_version: Option<String>,
    pub notify_on_disconnect: bool,
    pub calibration_completed: bool,
    pub onboarding_prompt_seen: bool,
}

impl Default for UserProfile {
    fn default() -> Self {
        Self {
            profile_name: "Default".to_string(),
            input_device_id: None,
            input_device_name: None,
            output_device_id: None,
            output_device_name: None,
            monitor_device_id: None,
            monitor_device_name: None,
            hardware: HardwareSelection::default(),
            chain: ChainParams::default(),
            calibrated_chain: None,
            ai_preference: AiBackendPreference::Auto,
            start_with_windows: false,
            auto_check_updates: true,
            dismissed_update_version: None,
            notify_on_disconnect: true,
            calibration_completed: false,
            onboarding_prompt_seen: false,
        }
    }
}

impl UserProfile {
    pub fn default_path() -> Result<PathBuf, ProfileError> {
        let dirs = BaseDirs::new().ok_or(ProfileError::NoConfigDir)?;
        Ok(dirs.config_dir().join("MagicMic").join("profile.toml"))
    }

    fn legacy_path() -> Option<PathBuf> {
        ProjectDirs::from("com", "MagicMic", "MagicMic")
            .map(|dirs| dirs.config_dir().join("profile.toml"))
    }

    pub fn load() -> Result<Self, ProfileError> {
        let path = Self::default_path()?;
        if path.exists() {
            return Self::load_from(&path);
        }
        // Migrate transparently if an earlier build saved to ProjectDirs' nested path.
        if let Some(legacy) = Self::legacy_path() {
            if legacy.exists() {
                return Self::load_from(&legacy);
            }
        }
        Ok(Self::default())
    }

    pub fn save(&self) -> Result<(), ProfileError> {
        let path = Self::default_path()?;
        self.save_to(&path)
    }

    pub fn load_from(path: &Path) -> Result<Self, ProfileError> {
        let text = fs::read_to_string(path)?;
        let mut profile: UserProfile = toml::from_str(&text)?;
        profile.chain.simple.clamp();
        Ok(profile)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), ProfileError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let text = toml::to_string_pretty(self)?;
        fs::write(path, text)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_round_trips_toml() {
        let mut profile = UserProfile {
            input_device_name: Some("Elgato Wave:3".into()),
            calibration_completed: true,
            onboarding_prompt_seen: true,
            ..Default::default()
        };
        profile.hardware.mic_id = Some("elgato-wave-3".into());
        profile.chain.simple.denoise_strength = 0.72;
        profile.chain.apply_simple_controls();
        profile.calibrated_chain = Some(profile.chain.clone());

        let dir = std::env::temp_dir().join(format!("magicmic_profile_test_{}", std::process::id()));
        let path = dir.join("profile.toml");
        profile.save_to(&path).expect("save should succeed");
        let loaded = UserProfile::load_from(&path).expect("load should succeed");
        let _ = fs::remove_dir_all(&dir);

        assert_eq!(loaded, profile);
    }

    #[test]
    fn profile_defaults_calibrated_chain_when_omitted() {
        let minimal = "profile_name = \"Default\"\n";
        let loaded: UserProfile = toml::from_str(minimal).expect("parse should succeed");
        assert!(loaded.calibrated_chain.is_none());
        assert!(!loaded.onboarding_prompt_seen);
        assert!(loaded.auto_check_updates);
        assert!(loaded.dismissed_update_version.is_none());
        assert!(loaded.notify_on_disconnect);
    }

    #[test]
    fn default_path_does_not_duplicate_app_name() {
        let path = UserProfile::default_path().expect("config dir should exist");
        let path_str = path.to_string_lossy();
        assert!(
            path_str.ends_with(r"MagicMic\profile.toml")
                || path_str.ends_with("MagicMic/profile.toml"),
            "unexpected profile path: {path_str}"
        );
        assert!(
            !path_str.contains(r"MagicMic\MagicMic") && !path_str.contains("MagicMic/MagicMic"),
            "profile path duplicated MagicMic: {path_str}"
        );
    }
}

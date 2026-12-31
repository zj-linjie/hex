//! Shared Output configuration and the authorized model request.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::app_settings::AppSettings;
use crate::dictation::{compatible_api, processor};
use crate::history;

use super::{Candidate, Status, Target, analysis, lock, retained};

const DISCLOSURE_VERSION: u8 = 1;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Config {
    pub(super) target: Target,
    go: bool,
    credential_path: String,
    deadline: Duration,
    binding: String,
}

impl Config {
    pub(super) fn from(settings: &AppSettings) -> Option<Self> {
        if !crate::labs::Feature::Hotfix.enabled_under(settings, crate::policy::Policy::current()) {
            return None;
        }
        let processing = &settings.dictation_processing.default_mode.post_processing;
        let compatible = &processing.compatible;
        let go = crate::labs::Feature::OpenCodeGo
            .enabled_under(settings, crate::policy::Policy::current());
        let (target, credential_path) = if go {
            (
                Target {
                    url: "https://opencode.ai/inference/go".into(),
                    model: processor::GO_MODEL_ID.into(),
                },
                String::new(),
            )
        } else {
            (
                Target {
                    url: compatible.base_url.trim().to_owned(),
                    model: compatible.model.trim().to_owned(),
                },
                compatible.credential_path.clone(),
            )
        };
        let encoded = serde_json::to_vec(&(
            DISCLOSURE_VERSION,
            &target.url,
            &target.model,
            &credential_path,
        ))
        .expect("authorization scope serializes");
        let binding: String = Sha256::digest(encoded)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Some(Self {
            target,
            go,
            credential_path,
            // Hotword analysis runs in the background, not on the dictation
            // path, so it should not inherit a short rewrite deadline.
            deadline: Duration::from_secs(processing.deadline_seconds.clamp(30, 120)),
            binding: if go {
                format!("opencode-go/{binding}")
            } else {
                binding
            },
        })
    }

    pub(super) fn configured(&self) -> bool {
        self.go
            || (!self.target.model.is_empty() && compatible_api::endpoint(&self.target.url).is_ok())
    }

    pub(super) fn binding(&self) -> &str {
        &self.binding
    }

    pub(super) fn credential(&self) -> Result<Option<String>, Status> {
        if self.go {
            return Ok(None);
        }
        compatible_api::credential(&self.credential_path, &self.target.url)
            .map_err(|_| Status::Credentials)
    }
}

#[derive(Clone, Default)]
pub(super) struct Applied {
    pub(super) epoch: u64,
    pub(super) learning_epoch: u64,
    pub(super) learning: bool,
    pub(super) config: Option<Config>,
}

pub(super) static APPLIED: Mutex<Applied> = Mutex::new(Applied {
    epoch: 0,
    learning_epoch: 0,
    learning: false,
    config: None,
});

/// Called with the other settings side effects, including after a CLI edit.
/// A change away from a target and back still invalidates a pending send.
pub(crate) fn settings_applied(settings: &AppSettings) {
    let config = Config::from(settings);
    let mut applied = lock(&APPLIED);
    if applied.config.as_ref().map(Config::binding) != config.as_ref().map(Config::binding) {
        applied.epoch = applied.epoch.wrapping_add(1);
        if applied.config.is_some()
            && let Some(path) = settings.settings_source_path()
        {
            let _ = super::grant::invalidate(&path.with_file_name(super::grant::FILE));
        }
    }
    // A local watch must not survive turning History or either lab off
    // and back on. This generation never changes model authorization.
    let learning = config.is_some()
        && !settings.history_retention.is_off()
        && crate::labs::Feature::LearnFromCorrections
            .enabled_under(settings, crate::policy::Policy::current());
    if applied.learning != learning {
        applied.learning_epoch = applied.learning_epoch.wrapping_add(1);
        applied.learning = learning;
    }
    applied.config = config;
}

fn permitted(path: &Path, config: &Config, epoch: u64) -> Result<AppSettings, Status> {
    if lock(&APPLIED).epoch != epoch {
        return Err(Status::Canceled);
    }
    let (settings, _) = AppSettings::read_from(&path.with_file_name("settings.json"))
        .map_err(|_| Status::Canceled)?;
    if Config::from(&settings).is_none_or(|saved| saved.binding() != config.binding())
        || lock(&APPLIED).epoch != epoch
    {
        return Err(Status::Canceled);
    }
    Ok(settings)
}

pub(super) fn analyze(
    path: &Path,
    config: &Config,
    epoch: u64,
    schedule: Option<(&AtomicU64, u64)>,
    samples: &[analysis::Sample],
) -> Result<Vec<Candidate>, Status> {
    let check = || {
        if schedule
            .is_some_and(|(generation, expected)| generation.load(Ordering::Acquire) != expected)
        {
            return Err(Status::Canceled);
        }
        let settings = permitted(path, config, epoch)?;
        if schedule
            .is_some_and(|(generation, expected)| generation.load(Ordering::Acquire) != expected)
        {
            return Err(Status::Canceled);
        }
        Ok(settings)
    };
    let mut candidates = Vec::new();
    for batch in samples.chunks(analysis::BATCH_SIZE) {
        let settings = check()?;
        let entries = retained(path, history::now_ms(), settings.history_retention)
            .map_err(|_| Status::HistoryError)?;
        if !analysis::unchanged(batch, &entries) {
            return Err(Status::Canceled);
        }
        let credential = config.credential()?;
        let prompt = analysis::prompt(batch);
        let reply = if config.go {
            processor::generate_go_checked(
                &prompt,
                config.deadline,
                &std::sync::atomic::AtomicBool::new(false),
                || check().is_ok(),
            )
        } else {
            compatible_api::generate_checked(
                &config.target.url,
                &config.target.model,
                credential.as_deref(),
                &prompt,
                config.deadline,
                || check().is_ok(),
            )
        }
        .map_err(|error| classify(&error.to_string()))?;
        check()?;
        candidates.extend(analysis::validate(&reply, batch)?);
    }
    Ok(candidates)
}

fn classify(message: &str) -> Status {
    if message == "Model request authorization changed" {
        Status::Canceled
    } else if message.contains("HTTP 401") || message.contains("HTTP 403") {
        Status::Credentials
    } else if message.contains("timed out")
        || message.contains("timeout")
        || (message.contains("exceeded") && message.contains("seconds"))
    {
        Status::Timeout
    } else if message.contains("response")
        || message.contains("no choices")
        || message.contains("empty text")
    {
        Status::InvalidReply
    } else {
        Status::Network
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_analysis_failures() {
        assert_eq!(
            classify("OpenCode /api/experimental/generate/text exceeded 30 seconds"),
            Status::Timeout
        );
        assert_eq!(
            classify("OpenCode Go returned an invalid generation response"),
            Status::InvalidReply
        );
        assert_eq!(classify("OpenCode Go HTTP 502"), Status::Network);
        assert_eq!(classify("OpenCode Go HTTP 401"), Status::Credentials);
    }

    #[test]
    fn analysis_has_its_own_background_deadline() {
        let mut settings = AppSettings::default();
        settings.labs.hotfix = true;
        settings
            .dictation_processing
            .default_mode
            .post_processing
            .deadline_seconds = 5;
        assert_eq!(
            Config::from(&settings).unwrap().deadline,
            Duration::from_secs(30)
        );
        settings
            .dictation_processing
            .default_mode
            .post_processing
            .deadline_seconds = 180;
        assert_eq!(
            Config::from(&settings).unwrap().deadline,
            Duration::from_secs(120)
        );
    }
}

use std::str::FromStr;
use std::sync::{OnceLock, RwLock};

use crate::repository::chat_channel_entities::MatchmakingStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchmakingSortStrategy {
    Recent,
    StartTime,
    OpenSeats,
    Recommended,
}

impl Default for MatchmakingSortStrategy {
    fn default() -> Self {
        Self::Recent
    }
}

pub fn resolve_effective_sort(
    requested: MatchmakingSortStrategy,
    recommend_enabled: bool,
) -> MatchmakingSortStrategy {
    if !recommend_enabled && requested == MatchmakingSortStrategy::Recommended {
        MatchmakingSortStrategy::Recent
    } else {
        requested
    }
}

impl FromStr for MatchmakingSortStrategy {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_lowercase().as_str() {
            "recent" => Ok(Self::Recent),
            "start_time" => Ok(Self::StartTime),
            "open_seats" => Ok(Self::OpenSeats),
            "recommended" => Ok(Self::Recommended),
            other => Err(format!(
                "invalid sort '{}', expected one of: recent/start_time/open_seats/recommended",
                other
            )),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MatchmakingDiscoveryConfig {
    pub default_page_size: u32,
    pub max_page_size: u32,
    pub default_status: Option<MatchmakingStatus>,
    pub default_has_open_seats: Option<bool>,
    pub default_sort: MatchmakingSortStrategy,
    pub recommend_enabled: bool,
    pub open_seats_weight: f32,
    pub start_time_weight: f32,
    pub waiting_status_weight: f32,
    pub preferred_creator_weight: f32,
}

impl Default for MatchmakingDiscoveryConfig {
    fn default() -> Self {
        Self {
            default_page_size: 20,
            max_page_size: 100,
            default_status: Some(MatchmakingStatus::Waiting),
            default_has_open_seats: Some(true),
            default_sort: MatchmakingSortStrategy::Recommended,
            recommend_enabled: true,
            open_seats_weight: 0.6,
            start_time_weight: 0.3,
            waiting_status_weight: 0.1,
            preferred_creator_weight: 0.4,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MatchmakingDiscoveryConfigUpdate {
    pub default_page_size: Option<u32>,
    pub max_page_size: Option<u32>,
    pub default_status: Option<Option<MatchmakingStatus>>,
    pub default_has_open_seats: Option<Option<bool>>,
    pub default_sort: Option<MatchmakingSortStrategy>,
    pub recommend_enabled: Option<bool>,
    pub open_seats_weight: Option<f32>,
    pub start_time_weight: Option<f32>,
    pub waiting_status_weight: Option<f32>,
    pub preferred_creator_weight: Option<f32>,
}

fn store() -> &'static RwLock<MatchmakingDiscoveryConfig> {
    static STORE: OnceLock<RwLock<MatchmakingDiscoveryConfig>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(MatchmakingDiscoveryConfig::default()))
}

pub fn get_matchmaking_discovery_config() -> MatchmakingDiscoveryConfig {
    store()
        .read()
        .map(|guard| guard.clone())
        .unwrap_or_default()
}

pub fn update_matchmaking_discovery_config(
    update: MatchmakingDiscoveryConfigUpdate,
) -> Result<(MatchmakingDiscoveryConfig, MatchmakingDiscoveryConfig), String> {
    let mut guard = store()
        .write()
        .map_err(|_| "matchmaking discovery config lock poisoned".to_string())?;
    let before = guard.clone();

    if let Some(page_size) = update.default_page_size {
        guard.default_page_size = page_size;
    }
    if let Some(page_size) = update.max_page_size {
        guard.max_page_size = page_size;
    }
    if let Some(status) = update.default_status {
        guard.default_status = status;
    }
    if let Some(has_open_seats) = update.default_has_open_seats {
        guard.default_has_open_seats = has_open_seats;
    }
    if let Some(sort) = update.default_sort {
        guard.default_sort = sort;
    }
    if let Some(enabled) = update.recommend_enabled {
        guard.recommend_enabled = enabled;
    }
    if let Some(value) = update.open_seats_weight {
        guard.open_seats_weight = value;
    }
    if let Some(value) = update.start_time_weight {
        guard.start_time_weight = value;
    }
    if let Some(value) = update.waiting_status_weight {
        guard.waiting_status_weight = value;
    }
    if let Some(value) = update.preferred_creator_weight {
        guard.preferred_creator_weight = value;
    }

    if guard.default_page_size == 0 || guard.default_page_size > 200 {
        return Err("default_page_size must be in 1..=200".to_string());
    }
    if guard.max_page_size == 0 || guard.max_page_size > 200 {
        return Err("max_page_size must be in 1..=200".to_string());
    }
    if guard.default_page_size > guard.max_page_size {
        return Err("default_page_size cannot exceed max_page_size".to_string());
    }
    if !(0.0..=10.0).contains(&guard.open_seats_weight) {
        return Err("open_seats_weight must be in 0.0..=10.0".to_string());
    }
    if !(0.0..=10.0).contains(&guard.start_time_weight) {
        return Err("start_time_weight must be in 0.0..=10.0".to_string());
    }
    if !(0.0..=10.0).contains(&guard.waiting_status_weight) {
        return Err("waiting_status_weight must be in 0.0..=10.0".to_string());
    }
    if !(0.0..=10.0).contains(&guard.preferred_creator_weight) {
        return Err("preferred_creator_weight must be in 0.0..=10.0".to_string());
    }

    Ok((before, guard.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_effective_sort_falls_back_to_recent_when_recommend_disabled() {
        assert_eq!(
            resolve_effective_sort(MatchmakingSortStrategy::Recommended, false),
            MatchmakingSortStrategy::Recent
        );
    }

    #[test]
    fn resolve_effective_sort_keeps_requested_for_non_recommended_or_enabled() {
        assert_eq!(
            resolve_effective_sort(MatchmakingSortStrategy::OpenSeats, false),
            MatchmakingSortStrategy::OpenSeats
        );
        assert_eq!(
            resolve_effective_sort(MatchmakingSortStrategy::Recommended, true),
            MatchmakingSortStrategy::Recommended
        );
    }
}

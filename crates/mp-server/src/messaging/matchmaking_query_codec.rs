use std::collections::HashSet;

use im_protocol::protocol::MatchmakingSortValue;

use crate::messaging::matchmaking_discovery_config::{
    resolve_effective_sort, MatchmakingSortStrategy,
};

pub fn parse_matchmaking_sort_query(
    sort: Option<&str>,
) -> Result<Option<MatchmakingSortStrategy>, String> {
    let Some(raw) = sort else {
        return Ok(None);
    };
    raw.parse::<MatchmakingSortStrategy>().map(Some)
}

pub fn parse_preferred_creator_ids_query(
    raw: Option<&str>,
) -> Result<Option<HashSet<i64>>, String> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    let mut set = HashSet::new();
    for item in trimmed.split(',') {
        let value = item.trim();
        if value.is_empty() {
            continue;
        }
        let parsed = value
            .parse::<i64>()
            .map_err(|_| format!("invalid preferred_creator_id: {}", value))?;
        if parsed <= 0 {
            return Err(format!("preferred_creator_id must be positive: {}", parsed));
        }
        set.insert(parsed);
    }
    if set.is_empty() {
        Ok(None)
    } else {
        Ok(Some(set))
    }
}

pub fn parse_matchmaking_sort_proto(sort: Option<i32>) -> Option<MatchmakingSortStrategy> {
    match sort {
        Some(v) if v == MatchmakingSortValue::MatchmakingSortRecent as i32 => {
            Some(MatchmakingSortStrategy::Recent)
        }
        Some(v) if v == MatchmakingSortValue::MatchmakingSortStartTime as i32 => {
            Some(MatchmakingSortStrategy::StartTime)
        }
        Some(v) if v == MatchmakingSortValue::MatchmakingSortOpenSeats as i32 => {
            Some(MatchmakingSortStrategy::OpenSeats)
        }
        Some(v) if v == MatchmakingSortValue::MatchmakingSortRecommended as i32 => {
            Some(MatchmakingSortStrategy::Recommended)
        }
        _ => None,
    }
}

pub fn resolve_search_sort(
    requested: Option<MatchmakingSortStrategy>,
    default_sort: MatchmakingSortStrategy,
    recommend_enabled: bool,
) -> MatchmakingSortStrategy {
    resolve_effective_sort(requested.unwrap_or(default_sort), recommend_enabled)
}

pub fn normalize_preferred_creator_ids(values: &[i64]) -> Option<HashSet<i64>> {
    let set: HashSet<i64> = values.iter().copied().filter(|value| *value > 0).collect();
    if set.is_empty() {
        None
    } else {
        Some(set)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_matchmaking_sort_query_accepts_known_values() {
        assert_eq!(
            parse_matchmaking_sort_query(Some("recommended")).unwrap(),
            Some(MatchmakingSortStrategy::Recommended)
        );
        assert_eq!(
            parse_matchmaking_sort_query(Some(" start_time ")).unwrap(),
            Some(MatchmakingSortStrategy::StartTime)
        );
    }

    #[test]
    fn parse_matchmaking_sort_query_rejects_unknown_values() {
        let err = parse_matchmaking_sort_query(Some("unknown")).unwrap_err();
        assert!(err.contains("invalid sort"));
    }

    #[test]
    fn parse_preferred_creator_ids_query_accepts_and_deduplicates() {
        let parsed = parse_preferred_creator_ids_query(Some(" 1001,1002,1001, ,1003 ")).unwrap();
        let set = parsed.expect("should parse positive creator ids");
        assert_eq!(set.len(), 3);
        assert!(set.contains(&1001));
        assert!(set.contains(&1002));
        assert!(set.contains(&1003));
    }

    #[test]
    fn parse_preferred_creator_ids_query_rejects_invalid_values() {
        let err = parse_preferred_creator_ids_query(Some("abc")).unwrap_err();
        assert!(err.contains("invalid preferred_creator_id"));
        let err = parse_preferred_creator_ids_query(Some("0,1001")).unwrap_err();
        assert!(err.contains("must be positive"));
    }

    #[test]
    fn parse_matchmaking_sort_proto_maps_known_and_unknown_values() {
        assert_eq!(
            parse_matchmaking_sort_proto(Some(MatchmakingSortValue::MatchmakingSortRecent as i32)),
            Some(MatchmakingSortStrategy::Recent)
        );
        assert_eq!(
            parse_matchmaking_sort_proto(Some(
                MatchmakingSortValue::MatchmakingSortStartTime as i32
            )),
            Some(MatchmakingSortStrategy::StartTime)
        );
        assert_eq!(
            parse_matchmaking_sort_proto(Some(
                MatchmakingSortValue::MatchmakingSortOpenSeats as i32
            )),
            Some(MatchmakingSortStrategy::OpenSeats)
        );
        assert_eq!(
            parse_matchmaking_sort_proto(Some(
                MatchmakingSortValue::MatchmakingSortRecommended as i32
            )),
            Some(MatchmakingSortStrategy::Recommended)
        );
        assert_eq!(parse_matchmaking_sort_proto(Some(9999)), None);
        assert_eq!(parse_matchmaking_sort_proto(None), None);
    }

    #[test]
    fn resolve_search_sort_uses_default_and_applies_recommend_fallback() {
        assert_eq!(
            resolve_search_sort(None, MatchmakingSortStrategy::OpenSeats, true),
            MatchmakingSortStrategy::OpenSeats
        );
        assert_eq!(
            resolve_search_sort(
                Some(MatchmakingSortStrategy::Recommended),
                MatchmakingSortStrategy::Recent,
                false,
            ),
            MatchmakingSortStrategy::Recent
        );
    }

    #[test]
    fn resolve_search_sort_is_consistent_between_http_and_proto_inputs() {
        let discovery_default = MatchmakingSortStrategy::OpenSeats;

        let http_requested =
            parse_matchmaking_sort_query(Some("recommended")).expect("http sort should parse");
        let proto_requested = parse_matchmaking_sort_proto(Some(
            MatchmakingSortValue::MatchmakingSortRecommended as i32,
        ));

        assert_eq!(http_requested, proto_requested);
        assert_eq!(
            resolve_search_sort(http_requested, discovery_default, true),
            resolve_search_sort(proto_requested, discovery_default, true)
        );
        assert_eq!(
            resolve_search_sort(http_requested, discovery_default, false),
            resolve_search_sort(proto_requested, discovery_default, false)
        );
    }

    #[test]
    fn preferred_creator_ids_are_consistent_between_http_and_proto_inputs() {
        let http_set = parse_preferred_creator_ids_query(Some(" 10,11,10,12 "))
            .expect("http preferred_creator_ids should parse");
        let proto_set = normalize_preferred_creator_ids(&[10, 11, 10, 12]);

        assert_eq!(http_set, proto_set);
    }

    #[test]
    fn normalize_preferred_creator_ids_filters_non_positive_and_deduplicates() {
        let normalized = normalize_preferred_creator_ids(&[1, 2, 2, 0, -3, 5]);
        let values = normalized.expect("should keep positive ids");
        assert_eq!(values.len(), 3);
        assert!(values.contains(&1));
        assert!(values.contains(&2));
        assert!(values.contains(&5));
    }

    #[test]
    fn normalize_preferred_creator_ids_returns_none_when_empty_after_filter() {
        assert_eq!(normalize_preferred_creator_ids(&[]), None);
        assert_eq!(normalize_preferred_creator_ids(&[0, -1, -99]), None);
    }
}

//! Cross-language manifest rollout contract (MF-01 through MF-05).

use mp_dist::{
    bucketing::{bucket, select_slot},
    ReleaseSlot,
};
use serde::Deserialize;
use uuid::Uuid;

#[derive(Deserialize)]
struct Fixture {
    algorithm: String,
    seed: u64,
    vectors: Vec<Vector>,
}

#[derive(Deserialize)]
struct Vector {
    device_hash_hex: String,
    miniapp_id: Uuid,
    bucket: u8,
}

const SAMPLE_SIZE: u64 = 100_000;
const APP_A: Uuid = Uuid::from_u128(0x00112233_4455_4677_8899_aabbccddeeff);
const APP_B: Uuid = Uuid::from_u128(0xffeeddcc_bbaa_4988_8766_554433221100);

/// Map each sample index to a unique synthetic 32-byte device hash.
fn device(index: u64) -> [u8; 32] {
    let mut hash = [0xa5; 32];
    hash[..8].copy_from_slice(&index.to_le_bytes());
    hash
}

/// MF-01 keeps both the bucket and selected release stable across repeated calls.
#[test]
fn should_return_same_slot_when_same_device_and_app() {
    let hash = device(17);
    let expected_bucket = bucket(&hash, APP_A);
    let stable = slot(1, 100);
    let candidate = slot(2, 50);
    let expected_slot = select_slot(Some(&stable), Some(&candidate), expected_bucket);
    for _ in 0..1_000 {
        let actual_bucket = bucket(&hash, APP_A);
        assert_eq!(actual_bucket, expected_bucket);
        assert_eq!(
            select_slot(Some(&stable), Some(&candidate), actual_bucket),
            expected_slot
        );
    }
}

/// MF-02 allows a deviation of at most one percentage point at each rollout ratio.
#[test]
fn should_distribute_within_1pp_when_ratio_r() {
    let candidates = [1, 5, 20, 50, 99].map(|ratio| slot(2, ratio));
    let mut hits = [0_u64; 5];
    for index in 0..SAMPLE_SIZE {
        let b = bucket(&device(index), APP_A);
        for (count, candidate) in hits.iter_mut().zip(&candidates) {
            *count += u64::from(select_slot(None, Some(candidate), b).is_some());
        }
    }
    for (count, candidate) in hits.into_iter().zip(candidates) {
        let expected = SAMPLE_SIZE * u64::try_from(candidate.ratio).unwrap() / 100;
        assert!(
            count.abs_diff(expected) <= SAMPLE_SIZE / 100,
            "ratio {} yielded {count} hits",
            candidate.ratio
        );
    }
}

/// MF-03 keeps every device already admitted as a rollout increases.
#[test]
fn should_keep_device_in_candidate_when_ratio_increases() {
    let original = slot(2, 20);
    let expanded = slot(2, 50);
    for index in 0..SAMPLE_SIZE {
        let b = bucket(&device(index), APP_A);
        if select_slot(None, Some(&original), b).is_some() {
            assert!(select_slot(None, Some(&expanded), b).is_some());
        }
    }
}

/// MF-04 limits the absolute Pearson correlation of the same devices across apps.
#[test]
fn should_bucket_independently_across_apps() {
    let (mut sx, mut sy, mut sxx, mut syy, mut sxy) = (0., 0., 0., 0., 0.);
    for index in 0..SAMPLE_SIZE {
        let hash = device(index);
        let x = f64::from(bucket(&hash, APP_A));
        let y = f64::from(bucket(&hash, APP_B));
        sx += x;
        sy += y;
        sxx += x * x;
        syy += y * y;
        sxy += x * y;
    }
    let count = SAMPLE_SIZE as f64;
    let correlation =
        (count * sxy - sx * sy) / ((count * sxx - sx * sx) * (count * syy - sy * sy)).sqrt();
    assert!(correlation.abs() < 0.05, "correlation was {correlation}");
}

/// MF-05 matches all 20 vectors generated using the independent C reference.
#[test]
fn should_match_manifest_bucketing_vectors() {
    let fixture: Fixture = serde_json::from_str(include_str!(
        "../../../docs/contracts/fixtures/manifest-bucketing-vectors.json"
    ))
    .unwrap();
    assert_eq!(fixture.algorithm, "XXH64");
    assert_eq!(fixture.seed, 0);
    assert_eq!(fixture.vectors.len(), 20);
    for vector in fixture.vectors {
        let mut device_hash = [0; 32];
        hex::decode_to_slice(&vector.device_hash_hex, &mut device_hash).unwrap();
        assert_eq!(bucket(&device_hash, vector.miniapp_id), vector.bucket);
    }
}

/// Construct metadata with a distinctive version and a controlled rollout ratio.
fn slot(version_code: i64, ratio: i32) -> ReleaseSlot {
    ReleaseSlot {
        version_code,
        version_name: format!("1.0.{version_code}"),
        entry_path: "pages/index".into(),
        storage_key: format!("{version_code}.zip"),
        sha256: "00".repeat(32),
        size: 1,
        ratio,
        min_dimina: None,
    }
}

/// A cache written before the entry field was added must be loaded again from PostgreSQL.
#[test]
fn should_reject_a_cached_slot_without_release_entry_metadata() {
    let current = slot(1, 100);
    let mut cached = serde_json::to_value(&current).unwrap();
    assert_eq!(
        serde_json::from_value::<ReleaseSlot>(cached.clone()).unwrap(),
        current
    );
    cached.as_object_mut().unwrap().remove("entry_path");
    assert!(serde_json::from_value::<ReleaseSlot>(cached).is_err());
}

/// Exercise threshold equality, both extremes and each combination of active slots.
#[test]
fn should_prefer_candidate_only_below_its_threshold() {
    let stable = slot(1, 100);
    for ratio in [0, 1, 5, 20, 50, 99, 100] {
        let candidate = slot(2, ratio);
        for b in 0..100 {
            let eligible = i32::from(b) < ratio;
            assert_eq!(
                select_slot(Some(&stable), Some(&candidate), b),
                Some(if eligible { &candidate } else { &stable }),
            );
            assert_eq!(
                select_slot(None, Some(&candidate), b),
                eligible.then_some(&candidate),
            );
            assert_eq!(select_slot(Some(&stable), None, b), Some(&stable));
            assert_eq!(select_slot(None, None, b), None);
        }
    }
}

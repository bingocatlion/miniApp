//! Publish a real `UpdatesEvent::WriteQts` encrypted update for service smoke.
//!
//! The helper writes through the configured MQ backend, so the running backend
//! consumer, WebSocket `updates.getDifference`, SDK local commit, and
//! `messages.receivedQueue` confirmation path are all exercised.

#[cfg(not(feature = "mq-nats"))]
fn main() {
    eprintln!(
        "Example 'updates_publish_e2ee_qts' requires feature 'mq-nats', 'mq-kafka', 'mq-redpanda', or 'mq-robustmq'."
    );
}

#[cfg(feature = "mq-nats")]
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::env;
    use std::time::{SystemTime, UNIX_EPOCH};

    use im_protocol::protocol::{
        encrypted_file, encrypted_message, uk_update, EncryptedFile, EncryptedFileEmptyCtor,
        EncryptedMessage, EncryptedMessageCtor, UkUpdate, UpdateNewEncryptedMessageCtor,
    };
    use mp_server::mq::{
        create_adapter, KafkaConfig, Message, MqBackend, MqConfig, NatsConfig, RedpandaConfig,
        RobustMqConfig,
    };
    use mp_server::updates::types::{
        encode_event_msgpack, UpdateMessage, UpdatePartitionKey, UpdatesEvent,
    };

    const TOPIC: &str = "updates.events";

    fn parse_backend(raw: &str) -> Result<MqBackend, Box<dyn std::error::Error>> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "nats" => Ok(MqBackend::Nats),
            "kafka" => Ok(MqBackend::Kafka),
            "redpanda" => Ok(MqBackend::Redpanda),
            "robustmq" | "rabbitmq" => Ok(MqBackend::RobustMQ),
            other => Err(format!("unsupported SERVICE_MQ_BACKEND for qts helper: {other}").into()),
        }
    }

    fn parse_env_i64(name: &str, default: i64) -> Result<i64, Box<dyn std::error::Error>> {
        Ok(env::var(name)
            .ok()
            .filter(|value| !value.is_empty())
            .map(|value| value.parse::<i64>())
            .transpose()?
            .unwrap_or(default))
    }

    fn now_secs_i32() -> i32 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            .min(i32::MAX as u64) as i32
    }

    fn parse_hex_bytes(value: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let compact: String = value.chars().filter(|ch| !ch.is_whitespace()).collect();
        if compact.len() % 2 != 0 {
            return Err("ENCRYPTED_BYTES_HEX must contain an even number of hex digits".into());
        }
        let mut bytes = Vec::with_capacity(compact.len() / 2);
        for index in (0..compact.len()).step_by(2) {
            let byte = u8::from_str_radix(&compact[index..index + 2], 16)
                .map_err(|error| format!("invalid ENCRYPTED_BYTES_HEX at byte {index}: {error}"))?;
            bytes.push(byte);
        }
        Ok(bytes)
    }

    let backend = env::var("SERVICE_MQ_BACKEND")
        .ok()
        .filter(|value| !value.is_empty())
        .map(|value| parse_backend(&value))
        .transpose()?
        .unwrap_or(MqBackend::Nats);
    let endpoint = match backend {
        MqBackend::Nats => env::var("EVENT_BUS_NATS_URL")
            .or_else(|_| env::var("MQ__ENDPOINT"))
            .unwrap_or_else(|_| "nats://127.0.0.1:4222".to_string()),
        MqBackend::Kafka | MqBackend::Redpanda => env::var("EVENT_BUS_KAFKA_BROKERS")
            .or_else(|_| env::var("MQ__ENDPOINT"))
            .unwrap_or_else(|_| "127.0.0.1:9092".to_string()),
        MqBackend::RobustMQ => env::var("MQ__ENDPOINT")
            .unwrap_or_else(|_| "amqp://guest:guest@127.0.0.1:5672/%2f".to_string()),
        _ => return Err(format!("unsupported SERVICE_MQ_BACKEND: {backend:?}").into()),
    };
    let subject_prefix = env::var("EVENT_BUS_NATS_SUBJECT_PREFIX")
        .or_else(|_| env::var("MQ__NATS__SUBJECT_PREFIX"))
        .ok()
        .filter(|value| !value.is_empty());
    let use_jetstream = env::var("EVENT_BUS_NATS_JETSTREAM")
        .or_else(|_| env::var("MQ__NATS__USE_JETSTREAM"))
        .ok()
        .map(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes" | "YES"))
        .unwrap_or(true);
    let consumer_group = env::var("EVENT_BUS_KAFKA_WRITE_CONSUMER_GROUP")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            Some(format!(
                "updates-publish-e2ee-qts-{}",
                uuid::Uuid::new_v4().simple()
            ))
        });
    let kafka_compression = env::var("EVENT_BUS_KAFKA_COMPRESSION")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "none".to_string());
    let kafka_acks = env::var("EVENT_BUS_KAFKA_ACKS")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "all".to_string());

    let app_id = parse_env_i64("APP_ID", 9)?;
    let user_id = parse_env_i64("USER_ID", 42)?;
    let device_id = parse_env_i64("DEVICE_ID", 3)?;
    let qts = parse_env_i64("QTS", 1)?;
    let seq = parse_env_i64("SEQ", qts)?;
    let chat_id = parse_env_i64("CHAT_ID", 7001)?.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    let random_id = parse_env_i64("RANDOM_ID", qts)?;
    let encrypted_bytes = if let Ok(hex) = env::var("ENCRYPTED_BYTES_HEX") {
        if hex.is_empty() {
            return Err("ENCRYPTED_BYTES_HEX cannot be empty when set".into());
        }
        parse_hex_bytes(&hex)?
    } else {
        env::var("ENCRYPTED_BYTES")
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| format!("legacy-e2ee-qts-smoke-{qts}"))
            .into_bytes()
    };

    let config = MqConfig::builder()
        .backend(backend)
        .endpoint(endpoint)
        .client_id("updates-publish-e2ee-qts")
        .nats(NatsConfig {
            subject_prefix,
            use_jetstream,
            ..NatsConfig::default()
        })
        .kafka(KafkaConfig {
            group_id: consumer_group.clone(),
            acks: kafka_acks,
            compression: kafka_compression.clone(),
            ..KafkaConfig::default()
        })
        .redpanda(RedpandaConfig {
            group_id: consumer_group,
            compression: kafka_compression,
        })
        .robustmq(RobustMqConfig {
            durable: true,
            auto_delete: false,
            ..RobustMqConfig::default()
        })
        .build()
        .map_err(|error| format!("build MQ config: {error}"))?;
    let adapter = create_adapter(&config).await?;
    adapter.create_topic(TOPIC, 1, 1).await?;

    let encrypted = EncryptedMessage {
        kind: Some(encrypted_message::Kind::EncryptedMessage(
            EncryptedMessageCtor {
                random_id,
                chat_id,
                date: now_secs_i32(),
                bytes: encrypted_bytes,
                file: Some(EncryptedFile {
                    kind: Some(encrypted_file::Kind::EncryptedFileEmpty(
                        EncryptedFileEmptyCtor {},
                    )),
                }),
            },
        )),
    };
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewEncryptedMessage(
            UpdateNewEncryptedMessageCtor {
                message: Some(encrypted),
                qts: qts.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
            },
        )),
    };
    let partition = UpdatePartitionKey::Device {
        app_id,
        user_id,
        device_id,
    };
    let event = UpdatesEvent::WriteQts(UpdateMessage {
        app_id,
        channel_id: None,
        user_id,
        device_id,
        pts: 0,
        qts,
        seq,
        pts_count: 0,
        qts_count: if qts > 0 { 1 } else { 0 },
        target_device_id: Some(device_id),
        account_seq: None,
        delivery_seq: None,
        event_id: None,
        update,
    });
    let payload = encode_event_msgpack(&event)?;
    let key = partition.to_db_key();
    let message = Message::builder()
        .payload(payload)
        .key(key.as_bytes().to_vec())
        .build();

    adapter.send_message(TOPIC, message).await?;

    println!(
        "updates_publish_e2ee_qts ok: backend={backend} topic={TOPIC} partition_key={key} app_id={app_id} user_id={user_id} device_id={device_id} qts={qts} seq={seq}"
    );

    Ok(())
}

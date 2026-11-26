pub mod account_handlers;
pub mod all_stickers_handlers;
pub mod auth_handlers;
pub mod backend_callback_provider;
pub mod bot_assistant_handlers;
pub mod bots_stickers_handlers;
pub mod channel_handlers;
pub mod channel_topic;
pub mod chat_handlers;
pub mod connection_adapter;
pub mod connection_manager;
pub mod contacts_users_handlers;
pub mod cross_platform_consistency;
#[cfg(all(feature = "im", feature = "diesel-backend"))]
pub mod device_ready;
pub mod device_token_handlers;
pub mod dh_config_handlers;
pub mod dialog_state;
pub mod e2ee_handlers;
#[cfg(feature = "diesel-backend")]
mod envelope_difference_response;
#[cfg(feature = "diesel-backend")]
mod envelope_inbox_handlers;
#[cfg(feature = "diesel-backend")]
mod envelope_send_handler;
pub mod faved_stickers_handlers;
pub mod featured_stickers_handlers;
pub mod feed_handlers;
pub mod file_gateway_handlers;
pub mod gateway;
pub mod init_connection_handler;
pub mod integration;
pub mod legacy_secret_chat_handlers;
pub mod matchmaking_discovery_config;
pub mod matchmaking_handlers;
pub mod matchmaking_query_codec;
pub mod matchmaking_service;
pub mod message_history;
pub mod message_ops_handlers;
pub mod message_router;
pub mod messages_received_queue_handler;
pub mod messages_stub_handlers;
pub mod misc_stub_handlers;
pub mod models;
pub mod offline_handler;
pub mod ordering_deduplication;
#[cfg(feature = "im")]
pub mod p2p_call_handlers;
#[cfg(feature = "im")]
pub mod p2p_mailbox_handlers;
#[cfg(feature = "im")]
pub mod p2p_peer_handlers;
pub mod performance;
pub mod permission_integrator;
pub mod protocol_id_allocator;
pub mod protocol_server;
pub mod protocol_storage;
pub mod push_bridge;
pub mod recent_stickers_handlers;
pub mod repository_manager;
pub mod saved_gifs_handlers;
pub mod secure_search;
pub mod session;
pub mod storage_management;
pub mod tenant_app_scope;
pub mod transport_failure_handling;
pub mod update_state;
pub mod updates_handlers;
pub mod upload_compat_handlers;
pub mod wire2_auth;
pub mod wire2_keyset;
pub mod wire2_streams;

#[cfg(test)]
pub mod protocol_server_property_tests;

#[cfg(test)]
pub mod offline_handler_property_tests;

#[cfg(test)]
pub mod ordering_deduplication_property_tests;

#[cfg(test)]
pub mod cross_platform_consistency_property_tests;

#[cfg(test)]
pub mod transport_failure_handling_property_tests;

#[cfg(test)]
pub mod message_history_property_tests;

#[cfg(test)]
pub mod storage_management_property_tests;

#[cfg(test)]
pub mod secure_search_property_tests;

#[cfg(test)]
pub mod permission_integrator_example;

#[cfg(test)]
pub mod permission_integrator_tests;

#[cfg(test)]
pub mod repository_manager_tests;

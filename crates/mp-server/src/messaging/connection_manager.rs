//! Connects the shared IM connection directory to platform metrics.

use crate::monitoring::SystemMetrics;
use mp_im::routing::connection_manager::ConnectionMetricsSink;

pub use mp_im::routing::connection_manager::{
    Connection, ConnectionMetadata, ConnectionMetrics, ConnectionRole, MessageDeliveryError,
    UserIdLike,
};

/// Preserves the platform directory's typed access to its shared metrics instance.
pub type ConnectionManager = mp_im::routing::connection_manager::ConnectionManager<SystemMetrics>;

impl ConnectionMetricsSink for SystemMetrics {
    fn connection_delta(&self, delta: isize) {
        Self::connection_delta(self, delta);
    }

    fn message_sent(&self) {
        Self::message_sent(self);
    }

    fn message_delivered(&self) {
        Self::message_delivered(self);
    }

    fn delivery_error(&self) {
        Self::delivery_error(self);
    }
}

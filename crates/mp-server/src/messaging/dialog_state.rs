//! Compatibility exports for dialog transitions implemented by the IM crate.

pub use mp_im::routing::dialog_state::{
    apply_message_dialog_event, read_history_dialog_update, read_history_is_already_applied,
    MessageDialogEvent, ReadHistoryDialogUpdate,
};

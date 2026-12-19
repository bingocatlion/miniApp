use serde::{Deserialize, Serialize};

/// Local media-processing task status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaTaskStatus {
    Pending,
    Running,
    Cancelled,
    Completed,
    Failed,
}

impl MediaTaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Cancelled => "cancelled",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "running" => Some(Self::Running),
            "cancelled" => Some(Self::Cancelled),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// Serializable media-processing task snapshot shared by Rust, FFI, Dart and WASM APIs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaTask {
    pub task_id: String,
    pub op: String,
    pub status: MediaTaskStatus,
    pub progress: f32,
    pub input_file_id: Option<String>,
    pub output_file_id: Option<String>,
    pub output_local_path: Option<String>,
    pub result_json: Option<String>,
    pub error: Option<String>,
    /// SDK-local failure code when the task encountered a catalogued error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<i32>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl MediaTask {
    pub fn new(task_id: String, op: String, input_file_id: Option<String>, now_ms: i64) -> Self {
        Self {
            task_id,
            op,
            status: MediaTaskStatus::Pending,
            progress: 0.0,
            input_file_id,
            output_file_id: None,
            output_local_path: None,
            result_json: None,
            error: None,
            error_code: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        }
    }

    pub fn fail(mut self, message: impl Into<String>, now_ms: i64) -> Self {
        self.status = MediaTaskStatus::Failed;
        self.progress = 1.0;
        self.error = Some(message.into());
        self.error_code = None;
        self.updated_at_ms = now_ms;
        self
    }

    /// Adds a stable local failure code to the display text stored with the task.
    pub(crate) fn fail_sdk(self, error: crate::SdkError, now_ms: i64) -> Self {
        let code = error.local_error().map(|info| info.code);
        let mut failed = self.fail(error.to_string(), now_ms);
        failed.error_code = code;
        failed
    }

    pub fn complete(
        mut self,
        output_file_id: Option<String>,
        output_local_path: Option<String>,
        result_json: Option<String>,
        now_ms: i64,
    ) -> Self {
        self.status = MediaTaskStatus::Completed;
        self.progress = 1.0;
        self.output_file_id = output_file_id;
        self.output_local_path = output_local_path;
        self.result_json = result_json;
        self.error_code = None;
        self.updated_at_ms = now_ms;
        self
    }

    pub fn cancel(mut self, message: impl Into<String>, now_ms: i64) -> Self {
        self.status = MediaTaskStatus::Cancelled;
        self.progress = 1.0;
        self.error = Some(message.into());
        self.error_code = Some(9003);
        self.updated_at_ms = now_ms;
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaTaskRequest {
    pub op: String,
    pub input: Option<MediaTaskInput>,
    pub engine_policy: Option<String>,
    #[serde(default)]
    pub output: serde_json::Value,
    #[serde(default)]
    pub timeline: serde_json::Value,
    #[serde(default)]
    pub options: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaTaskInput {
    pub kind: String,
    pub file_id: Option<String>,
    pub local_path: Option<String>,
}

impl MediaTaskRequest {
    pub fn input_file_id(&self) -> Option<String> {
        self.input.as_ref().and_then(|input| {
            if input.kind == "cached_file" {
                input.file_id.clone()
            } else {
                None
            }
        })
    }

    pub fn input_local_path(&self) -> Option<String> {
        self.input.as_ref().and_then(|input| {
            if input.kind == "local_file" {
                input.local_path.clone()
            } else {
                None
            }
        })
    }
}

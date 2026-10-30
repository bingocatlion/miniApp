#![allow(dead_code)]
use std::io::Write;
use std::sync::{Arc, Mutex};

use mp_observability::layer::{ServiceInfo, Sink};

/// In-memory sink shared with the test.
#[derive(Clone, Default)]
pub struct Buf(pub Arc<Mutex<Vec<u8>>>);

impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .map_err(|_| std::io::Error::other("poisoned"))?
            .extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Buf {
    pub fn sink(&self) -> Sink {
        Arc::new(Mutex::new(self.clone()))
    }
    pub fn lines(&self) -> Vec<serde_json::Value> {
        String::from_utf8(self.0.lock().expect("lock").clone())
            .expect("utf8")
            .lines()
            .map(|l| serde_json::from_str(l).expect("json line"))
            .collect()
    }
    pub fn text(&self) -> String {
        String::from_utf8(self.0.lock().expect("lock").clone()).expect("utf8")
    }
}

pub fn info(service: &str) -> ServiceInfo {
    ServiceInfo {
        service: service.into(),
        domain: "IM".into(),
        env: "test".into(),
        region: "local".into(),
        version: "0.1.0".into(),
        hash_key: b"test-env-key".to_vec(),
    }
}

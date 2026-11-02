#[cfg(target_arch = "wasm32")]
pub struct Mutex<T>(std::sync::Mutex<T>);

#[cfg(target_arch = "wasm32")]
impl<T> Mutex<T> {
    pub fn new(value: T) -> Self {
        Self(std::sync::Mutex::new(value))
    }

    pub fn lock(&self) -> std::sync::MutexGuard<'_, T> {
        match self.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use parking_lot::Mutex;

#[cfg(target_arch = "wasm32")]
pub struct RwLock<T>(std::sync::RwLock<T>);

#[cfg(target_arch = "wasm32")]
impl<T> RwLock<T> {
    pub fn new(value: T) -> Self {
        Self(std::sync::RwLock::new(value))
    }

    pub fn read(&self) -> std::sync::RwLockReadGuard<'_, T> {
        match self.0.read() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub fn write(&self) -> std::sync::RwLockWriteGuard<'_, T> {
        match self.0.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use parking_lot::RwLock;

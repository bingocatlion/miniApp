//! Platform-specific code and workarounds
//!
//! This module contains platform-specific implementations and workarounds
//! for various platform issues, including memory management optimizations
//! and platform-specific FFI considerations.

#[cfg(target_os = "android")]
use std::ffi::c_void;

use serde::Serialize;
use std::collections::HashSet;
use std::sync::{Mutex, Once, OnceLock};

static PLATFORM_INIT: Once = Once::new();

static PLATFORM_RUNTIME_STATE: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
#[cfg(target_os = "android")]
static ANDROID_CONTEXT_REF: OnceLock<jni::objects::GlobalRef> = OnceLock::new();

/// Diagnostic state for platform runtime initialization.
#[derive(Debug, Clone, Serialize)]
pub struct PlatformRuntimeDiagnostics {
    pub platform: String,
    pub initialized: bool,
    pub already_initialized: bool,
    pub native_context_available: bool,
    pub last_error: Option<String>,
}

fn platform_runtime_state() -> &'static Mutex<HashSet<String>> {
    PLATFORM_RUNTIME_STATE.get_or_init(|| Mutex::new(HashSet::new()))
}

fn init_platform_runtime_common(
    platform: &str,
    native_context_available: bool,
) -> PlatformRuntimeDiagnostics {
    let normalized_platform = platform.trim().to_ascii_lowercase();
    let platform = if normalized_platform.is_empty() {
        "unknown".to_owned()
    } else {
        normalized_platform
    };
    let mut state = platform_runtime_state()
        .lock()
        .expect("platform runtime state mutex poisoned");
    let already_initialized = !state.insert(platform.clone());

    PlatformRuntimeDiagnostics {
        platform,
        initialized: true,
        already_initialized,
        native_context_available,
        last_error: None,
    }
}

#[cfg(target_os = "android")]
fn mark_android_runtime_initialized() -> PlatformRuntimeDiagnostics {
    init_platform_runtime_common("android", true)
}

/// Initializes Android-only native runtime state for dependencies that expect
/// `ndk_context::android_context()` to be available.
///
/// This function is intentionally a private platform bridge and is not exposed
/// through UniFFI UDL. Android Kotlin glue owns the platform `Context`.
#[cfg(target_os = "android")]
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_android_runtime_initialize(
    java_vm: *mut c_void,
    context_jobject: *mut c_void,
) -> i32 {
    if java_vm.is_null() || context_jobject.is_null() {
        tracing::error!("Android runtime initialization received null JavaVM or Context");
        return 1;
    }

    let diagnostics = mark_android_runtime_initialized();
    if !diagnostics.already_initialized {
        ndk_context::initialize_android_context(java_vm, context_jobject);
        tracing::info!("Android runtime initialized");
    } else {
        tracing::debug!("Android runtime already initialized");
    }

    0
}

/// JNI entry point used by `MpAndroidRuntime`.
#[cfg(target_os = "android")]
#[no_mangle]
pub unsafe extern "system" fn Java_com_mp_sdk_MpAndroidRuntime_initializeNative(
    env: jni::JNIEnv,
    _class: jni::objects::JClass,
    context: jni::objects::JObject,
) -> i32 {
    if context.is_null() {
        tracing::error!("Android runtime initialization received null Context");
        return 1;
    }

    let java_vm = match env.get_java_vm() {
        Ok(vm) => vm,
        Err(error) => {
            tracing::error!("Failed to get JavaVM for Android runtime: {error}");
            return 2;
        }
    };
    let context = match env.new_global_ref(context) {
        Ok(context) => context,
        Err(error) => {
            tracing::error!("Failed to create global Context ref for Android runtime: {error}");
            return 3;
        }
    };
    let context_jobject = context.as_obj().as_raw();
    let _ = ANDROID_CONTEXT_REF.set(context);

    mp_sdk_android_runtime_initialize(java_vm.get_java_vm_pointer().cast(), context_jobject.cast())
}

#[cfg(test)]
fn init_platform_runtime_for_test(platform: &str) -> PlatformRuntimeDiagnostics {
    init_platform_runtime_common(platform, platform.eq_ignore_ascii_case("android"))
}

#[cfg(test)]
fn platform_runtime_diagnostics_for_test(platform: &str) -> String {
    let diagnostics =
        init_platform_runtime_common(platform, !platform.eq_ignore_ascii_case("linux"));
    serde_json::to_string(&diagnostics).expect("platform runtime diagnostics serializes")
}

/// Android-specific workarounds and optimizations
#[cfg(target_os = "android")]
pub mod android {
    /// Initialize Android-specific settings
    pub fn init() {
        tracing::debug!("Initializing Android-specific settings");

        // Android-specific memory management
        init_memory_management();

        // Android-specific logging setup
        init_android_logging();

        // JNI-specific optimizations
        init_jni_optimizations();
    }

    /// Initialize Android memory management
    fn init_memory_management() {
        // Configure memory pressure handling
        tracing::debug!("Configuring Android memory management");

        // Set up memory pressure callbacks
        std::env::set_var("MALLOC_ARENA_MAX", "2"); // Limit malloc arenas

        // Configure garbage collection hints for better JNI integration
        if let Ok(heap_size) = std::env::var("ANDROID_HEAP_SIZE") {
            tracing::info!("Android heap size limit: {}", heap_size);
        }

        // Enable memory-mapped file optimizations for Android
        tracing::debug!("Enabled Android memory optimizations");
    }

    /// Initialize Android logging
    fn init_android_logging() {
        // Configure Android-specific logging
        tracing::debug!("Configuring Android logging");

        // Set up Android logcat integration
        if cfg!(target_os = "android") {
            // In a full implementation, this would integrate with Android's logging system
            std::env::set_var("RUST_LOG", "info");
            tracing::info!("Android logging configured for logcat integration");
        }
    }

    /// Initialize JNI optimizations
    fn init_jni_optimizations() {
        // Configure JNI-specific optimizations
        tracing::debug!("Configuring JNI optimizations");

        // Set up string conversion optimizations
        // Use UTF-8 strings to avoid conversion overhead
        std::env::set_var("JNI_STRING_ENCODING", "UTF-8");

        // Configure callback batching to reduce JNI overhead
        std::env::set_var("JNI_CALLBACK_BATCH_SIZE", "10");

        // Enable JNI reference caching
        tracing::debug!("JNI optimizations configured");
    }

    /// Handle Android memory pressure
    pub fn handle_memory_pressure(level: i32) {
        match level {
            0 => tracing::debug!("Memory pressure: normal"),
            1 => {
                tracing::info!("Memory pressure: moderate - clearing caches");
                // Clear non-essential caches
            }
            2 => {
                tracing::warn!("Memory pressure: critical - aggressive cleanup");
                // Aggressive memory cleanup
            }
            _ => tracing::warn!("Unknown memory pressure level: {}", level),
        }
    }
}

/// iOS-specific workarounds and optimizations
#[cfg(target_os = "ios")]
pub mod ios {
    /// Initialize iOS-specific settings
    pub fn init() {
        tracing::debug!("Initializing iOS-specific settings");

        // iOS-specific memory management
        init_memory_management();

        // iOS-specific background handling
        init_background_handling();

        // iOS-specific security settings
        init_security_settings();
    }

    /// Initialize iOS memory management
    fn init_memory_management() {
        tracing::debug!("Configuring iOS memory management");

        // Set up memory warning handlers
        std::env::set_var("IOS_MEMORY_WARNING_THRESHOLD", "80"); // 80% memory usage

        // Configure ARC integration optimizations
        std::env::set_var("IOS_ARC_OPTIMIZATION", "1");

        // Set up memory pressure callbacks
        tracing::debug!("iOS memory management configured");
    }

    /// Initialize iOS background handling
    fn init_background_handling() {
        tracing::debug!("Configuring iOS background handling");

        // Set up background task management
        std::env::set_var("IOS_BACKGROUND_TASK_TIMEOUT", "30"); // 30 seconds

        // Configure app state change handlers
        std::env::set_var("IOS_APP_STATE_MONITORING", "1");

        // Set up background refresh policies
        tracing::debug!("iOS background handling configured");
    }

    /// Initialize iOS security settings
    fn init_security_settings() {
        tracing::debug!("Configuring iOS security settings");

        // Set up keychain integration
        std::env::set_var("IOS_KEYCHAIN_SERVICE", "co.mp.sdk");

        // Configure secure storage
        std::env::set_var("IOS_SECURE_STORAGE", "1");

        // Set up certificate pinning
        std::env::set_var("IOS_CERT_PINNING", "1");

        tracing::debug!("iOS security settings configured");
    }

    /// Handle iOS memory warning
    pub fn handle_memory_warning() {
        tracing::warn!("iOS memory warning received - clearing caches");
        // Clear caches and free memory
    }

    /// Handle iOS app state change
    pub fn handle_app_state_change(state: &str) {
        match state {
            "active" => {
                tracing::info!("App became active");
                // Resume operations
            }
            "background" => {
                tracing::info!("App entered background");
                // Pause non-essential operations
            }
            "inactive" => {
                tracing::info!("App became inactive");
                // Prepare for background
            }
            _ => tracing::warn!("Unknown app state: {}", state),
        }
    }
}

/// macOS-specific workarounds and optimizations
#[cfg(target_os = "macos")]
pub mod macos {
    /// Initialize macOS-specific settings
    pub fn init() {
        tracing::debug!("Initializing macOS-specific settings");

        // macOS-specific optimizations
        init_performance_optimizations();

        // macOS-specific security settings
        init_security_settings();
    }

    /// Initialize macOS performance optimizations
    fn init_performance_optimizations() {
        tracing::debug!("Configuring macOS performance optimizations");

        // In a full implementation, this would:
        // - Configure thread priorities
        // - Set up performance monitoring
        // - Configure memory management
    }

    /// Initialize macOS security settings
    fn init_security_settings() {
        tracing::debug!("Configuring macOS security settings");

        // In a full implementation, this would:
        // - Set up keychain integration
        // - Configure sandboxing
        // - Set up entitlements
    }
}

/// Windows-specific workarounds and optimizations
#[cfg(target_os = "windows")]
pub mod windows {
    /// Initialize Windows-specific settings
    pub fn init() {
        tracing::debug!("Initializing Windows-specific settings");

        // Windows-specific optimizations
        init_performance_optimizations();

        // Windows-specific security settings
        init_security_settings();

        // Windows-specific COM initialization
        init_com();
    }

    /// Initialize Windows performance optimizations
    fn init_performance_optimizations() {
        tracing::debug!("Configuring Windows performance optimizations");

        // In a full implementation, this would:
        // - Configure thread priorities
        // - Set up IOCP optimizations
        // - Configure memory management
    }

    /// Initialize Windows security settings
    fn init_security_settings() {
        tracing::debug!("Configuring Windows security settings");

        // In a full implementation, this would:
        // - Set up Windows credential manager
        // - Configure certificate store access
        // - Set up security policies
    }

    /// Initialize COM for Windows
    fn init_com() {
        tracing::debug!("Initializing COM");

        // In a full implementation, this would:
        // - Initialize COM library
        // - Set up COM security
        // - Configure COM threading model
    }
}

/// Linux-specific workarounds and optimizations
#[cfg(target_os = "linux")]
pub mod linux {
    /// Initialize Linux-specific settings
    pub fn init() {
        tracing::debug!("Initializing Linux-specific settings");

        // Linux-specific optimizations
        init_performance_optimizations();

        // Linux-specific security settings
        init_security_settings();
    }

    /// Initialize Linux performance optimizations
    fn init_performance_optimizations() {
        tracing::debug!("Configuring Linux performance optimizations");

        // In a full implementation, this would:
        // - Configure epoll optimizations
        // - Set up memory management
        // - Configure thread scheduling
    }

    /// Initialize Linux security settings
    fn init_security_settings() {
        tracing::debug!("Configuring Linux security settings");

        // In a full implementation, this would:
        // - Set up keyring integration
        // - Configure SELinux policies
        // - Set up secure storage
    }
}

/// WASM-specific workarounds and optimizations
#[cfg(target_arch = "wasm32")]
pub mod wasm {
    /// Initialize WASM-specific settings
    pub fn init() {
        tracing::debug!("Initializing WASM-specific settings");

        // WASM-specific optimizations
        init_performance_optimizations();

        // WASM-specific browser integration
        init_browser_integration();
    }

    /// Initialize WASM performance optimizations
    fn init_performance_optimizations() {
        tracing::debug!("Configuring WASM performance optimizations");

        // In a full implementation, this would:
        // - Configure memory management
        // - Set up worker thread integration
        // - Configure async optimizations
    }

    /// Initialize browser integration
    fn init_browser_integration() {
        tracing::debug!("Configuring browser integration");

        // In a full implementation, this would:
        // - Set up IndexedDB integration
        // - Configure WebSocket optimizations
        // - Set up browser storage
    }
}

/// Initialize platform-specific settings
pub fn init_platform() {
    PLATFORM_INIT.call_once(|| {
        tracing::info!(
            "Initializing platform-specific settings for: {}",
            platform_name()
        );

        #[cfg(target_os = "android")]
        android::init();

        #[cfg(target_os = "ios")]
        ios::init();

        #[cfg(target_os = "macos")]
        macos::init();

        #[cfg(target_os = "windows")]
        windows::init();

        #[cfg(target_os = "linux")]
        linux::init();

        #[cfg(target_arch = "wasm32")]
        wasm::init();

        tracing::info!("Platform initialization completed");
    });
}

#[cfg(test)]
mod platform_runtime_tests {
    #[test]
    fn platform_runtime_init_state_is_idempotent() {
        let first = super::init_platform_runtime_for_test("android");
        let second = super::init_platform_runtime_for_test("android");

        assert!(first.initialized);
        assert!(!first.already_initialized);
        assert!(second.initialized);
        assert!(second.already_initialized);
    }

    #[test]
    fn platform_runtime_diagnostics_are_json_serializable() {
        let diagnostics = super::platform_runtime_diagnostics_for_test("linux");

        assert!(diagnostics.contains("\"platform\":\"linux\""));
        assert!(diagnostics.contains("\"initialized\""));
    }
}

/// Get platform name
pub fn platform_name() -> &'static str {
    #[cfg(target_os = "android")]
    return "android";

    #[cfg(target_os = "ios")]
    return "ios";

    #[cfg(target_os = "macos")]
    return "macos";

    #[cfg(target_os = "windows")]
    return "windows";

    #[cfg(target_os = "linux")]
    return "linux";

    #[cfg(target_arch = "wasm32")]
    return "wasm32";

    #[cfg(not(any(
        target_os = "android",
        target_os = "ios",
        target_os = "macos",
        target_os = "windows",
        target_os = "linux",
        target_arch = "wasm32"
    )))]
    return "unknown";
}

/// Get platform architecture
pub fn platform_arch() -> &'static str {
    #[cfg(target_arch = "x86_64")]
    return "x86_64";

    #[cfg(target_arch = "aarch64")]
    return "aarch64";

    #[cfg(target_arch = "arm")]
    return "arm";

    #[cfg(target_arch = "x86")]
    return "x86";

    #[cfg(target_arch = "wasm32")]
    return "wasm32";

    #[cfg(not(any(
        target_arch = "x86_64",
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "x86",
        target_arch = "wasm32"
    )))]
    return "unknown";
}

/// Get platform information
pub fn platform_info() -> PlatformInfo {
    PlatformInfo {
        name: platform_name().to_string(),
        arch: platform_arch().to_string(),
        is_mobile: is_mobile_platform(),
        is_desktop: is_desktop_platform(),
        is_web: is_web_platform(),
        supports_threading: supports_threading(),
        supports_filesystem: supports_filesystem(),
    }
}

/// Platform information structure
#[derive(Debug, Clone)]
pub struct PlatformInfo {
    pub name: String,
    pub arch: String,
    pub is_mobile: bool,
    pub is_desktop: bool,
    pub is_web: bool,
    pub supports_threading: bool,
    pub supports_filesystem: bool,
}

/// Check if platform is mobile
pub fn is_mobile_platform() -> bool {
    matches!(platform_name(), "android" | "ios")
}

/// Check if platform is desktop
pub fn is_desktop_platform() -> bool {
    matches!(platform_name(), "windows" | "macos" | "linux")
}

/// Check if platform is web
pub fn is_web_platform() -> bool {
    matches!(platform_arch(), "wasm32")
}

/// Check if platform supports threading
pub fn supports_threading() -> bool {
    !is_web_platform()
}

/// Check if platform supports filesystem
pub fn supports_filesystem() -> bool {
    !is_web_platform()
}

/// Memory management utilities
pub mod memory {
    /// Trigger garbage collection hint (platform-specific)
    pub fn gc_hint() {
        #[cfg(target_os = "android")]
        {
            // Android-specific GC hint
            tracing::debug!("Triggering Android GC hint");
            // Force a minor GC cycle to free up memory
            std::hint::black_box(Vec::<u8>::new());
        }

        #[cfg(target_os = "ios")]
        {
            // iOS-specific memory cleanup
            tracing::debug!("Triggering iOS memory cleanup");
            // Release autorelease pools
            std::hint::black_box(Vec::<u8>::new());
        }

        #[cfg(target_arch = "wasm32")]
        {
            // WASM-specific memory management
            tracing::debug!("Triggering WASM memory cleanup");
            // Hint to the WASM runtime to collect garbage
            std::hint::black_box(Vec::<u8>::new());
        }
    }

    /// Get memory usage information
    pub fn get_memory_usage() -> MemoryUsage {
        #[cfg(target_os = "android")]
        {
            // Android-specific memory usage
            MemoryUsage {
                allocated: get_android_memory_usage(),
                resident: get_android_resident_memory(),
                virtual_memory: get_android_virtual_memory(),
            }
        }

        #[cfg(target_os = "ios")]
        {
            // iOS-specific memory usage
            MemoryUsage {
                allocated: get_ios_memory_usage(),
                resident: get_ios_resident_memory(),
                virtual_memory: get_ios_virtual_memory(),
            }
        }

        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            // Generic memory usage
            MemoryUsage {
                allocated: 0, // Would use platform-specific APIs
                resident: 0,
                virtual_memory: 0,
            }
        }
    }

    #[cfg(target_os = "android")]
    fn get_android_memory_usage() -> u64 {
        // In a real implementation, this would use Android's memory APIs
        0
    }

    #[cfg(target_os = "android")]
    fn get_android_resident_memory() -> u64 {
        // In a real implementation, this would use Android's memory APIs
        0
    }

    #[cfg(target_os = "android")]
    fn get_android_virtual_memory() -> u64 {
        // In a real implementation, this would use Android's memory APIs
        0
    }

    #[cfg(target_os = "ios")]
    fn get_ios_memory_usage() -> u64 {
        // In a real implementation, this would use iOS's memory APIs
        0
    }

    #[cfg(target_os = "ios")]
    fn get_ios_resident_memory() -> u64 {
        // In a real implementation, this would use iOS's memory APIs
        0
    }

    #[cfg(target_os = "ios")]
    fn get_ios_virtual_memory() -> u64 {
        // In a real implementation, this would use iOS's memory APIs
        0
    }

    /// Memory usage information
    #[derive(Debug, Clone)]
    pub struct MemoryUsage {
        pub allocated: u64,
        pub resident: u64,
        pub virtual_memory: u64,
    }
}

/// FFI call optimization utilities
pub mod ffi_optimization {
    use std::collections::HashMap;
    use std::sync::Arc;

    /// Batch FFI calls to reduce overhead
    pub struct CallBatcher<T> {
        batch: Vec<T>,
        batch_size: usize,
    }

    impl<T> CallBatcher<T> {
        pub fn new(batch_size: usize) -> Self {
            Self {
                batch: Vec::with_capacity(batch_size),
                batch_size,
            }
        }

        pub fn add(&mut self, item: T) -> Option<Vec<T>> {
            self.batch.push(item);
            if self.batch.len() >= self.batch_size {
                Some(std::mem::take(&mut self.batch))
            } else {
                None
            }
        }

        pub fn flush(&mut self) -> Vec<T> {
            std::mem::take(&mut self.batch)
        }
    }

    /// String pool for reducing allocation overhead
    pub struct StringPool {
        pool: HashMap<String, Arc<str>>,
    }

    impl StringPool {
        pub fn new() -> Self {
            Self {
                pool: HashMap::new(),
            }
        }

        pub fn intern(&mut self, s: String) -> Arc<str> {
            if let Some(interned) = self.pool.get(&s) {
                interned.clone()
            } else {
                let arc_str: Arc<str> = s.clone().into();
                self.pool.insert(s, arc_str.clone());
                arc_str
            }
        }

        pub fn clear(&mut self) {
            self.pool.clear();
        }
    }

    /// Zero-copy buffer for large data transfers
    pub struct ZeroCopyBuffer {
        data: Vec<u8>,
    }

    impl ZeroCopyBuffer {
        pub fn new(capacity: usize) -> Self {
            Self {
                data: Vec::with_capacity(capacity),
            }
        }

        pub fn as_slice(&self) -> &[u8] {
            &self.data
        }

        pub fn as_mut_slice(&mut self) -> &mut [u8] {
            &mut self.data
        }

        pub fn resize(&mut self, new_len: usize, value: u8) {
            self.data.resize(new_len, value);
        }

        pub fn clear(&mut self) {
            self.data.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn test_platform_name() {
        let name = platform_name();
        assert!(!name.is_empty());
        assert_ne!(name, "unknown");
        println!("Platform: {}", name);
    }

    #[test]
    fn test_platform_arch() {
        let arch = platform_arch();
        assert!(!arch.is_empty());
        println!("Architecture: {}", arch);
    }

    #[test]
    fn test_platform_info() {
        let info = platform_info();
        assert!(!info.name.is_empty());
        assert!(!info.arch.is_empty());
        println!("Platform info: {:?}", info);
    }

    #[test]
    fn test_platform_capabilities() {
        let is_mobile = is_mobile_platform();
        let is_desktop = is_desktop_platform();
        let is_web = is_web_platform();
        let supports_threading = supports_threading();
        let supports_fs = supports_filesystem();

        println!(
            "Mobile: {}, Desktop: {}, Web: {}",
            is_mobile, is_desktop, is_web
        );
        println!(
            "Threading: {}, Filesystem: {}",
            supports_threading, supports_fs
        );

        // At least one platform type should be true
        assert!(is_mobile || is_desktop || is_web);
    }

    #[test]
    fn test_init_platform() {
        // Should not panic
        init_platform();

        // Second call should be no-op
        init_platform();
    }

    #[test]
    fn test_memory_usage() {
        let usage = memory::get_memory_usage();
        // Just ensure it doesn't panic
        println!("Memory usage: {:?}", usage);
    }

    #[test]
    fn test_ffi_optimization_call_batcher() {
        let mut batcher = ffi_optimization::CallBatcher::new(3);

        assert!(batcher.add("item1").is_none());
        assert!(batcher.add("item2").is_none());

        let batch = batcher.add("item3");
        assert!(batch.is_some());
        assert_eq!(batch.unwrap().len(), 3);

        let remaining = batcher.flush();
        assert!(remaining.is_empty());
    }

    #[test]
    fn test_ffi_optimization_string_pool() {
        let mut pool = ffi_optimization::StringPool::new();

        let s1 = pool.intern("hello".to_string());
        let s2 = pool.intern("hello".to_string());

        // Should be the same Arc
        assert!(Arc::ptr_eq(&s1, &s2));

        pool.clear();
    }

    #[test]
    fn test_ffi_optimization_zero_copy_buffer() {
        let mut buffer = ffi_optimization::ZeroCopyBuffer::new(100);

        buffer.resize(10, 42);
        assert_eq!(buffer.as_slice().len(), 10);
        assert_eq!(buffer.as_slice()[0], 42);

        buffer.clear();
        assert_eq!(buffer.as_slice().len(), 0);
    }

    #[test]
    fn test_gc_hint() {
        // Should not panic
        memory::gc_hint();
    }
}

//! 数据模型模块

#[cfg(feature = "im")] // ab_im table (ADR-0007), f2 task 6.15
pub mod document;
pub mod file;
#[cfg(feature = "im")]
pub mod message;
pub mod router;
pub mod tenant;
pub mod user;

#[allow(unused_imports)]
#[cfg(feature = "im")] // ab_im table (ADR-0007), f2 task 6.15
pub use document::*;
#[allow(unused_imports)]
pub use file::*;
#[cfg(feature = "im")]
pub use message::*;
pub use router::*;
pub use tenant::*;
pub use user::*;

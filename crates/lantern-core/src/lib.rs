//! Domain types shared across Lantern crates.
//!
//! Nothing here performs I/O. Persistence lives in `lantern-store`, terminal handling in
//! `lantern-term`, and session flow in `lantern-server`.

pub mod console;
pub mod file;
pub mod message;
pub mod node;
pub mod user;

pub use file::{size_k, FileArea, FileAreaId, FileAreaSummary, FileEntry};
pub use message::{
    quote_lines, reply_subject, AreaId, AreaSummary, Message, MessageArea, MessageId, NewMessage,
    TO_ALL,
};
pub use node::{NodeActivity, NodeNumber, NodeSummary};
pub use user::{
    normalize_user_name, validate_user_name, AccessLevel, AnsiCompat, HelpLevel, NameError,
    NewUser, User, UserId, MAX_NAME_LEN, RESERVED_NAMES,
};

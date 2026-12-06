//! Terminal layer for Lantern: CP437/UTF-8 output, ANSI colour, key decoding, and the
//! Searchlight-style lightbar and form widgets.

pub mod color;
pub mod cp437;
pub mod embedded;
pub mod input;
pub mod markup;
pub mod session;
pub mod terminal;
pub mod theme;
pub mod widgets;

pub use color::{Attr, Color};
pub use input::Key;
pub use session::{charset_for_term, Charset, Session, TermInfo};
pub use terminal::{Interrupt, OutputTap, TermError, TermResult, Terminal};
pub use theme::Theme;

//! The one place for [MEPHEDRONE]'s privacy code. The desktop app uses it directly, Discord's page as WebAssembly
//! (native/web), and Discord Phoenix through a Sunbird plugin (native/phoenix). It does no input or output:
//! random numbers, clocks and files come from whoever calls it.
#![forbid(unsafe_code)]

pub mod links;
pub mod photo;
pub mod pin;
pub mod seal;
pub mod stretch;

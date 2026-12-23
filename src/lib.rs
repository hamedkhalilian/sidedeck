//! SideDeck: one folder of small JSON files is the whole database.
//!
//! * `store`  reads and writes those files safely from several processes
//! * `when`   turns "14:00", "tomorrow 9:00", "+30m" into a date and time
//! * `mcp`    lets Claude chats call us as a tool
//! * `hook`   turns Claude Code events into a chat status
//! * `setup`  connects the above to the Claude apps
pub mod hook;
pub mod mcp;
pub mod setup;
pub mod store;
pub mod when;

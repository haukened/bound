//! Throwaway server for prototypes P1 to P3. It is not the Bound relay: it checks one shared
//! token instead of device signatures, and doesn't understand the transfer format.
pub mod client_ip;
pub mod config;
pub mod http;
pub mod log;
pub mod store;

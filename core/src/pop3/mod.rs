//! POP3 client for the serial sync worker and connection diagnostics.
//!
//! One [`Session`] is one TCP (or TLS) connection. Nothing here retries a
//! command by itself: the caller owns the round, its timeout and its backoff.

mod client;

pub(crate) use client::{Pop3Error, Pop3Login, connect};

#[cfg(test)]
pub(crate) mod fake_server;

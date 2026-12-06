//! POP3 client, identity and round helpers for the serial sync worker.
//!
//! One [`Session`] is one TCP (or TLS) connection. Nothing here retries a
//! command by itself: the caller owns the round, its timeout and its backoff.

mod client;
pub(crate) mod identity;

pub(crate) use client::{ListedMessage, Pop3Error, Pop3Login, Session, connect};

#[cfg(test)]
pub(crate) mod fake_server;

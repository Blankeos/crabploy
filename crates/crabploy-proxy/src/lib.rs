//! Throwaway spike for ADR 0012. Not the product.
//!
//! Question it answers: can a small Rust proxy do (1) TLS + ACME with renewal,
//! (2) host routing, (3) a zero-downtime swap with draining, and
//! (4) never swap in a broken target, in one small process?

pub mod acme;
pub mod gate;
pub mod health;
pub mod page;
pub mod router;
pub mod server;
pub mod tls;

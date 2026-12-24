//! End-to-end tests over HTTP against a real PostgreSQL. One program, so that they share it.
mod account;
mod authorization;
mod blobs;
mod closing;
mod deleted_blobs;
mod log;
mod pairing;
mod passkey;
mod relay;
mod service;
mod sign_out;
mod support;

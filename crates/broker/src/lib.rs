//! Brokerage integration: client, normalised portfolio model
//! (accounts, balances, positions, orders, activity), secure credential storage,
//! an offline simulated portfolio and a local paper-trading [`demo`] account.
//!
//! Order entry is in [`trading`]: every order is previewed with an order-impact check
//! before it can be placed, and the terminal gates live orders behind an explicit setting.

pub mod client;
pub mod demo;
pub mod model;
pub mod sample;
pub mod secrets;
pub mod trading;

pub use client::{ACTIVITY_DAYS, BrokerClient, ORDER_DAYS};
pub use model::{Account, Activity, Connection, InstrumentKind, Order, Portfolio, Position, Totals};
pub use secrets::{Credentials, SecretStore};

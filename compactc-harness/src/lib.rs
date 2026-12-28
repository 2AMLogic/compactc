//! `compactc-harness` — black-box differential testing of compactc models
//! against an external ngspice binary.
//!
//! A [`Deck`] is a netlist plus the OSDI shared objects it loads with
//! `pre_osdi`. [`Harness::run`] runs one [`Analysis`] on a deck in a scratch
//! directory and parses the `.raw` file ngspice writes; [`Harness::compare`]
//! runs two decks that differ in their models and holds their vectors to one
//! [`Tolerance`].

pub mod compare;
pub mod deck;
pub mod error;
pub mod harness;
pub mod ngspice;
pub mod raw;

pub use compare::{
    Compare, CompareError, Comparison, Component, Mismatch, Side, SignalComparison, Tolerance,
};
pub use deck::{AcScale, Analysis, Deck, DeckError, RawFormat};
pub use error::Error;
pub use harness::{compile_openvaf, Harness};
pub use ngspice::{DiscoveryError, Ngspice};
pub use raw::{ParseError, RawData, Sample, Signal, Variable};

//! The system disk after a total loss (V-398): what it looked like is
//! recorded every night (`layout`), and `axiom restore system` builds it
//! again from a live system (`restore`).

pub mod layout;
pub mod restore;
#[cfg(test)]
mod tests;

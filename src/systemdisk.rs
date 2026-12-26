//! The system disk after a total loss (V-398): what it looked like is
//! recorded every night (`layout`), and `axiom restore system` builds it
//! again from a live system (`restore`), from Borg or from the second copy on
//! the data disk (`copy`, V-421).

pub mod copy;
pub mod layout;
pub mod restore;
#[cfg(test)]
mod tests;

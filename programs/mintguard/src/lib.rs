pub mod constants;
pub mod error;
pub mod state;

use anchor_lang::prelude::*;

pub use constants::*;
pub use state::*;

declare_id!("4WedZsYFQtY9QFZzPebNekpJMD2ewocUkijvGTpgn4oq");

#[program]
pub mod mintguard {}

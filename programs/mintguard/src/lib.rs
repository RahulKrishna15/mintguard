pub mod constants;
pub mod error;
pub mod instructions;
pub mod state;

use anchor_lang::prelude::*;

pub use constants::*;
pub use instructions::*;
pub use state::*;

declare_id!("C8aMyjfk4RTBJhj5Ugj9RynJyJni1XzAVx3cuFyxCHrU");

#[program]
pub mod mintguard {
    use super::*;

    /// IX-01: hand the mint authority to MintGuard and record minter, attestors and window.
    pub fn register_token(
        ctx: Context<RegisterToken>,
        minter: Pubkey,
        attestors: [Pubkey; 3],
        staleness_window: i64,
    ) -> Result<()> {
        instructions::register_token::handle_register_token(ctx, minter, attestors, staleness_window)
    }

    /// IX-02: two different registered attestors publish the latest reserve amount.
    pub fn post_attestation(ctx: Context<PostAttestation>, amount: u64, timestamp: i64) -> Result<()> {
        instructions::post_attestation::handle_post_attestation(ctx, amount, timestamp)
    }

    /// IX-03: the minter mints, only if a fresh attestation covers the new supply.
    pub fn mint_tokens(ctx: Context<MintTokens>, amount: u64) -> Result<()> {
        instructions::mint_tokens::handle_mint_tokens(ctx, amount)
    }
}

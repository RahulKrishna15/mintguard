use anchor_lang::prelude::*;

use crate::{error::MintGuardError, Config, Reserve, CONFIG_SEED, RESERVE_SEED};

#[derive(Accounts)]
pub struct PostAttestation<'info> {
    pub attestor_a: Signer<'info>,
    pub attestor_b: Signer<'info>,

    // The mint is not passed in: the config already records it, and the seeds
    // check that config and reserve both belong to that same mint.
    #[account(seeds = [CONFIG_SEED, config.mint.as_ref()], bump = config.bump)]
    pub config: Account<'info, Config>,

    #[account(mut, seeds = [RESERVE_SEED, config.mint.as_ref()], bump = reserve.bump)]
    pub reserve: Account<'info, Reserve>,
}

pub fn handle_post_attestation(ctx: Context<PostAttestation>, amount: u64, timestamp: i64) -> Result<()> {
    let a = ctx.accounts;
    let (x, y) = (a.attestor_a.key(), a.attestor_b.key());

    // REQ-08: the same attestor passed twice is one signature, not two.
    require_keys_neq!(x, y, MintGuardError::NotEnoughAttestors);

    // REQ-07: both signers must be registered attestors.
    require!(a.config.is_attestor(&x) && a.config.is_attestor(&y), MintGuardError::NotAttestor);

    // REQ-10: each attestation must be newer than the stored one.
    require!(timestamp > a.reserve.timestamp, MintGuardError::TimestampNotNewer);

    // REQ-11: an attestation cannot be dated after the current on-chain time.
    require!(timestamp <= Clock::get()?.unix_timestamp, MintGuardError::TimestampInFuture);

    // REQ-09: replace the previous record.
    a.reserve.amount = amount;
    a.reserve.timestamp = timestamp;
    Ok(())
}

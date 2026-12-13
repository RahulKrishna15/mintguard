use anchor_lang::prelude::*;
use anchor_spl::token::{self, Mint, MintTo, Token, TokenAccount};

use crate::{error::MintGuardError, Config, Reserve, CONFIG_SEED, RESERVE_SEED};

#[derive(Accounts)]
pub struct MintTokens<'info> {
    pub minter: Signer<'info>,

    #[account(
        seeds = [CONFIG_SEED, mint.key().as_ref()],
        bump = config.bump,
        has_one = minter @ MintGuardError::NotMinter, // REQ-12
        has_one = mint,
    )]
    pub config: Account<'info, Config>,

    #[account(seeds = [RESERVE_SEED, mint.key().as_ref()], bump = reserve.bump)]
    pub reserve: Account<'info, Reserve>,

    #[account(mut)]
    pub mint: Account<'info, Mint>,

    #[account(mut, token::mint = mint)]
    pub recipient_token_account: Account<'info, TokenAccount>,

    pub token_program: Program<'info, Token>,
}

pub fn handle_mint_tokens(ctx: Context<MintTokens>, amount: u64) -> Result<()> {
    let a = ctx.accounts;

    // REQ-17
    require!(amount > 0, MintGuardError::ZeroAmount);

    // REQ-14: timestamp 0 means no attestation has been posted yet.
    require!(a.reserve.timestamp != 0, MintGuardError::NoAttestation);

    // REQ-15: the attestation must be no older than the staleness window.
    let age = Clock::get()?.unix_timestamp.saturating_sub(a.reserve.timestamp);
    require!(age <= a.config.staleness_window, MintGuardError::StaleAttestation);

    // REQ-16 / REQ-18: the supply after this mint must stay within reserves.
    // Overflow can only mean "far above reserves", so it maps to the same error.
    let new_supply = a.mint.supply.checked_add(amount).ok_or(MintGuardError::ExceedsReserves)?;
    require!(new_supply <= a.reserve.amount, MintGuardError::ExceedsReserves);

    // REQ-13: the config PDA is the mint authority, so it signs the CPI.
    let mint_key = a.mint.key();
    let seeds: &[&[u8]] = &[CONFIG_SEED, mint_key.as_ref(), &[a.config.bump]];
    token::mint_to(
        CpiContext::new_with_signer(
            a.token_program.key(),
            MintTo {
                mint: a.mint.to_account_info(),
                to: a.recipient_token_account.to_account_info(),
                authority: a.config.to_account_info(),
            },
            &[seeds],
        ),
        amount,
    )
}

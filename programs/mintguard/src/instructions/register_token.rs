use anchor_lang::prelude::*;
use anchor_spl::token::{self, spl_token::instruction::AuthorityType, Mint, SetAuthority, Token};

use crate::{error::MintGuardError, Config, Reserve, CONFIG_SEED, RESERVE_SEED};

#[derive(Accounts)]
pub struct RegisterToken<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,

    #[account(mut)]
    pub mint: Account<'info, Mint>,

    // init_if_needed instead of init: a second registration then reaches the handler
    // and fails with AlreadyRegistered rather than a generic "account in use" error.
    #[account(
        init_if_needed,
        payer = admin,
        space = 8 + Config::INIT_SPACE,
        seeds = [CONFIG_SEED, mint.key().as_ref()],
        bump,
    )]
    pub config: Account<'info, Config>,

    #[account(
        init_if_needed,
        payer = admin,
        space = 8 + Reserve::INIT_SPACE,
        seeds = [RESERVE_SEED, mint.key().as_ref()],
        bump,
    )]
    pub reserve: Account<'info, Reserve>,

    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}

pub fn handle_register_token(
    ctx: Context<RegisterToken>,
    minter: Pubkey,
    attestors: [Pubkey; 3],
    staleness_window: i64,
) -> Result<()> {
    let a = ctx.accounts;

    // REQ-04: a stored admin means this mint was registered before.
    require_keys_eq!(a.config.admin, Pubkey::default(), MintGuardError::AlreadyRegistered);

    // REQ-01: only the token's current mint authority may hand it over.
    require!(
        a.mint.mint_authority == Some(a.admin.key()).into(),
        MintGuardError::NotMintAuthority
    );

    // REQ-05: three different attestors, so 2-of-3 really means two people.
    require!(
        attestors[0] != attestors[1] && attestors[0] != attestors[2] && attestors[1] != attestors[2],
        MintGuardError::DuplicateAttestors
    );

    // REQ-06: a negative window is as unusable as zero, so both are refused.
    require!(staleness_window > 0, MintGuardError::ZeroWindow);

    // REQ-03: record minter, attestors and window.
    a.config.set_inner(Config {
        admin: a.admin.key(),
        mint: a.mint.key(),
        minter,
        attestors,
        staleness_window,
        bump: ctx.bumps.config,
    });
    // timestamp 0 = no attestation yet
    a.reserve.set_inner(Reserve { amount: 0, timestamp: 0, bump: ctx.bumps.reserve });

    // REQ-02 / REQ-19: move the mint authority to the config PDA.
    // After this, only MintGuard can mint the token.
    token::set_authority(
        CpiContext::new(
            a.token_program.key(),
            SetAuthority {
                current_authority: a.admin.to_account_info(),
                account_or_mint: a.mint.to_account_info(),
            },
        ),
        AuthorityType::MintTokens,
        Some(a.config.key()),
    )
}

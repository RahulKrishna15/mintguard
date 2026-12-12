use anchor_lang::prelude::*;

/// PDA ["config", mint]. Created by IX-01. Read by IX-02, IX-03.
/// It is also the token's mint authority after registration.
#[account]
#[derive(InitSpace)]
pub struct Config {
    pub admin: Pubkey,
    pub mint: Pubkey,
    pub minter: Pubkey,
    pub attestors: [Pubkey; 3],
    /// Seconds an attestation stays usable for minting.
    pub staleness_window: i64,
    pub bump: u8,
}

impl Config {
    pub fn is_attestor(&self, key: &Pubkey) -> bool {
        self.attestors.contains(key)
    }
}

/// PDA ["reserve", mint]. Created by IX-01 (amount 0, timestamp 0 = no attestation yet),
/// replaced by every accepted IX-02.
#[account]
#[derive(InitSpace)]
pub struct Reserve {
    /// Token base units (6 decimals).
    pub amount: u64,
    /// Unix timestamp of the attestation.
    pub timestamp: i64,
    pub bump: u8,
}

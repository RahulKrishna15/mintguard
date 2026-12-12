use anchor_lang::prelude::*;

#[error_code]
pub enum MintGuardError {
    // register_token (IX-01)
    #[msg("Signer is not the token's current mint authority")] // REQ-01
    NotMintAuthority,
    #[msg("Token is already registered")] // REQ-04
    AlreadyRegistered,
    #[msg("The three attestors must all be different")] // REQ-05
    DuplicateAttestors,
    #[msg("Staleness window must be greater than zero")] // REQ-06
    ZeroWindow,

    // post_attestation (IX-02)
    #[msg("Signer is not a registered attestor")] // REQ-07
    NotAttestor,
    #[msg("Two different registered attestors must sign")] // REQ-08
    NotEnoughAttestors,
    #[msg("Attestation timestamp is not newer than the stored one")] // REQ-10
    TimestampNotNewer,
    #[msg("Attestation timestamp is in the future")] // REQ-11
    TimestampInFuture,

    // mint_tokens (IX-03)
    #[msg("Signer is not the registered minter")] // REQ-12
    NotMinter,
    #[msg("No reserve attestation has been posted yet")] // REQ-14
    NoAttestation,
    #[msg("Latest reserve attestation is older than the staleness window")] // REQ-15
    StaleAttestation,
    #[msg("Supply after minting would exceed attested reserves")] // REQ-16
    ExceedsReserves,
    #[msg("Mint amount must be greater than zero")] // REQ-17
    ZeroAmount,
}

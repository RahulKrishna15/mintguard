//! IX-03 mint_tokens: REQ-12 to REQ-17.

mod common;

use {
    anchor_lang::prelude::Pubkey,
    common::*,
    litesvm_token::{CreateAssociatedTokenAccount, CreateMint},
    mintguard::error::MintGuardError,
    solana_signer::Signer,
};

const NOW: i64 = 1_765_000_000; // a realistic unix time for the on-chain clock
const HOUR: i64 = 60 * 60;

/// Registered token, clock at NOW, and a recipient R with a token account.
fn setup() -> (Env, Pubkey) {
    let mut e = Env::new();
    e.register().unwrap();
    e.set_time(NOW);
    let r = Pubkey::new_unique();
    let r_ata = e.token_account_for(&r);
    (e, r_ata)
}

/// Spec starting point: reserves 1,000 attested now, supply already 900.
fn supply_900_reserves_1000() -> (Env, Pubkey) {
    let (mut e, r) = setup();
    e.attest(1_000, NOW).unwrap();
    let other = e.token_account_for(&Pubkey::new_unique());
    e.mint_to(&other, 900).unwrap();
    assert_eq!(e.supply(), 900);
    (e, r)
}

#[test]
fn req12_only_the_minter_can_mint() {
    let (mut e, r) = supply_900_reserves_1000();
    let w = funded(&mut e.svm);
    let admin = e.admin.insecure_clone();
    let attestor = e.attestors[0].insecure_clone();

    // A random wallet, the issuer admin and an attestor are all refused.
    for signer in [&w, &admin, &attestor] {
        assert_error(e.mint_as(signer, &r, 1), MintGuardError::NotMinter);
    }

    assert_eq!(e.supply(), 900);
    assert_eq!(e.balance(&r), 0);
}

#[test]
fn req13_mint_delivers_tokens_and_raises_supply() {
    let (mut e, r) = supply_900_reserves_1000();

    e.mint_to(&r, 100).unwrap();

    assert_eq!(e.balance(&r), 100);
    assert_eq!(e.supply(), 1_000);
}

#[test]
fn req14_no_attestation_yet_is_refused() {
    let (mut e, r) = setup();

    assert_error(e.mint_to(&r, 1), MintGuardError::NoAttestation);

    assert_eq!(e.supply(), 0);
}

#[test]
fn req15_attestation_older_than_window_is_refused() {
    let (mut e, r) = setup();
    e.attest(1_000, NOW).unwrap();

    e.set_time(NOW + 25 * HOUR); // 24h window, 25h-old attestation

    assert_error(e.mint_to(&r, 1), MintGuardError::StaleAttestation);
    assert_eq!(e.supply(), 0);
}

#[test]
fn req15_attestation_exactly_window_old_is_accepted() {
    let (mut e, r) = setup();
    e.attest(1_000, NOW).unwrap();

    e.set_time(NOW + WINDOW);
    e.mint_to(&r, 1).unwrap();

    e.set_time(NOW + WINDOW + 1);
    assert_error(e.mint_to(&r, 1), MintGuardError::StaleAttestation);

    assert_eq!(e.supply(), 1);
}

#[test]
fn req15_fresh_attestation_restarts_minting() {
    let (mut e, r) = setup();
    e.attest(1_000, NOW).unwrap();
    e.set_time(NOW + 25 * HOUR);
    assert_error(e.mint_to(&r, 1), MintGuardError::StaleAttestation);

    e.attest(1_000, NOW + 25 * HOUR).unwrap();

    e.mint_to(&r, 1).unwrap();
    assert_eq!(e.supply(), 1);
}

#[test]
fn req16_mint_above_reserves_is_refused() {
    let (mut e, r) = supply_900_reserves_1000();

    assert_error(e.mint_to(&r, 101), MintGuardError::ExceedsReserves);

    assert_eq!(e.supply(), 900);
    assert_eq!(e.balance(&r), 0);
}

#[test]
fn req16_reserves_below_supply_stops_minting() {
    let (mut e, r) = supply_900_reserves_1000();

    e.set_time(NOW + 10);
    e.attest(800, NOW + 10).unwrap(); // backing drops below the 900 supply

    assert_error(e.mint_to(&r, 1), MintGuardError::ExceedsReserves);
    assert_eq!(e.supply(), 900);
}

#[test]
fn req16_huge_amount_does_not_overflow() {
    let (mut e, r) = supply_900_reserves_1000();

    assert_error(e.mint_to(&r, u64::MAX), MintGuardError::ExceedsReserves);

    assert_eq!(e.supply(), 900);
}

#[test]
fn req17_zero_amount_is_refused() {
    let (mut e, r) = supply_900_reserves_1000();

    assert_error(e.mint_to(&r, 0), MintGuardError::ZeroAmount);

    assert_eq!(e.supply(), 900);
}

#[test]
fn recipient_account_for_another_mint_is_refused() {
    let (mut e, _) = supply_900_reserves_1000();
    let admin = e.admin.insecure_clone();
    let other_mint = CreateMint::new(&mut e.svm, &admin).decimals(6).send().unwrap();
    let wrong_ata = CreateAssociatedTokenAccount::new(&mut e.svm, &admin, &other_mint)
        .owner(&admin.pubkey())
        .send()
        .unwrap();

    assert!(e.mint_to(&wrong_ata, 1).is_err());

    assert_eq!(e.supply(), 900);
}

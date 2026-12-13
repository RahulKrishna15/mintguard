//! IX-02 post_attestation: REQ-07 to REQ-11.

mod common;

use {
    anchor_lang::{solana_program::instruction::Instruction, InstructionData, ToAccountMetas},
    common::*,
    litesvm_token::CreateMint,
    mintguard::error::MintGuardError,
    solana_signer::Signer,
};

/// A registered token with the on-chain clock at `now`.
fn registered_at(now: i64) -> Env {
    let mut e = Env::new();
    e.register().unwrap();
    e.set_time(now);
    e
}

#[test]
fn any_two_different_attestors_can_post() {
    let mut e = registered_at(1_000);
    let [x, y, z] = [0, 1, 2].map(|i| e.attestors[i].insecure_clone());

    for (ts, (a, b)) in [(10, (&x, &y)), (20, (&y, &z)), (30, (&z, &x))] {
        e.attest_with(a, b, 500, ts).unwrap();
        assert_eq!(e.reserve().timestamp, ts);
    }
}

#[test]
fn req07_signer_outside_the_attestor_set_is_refused() {
    let mut e = registered_at(100);
    let x = e.attestors[0].insecure_clone();
    let w = funded(&mut e.svm);

    // X and W sign, in either position.
    assert_error(e.attest_with(&x, &w, 1_000, 50), MintGuardError::NotAttestor);
    assert_error(e.attest_with(&w, &x, 1_000, 50), MintGuardError::NotAttestor);

    // Two outsiders.
    let v = funded(&mut e.svm);
    assert_error(e.attest_with(&w, &v, 1_000, 50), MintGuardError::NotAttestor);

    assert_eq!((e.reserve().amount, e.reserve().timestamp), (0, 0));
}

#[test]
fn req08_one_attestor_signing_twice_is_refused() {
    let mut e = registered_at(100);
    let x = e.attestors[0].insecure_clone();

    // One signature from X, used for both attestor slots.
    assert_error(e.attest_with(&x, &x, 1_000, 50), MintGuardError::NotEnoughAttestors);

    assert_eq!((e.reserve().amount, e.reserve().timestamp), (0, 0));
}

#[test]
fn req08_outsider_signing_twice_is_refused() {
    let mut e = registered_at(100);
    let w = funded(&mut e.svm);

    assert_error(e.attest_with(&w, &w, 1_000, 50), MintGuardError::NotEnoughAttestors);
    assert_eq!(e.reserve().timestamp, 0);
}

#[test]
fn req09_accepted_attestation_replaces_the_previous_one() {
    let mut e = registered_at(100);

    e.attest(800, 50).unwrap();
    assert_eq!((e.reserve().amount, e.reserve().timestamp), (800, 50));

    e.attest(1_000, 100).unwrap();
    assert_eq!((e.reserve().amount, e.reserve().timestamp), (1_000, 100));
}

#[test]
fn req09_reserves_can_go_down() {
    let mut e = registered_at(100);
    e.attest(1_000, 50).unwrap();

    e.attest(0, 60).unwrap();

    assert_eq!((e.reserve().amount, e.reserve().timestamp), (0, 60));
}

#[test]
fn req10_older_timestamp_is_refused() {
    let mut e = registered_at(200);
    e.attest(1_000, 100).unwrap();

    assert_error(e.attest(2_000, 50), MintGuardError::TimestampNotNewer);

    assert_eq!((e.reserve().amount, e.reserve().timestamp), (1_000, 100));
}

#[test]
fn req10_same_timestamp_is_refused() {
    let mut e = registered_at(200);
    e.attest(1_000, 100).unwrap();

    assert_error(e.attest(2_000, 100), MintGuardError::TimestampNotNewer);

    assert_eq!(e.reserve().amount, 1_000);
}

#[test]
fn req11_future_timestamp_is_refused() {
    let mut e = registered_at(100);

    assert_error(e.attest(1_000, 3_700), MintGuardError::TimestampInFuture);
    assert_error(e.attest(1_000, 101), MintGuardError::TimestampInFuture);

    assert_eq!(e.reserve().timestamp, 0);
}

#[test]
fn req11_timestamp_equal_to_now_is_accepted() {
    let mut e = registered_at(100);

    e.attest(1_000, 100).unwrap();

    assert_eq!(e.reserve().timestamp, 100);
}

#[test]
fn mint_that_does_not_match_the_config_is_refused() {
    let mut e = registered_at(100);
    let (x, y) = (e.attestors[0].insecure_clone(), e.attestors[1].insecure_clone());
    let admin = e.admin.insecure_clone();
    let other_mint = CreateMint::new(&mut e.svm, &admin).decimals(6).send().unwrap();

    // Correct config and reserve, but another token's mint.
    let ix = Instruction::new_with_bytes(
        mintguard::id(),
        &mintguard::instruction::PostAttestation { amount: 1_000, timestamp: 50 }.data(),
        mintguard::accounts::PostAttestation {
            attestor_a: x.pubkey(),
            attestor_b: y.pubkey(),
            mint: other_mint,
            config: e.config,
            reserve: e.reserve,
        }
        .to_account_metas(None),
    );

    assert!(send(&mut e.svm, &[ix], &x, &[&y]).is_err());
    assert_eq!(e.reserve().timestamp, 0);
}

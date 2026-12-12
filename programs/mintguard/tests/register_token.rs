//! IX-01 register_token: REQ-01 to REQ-06 (and the direct-mint half of REQ-19).

mod common;

use {
    common::*,
    litesvm_token::{CreateAssociatedTokenAccount, MintTo},
    mintguard::error::MintGuardError,
    solana_keypair::Keypair,
    solana_signer::Signer,
};

#[test]
fn req01_only_current_mint_authority_can_register() {
    let mut e = Env::new();
    let wallet_b = funded(&mut e.svm);
    let attestors = e.attestor_keys();

    let res = e.register_as(&wallet_b, attestors, WINDOW);

    assert_error(res, MintGuardError::NotMintAuthority);
    assert!(e.svm.get_account(&e.config).is_none(), "no config should be created");
    assert_eq!(e.mint_authority(), Some(e.admin.pubkey()));
}

#[test]
fn req02_registration_moves_mint_authority_to_config_pda() {
    let mut e = Env::new();
    e.register().unwrap();

    assert_eq!(e.mint_authority(), Some(e.config));

    // The old authority can no longer mint directly with the token program.
    let admin = e.admin.insecure_clone();
    let ata = CreateAssociatedTokenAccount::new(&mut e.svm, &admin, &e.mint).send().unwrap();
    let res = MintTo::new(&mut e.svm, &admin, &e.mint, &ata, 1).send();
    assert!(res.is_err(), "former authority must not be able to mint");
    assert_eq!(e.mint_state().supply, 0);
}

#[test]
fn req03_registration_stores_minter_attestors_and_window() {
    let mut e = Env::new();
    e.register().unwrap();

    let c = e.config();
    assert_eq!(c.admin, e.admin.pubkey());
    assert_eq!(c.mint, e.mint);
    assert_eq!(c.minter, e.minter.pubkey());
    assert_eq!(c.attestors, e.attestor_keys());
    assert_eq!(c.staleness_window, WINDOW);

    // The reserve starts empty: amount 0, timestamp 0 = no attestation yet.
    let r = e.reserve();
    assert_eq!((r.amount, r.timestamp), (0, 0));
}

#[test]
fn req04_cannot_register_twice() {
    let mut e = Env::new();
    e.register().unwrap();

    let res = e.register();

    assert_error(res, MintGuardError::AlreadyRegistered);
    assert_eq!(e.config().admin, e.admin.pubkey());
}

#[test]
fn req05_duplicate_attestors_are_refused() {
    let x = Keypair::new().pubkey();
    let y = Keypair::new().pubkey();
    // The spec's [X, X, Y] plus the other two positions a duplicate can take.
    for attestors in [[x, x, y], [x, y, x], [y, x, x]] {
        let mut e = Env::new();
        let admin = e.admin.insecure_clone();

        let res = e.register_as(&admin, attestors, WINDOW);

        assert_error(res, MintGuardError::DuplicateAttestors);
        assert_eq!(e.mint_authority(), Some(e.admin.pubkey()));
    }
}

#[test]
fn req06_zero_window_is_refused() {
    let mut e = Env::new();
    let admin = e.admin.insecure_clone();
    let attestors = e.attestor_keys();

    let res = e.register_as(&admin, attestors, 0);

    assert_error(res, MintGuardError::ZeroWindow);
}

#[test]
fn req06_negative_window_is_refused() {
    let mut e = Env::new();
    let admin = e.admin.insecure_clone();
    let attestors = e.attestor_keys();

    let res = e.register_as(&admin, attestors, -1);

    assert_error(res, MintGuardError::ZeroWindow);
}

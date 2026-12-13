//! Randomized property tests: REQ-18 and REQ-19.
//!
//! Each run drives the program with a long random sequence of attestations, mints and
//! clock moves, and checks the safety property after every step. The random numbers come
//! from a small fixed-seed generator, so a failure always replays the same way: the panic
//! message names the seed and the step.

mod common;

use {
    anchor_lang::prelude::Pubkey,
    common::*,
    litesvm_token::{spl_token, MintTo, TOKEN_ID},
    solana_keypair::Keypair,
    solana_signer::Signer,
};

const NOW: i64 = 1_765_000_000;
const HOUR: i64 = 60 * 60;
const SEEDS: [u64; 4] = [1, 42, 2024, 0xDEAD_BEEF];
const STEPS: usize = 300;

/// xorshift64*: tiny, deterministic, no extra dependency.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// A number in `0..n`.
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    /// True with probability `percent`/100.
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

/// REQ-18: after every accepted mint, supply is at most the latest attested reserves;
/// after every refused mint, supply is unchanged.
///
/// The test also keeps its own model of the rules (REQ-07 to REQ-17) and checks that the
/// program accepts exactly the calls the model accepts, so a check that is too loose or
/// too strict shows up even when the supply stays safe.
#[test]
fn req18_supply_never_exceeds_attested_reserves() {
    for seed in SEEDS {
        run_supply_fuzz(seed);
    }
}

fn run_supply_fuzz(seed: u64) {
    let mut rng = Rng::new(seed);
    let mut e = Env::new();
    e.register().unwrap();
    let mut now = NOW;
    e.set_time(now);

    let outsider = funded(&mut e.svm);
    let recipients: Vec<Pubkey> = (0..3)
        .map(|_| {
            let owner = Pubkey::new_unique();
            e.token_account_for(&owner)
        })
        .collect();

    // Model of the on-chain state.
    let mut reserve_amount: u64 = 0;
    let mut reserve_ts: i64 = 0;
    let mut accepted_mints = 0;
    let mut accepted_attestations = 0;

    for step in 0..STEPS {
        let ctx = format!("seed {seed}, step {step}");
        match rng.below(10) {
            // Move the clock forward by up to 6 hours.
            0..=1 => {
                now += rng.below(6 * HOUR as u64) as i64;
                e.set_time(now);
            }
            // Post an attestation: usually valid, sometimes with a bad signer pair or timestamp.
            2..=4 => {
                let (a, b) = pick_attestor_pair(&mut rng, &e, &outsider);
                let amount = match rng.below(10) {
                    0 => 0,
                    1 => u64::MAX - rng.below(1_000),
                    _ => rng.below(20_000),
                };
                let ts = match rng.below(10) {
                    0 => reserve_ts - rng.below(HOUR as u64) as i64, // older or equal
                    1 => now + 1 + rng.below(HOUR as u64) as i64,    // in the future
                    _ => now - rng.below(2 * HOUR as u64) as i64,
                };

                let keys = e.attestor_keys();
                let expect_ok = a.pubkey() != b.pubkey()
                    && keys.contains(&a.pubkey())
                    && keys.contains(&b.pubkey())
                    && ts > reserve_ts
                    && ts <= now;

                let res = e.attest_with(&a, &b, amount, ts);
                assert_eq!(res.is_ok(), expect_ok, "attestation outcome differs from model ({ctx}): {res:?}");
                if expect_ok {
                    reserve_amount = amount;
                    reserve_ts = ts;
                    accepted_attestations += 1;
                }
                let r = e.reserve();
                assert_eq!((r.amount, r.timestamp), (reserve_amount, reserve_ts), "reserve ({ctx})");
            }
            // Mint: usually by the minter, sometimes by someone else or with odd amounts.
            _ => {
                let signer = match rng.below(10) {
                    0 => e.admin.insecure_clone(),
                    1 => outsider.insecure_clone(),
                    _ => e.minter.insecure_clone(),
                };
                let amount = match rng.below(20) {
                    0 => 0,
                    1 => u64::MAX - rng.below(1_000),
                    _ => rng.below(3_000),
                };
                let to = recipients[rng.below(recipients.len() as u64) as usize];

                let before = e.supply();
                let fresh = reserve_ts != 0 && now - reserve_ts <= WINDOW;
                let covered = before.checked_add(amount).is_some_and(|s| s <= reserve_amount);
                let expect_ok = signer.pubkey() == e.minter.pubkey() && amount > 0 && fresh && covered;

                let res = e.mint_as(&signer, &to, amount);
                let after = e.supply();
                assert_eq!(res.is_ok(), expect_ok, "mint outcome differs from model ({ctx}): {res:?}");

                if res.is_ok() {
                    accepted_mints += 1;
                    assert_eq!(after, before + amount, "supply after accepted mint ({ctx})");
                    // REQ-18, first half.
                    assert!(after <= e.reserve().amount, "supply {after} above reserves ({ctx})");
                } else {
                    // REQ-18, second half.
                    assert_eq!(after, before, "refused mint changed supply ({ctx})");
                }
            }
        }
    }

    // Make sure the run actually exercised both outcomes, not only refusals.
    assert!(accepted_mints > 5, "seed {seed}: only {accepted_mints} mints were accepted");
    assert!(accepted_attestations > 5, "seed {seed}: only {accepted_attestations} attestations were accepted");
}

/// Two signers for post_attestation: mostly two different attestors, sometimes the same
/// attestor twice or an outsider.
fn pick_attestor_pair(rng: &mut Rng, e: &Env, outsider: &Keypair) -> (Keypair, Keypair) {
    let i = rng.below(3) as usize;
    let j = (i + 1 + rng.below(2) as usize) % 3;
    let a = e.attestors[i].insecure_clone();
    match rng.below(10) {
        0 => (a, e.attestors[i].insecure_clone()),
        1 => (a, outsider.insecure_clone()),
        _ => (a, e.attestors[j].insecure_clone()),
    }
}

/// REQ-19: once a token is registered, no wallet can mint by calling the token program
/// directly: not the former authority, the minter, an attestor or any random wallet,
/// for any amount, and not even with fresh reserves that would cover the mint.
#[test]
fn req19_no_wallet_can_mint_directly_with_the_token_program() {
    let mut rng = Rng::new(19);
    let mut e = Env::new();
    e.register().unwrap();
    e.set_time(NOW);
    e.attest(u64::MAX, NOW).unwrap(); // reserves are no obstacle

    let mut wallets = vec![
        e.admin.insecure_clone(),
        e.minter.insecure_clone(),
        e.attestors[0].insecure_clone(),
        e.attestors[1].insecure_clone(),
        e.attestors[2].insecure_clone(),
    ];
    for _ in 0..20 {
        wallets.push(funded(&mut e.svm));
    }
    let to = e.token_account_for(&Pubkey::new_unique());

    for (n, wallet) in wallets.iter().enumerate() {
        for _ in 0..5 {
            let amount = 1 + rng.below(1_000_000);
            let res = MintTo::new(&mut e.svm, wallet, &e.mint, &to, amount).send();
            assert!(res.is_err(), "wallet {n} minted {amount} directly");
            e.svm.expire_blockhash();
        }
    }

    // Naming the config PDA as the authority does not help either: only the program can
    // sign for it.
    let mut ix = spl_token::instruction::mint_to(&TOKEN_ID, &e.mint, &to, &e.config, &[], 1).unwrap();
    for meta in ix.accounts.iter_mut().filter(|m| m.pubkey == e.config) {
        meta.is_signer = false;
    }
    let payer = wallets[5].insecure_clone();
    assert!(send(&mut e.svm, &[ix], &payer, &[]).is_err(), "unsigned PDA authority minted");

    assert_eq!(e.supply(), 0);
    assert_eq!(e.balance(&to), 0);
    assert_eq!(e.mint_authority(), Some(e.config));
}

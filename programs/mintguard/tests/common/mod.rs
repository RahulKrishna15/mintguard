//! Shared helpers for the integration tests. Every test runs the compiled program
//! (`target/deploy/mintguard.so`) inside LiteSVM, so run `anchor build` first.
#![allow(dead_code)]

use {
    anchor_lang::{
        error::ERROR_CODE_OFFSET,
        prelude::{Clock, Pubkey},
        solana_program::{instruction::Instruction, system_program},
        AccountDeserialize, InstructionData, ToAccountMetas,
    },
    litesvm::{
        types::{FailedTransactionMetadata, TransactionMetadata},
        LiteSVM,
    },
    litesvm_token::{get_spl_account, spl_token, CreateAssociatedTokenAccount, CreateMint, TOKEN_ID},
    mintguard::{error::MintGuardError, Config, Reserve, CONFIG_SEED, RESERVE_SEED},
    solana_keypair::Keypair,
    solana_message::{Message, VersionedMessage},
    solana_signer::Signer,
    solana_transaction::versioned::VersionedTransaction,
};

pub type TxResult = Result<TransactionMetadata, FailedTransactionMetadata>;

pub const DAY: i64 = 24 * 60 * 60;
pub const WINDOW: i64 = DAY; // 24h staleness window used by the spec's examples

/// A test world: the program loaded, an issuer admin who owns a fresh 6-decimal mint,
/// a minter and three attestors. The token is NOT registered yet.
pub struct Env {
    pub svm: LiteSVM,
    pub admin: Keypair,
    pub minter: Keypair,
    pub attestors: [Keypair; 3],
    pub mint: Pubkey,
    pub config: Pubkey,
    pub reserve: Pubkey,
}

impl Env {
    pub fn new() -> Self {
        let mut svm = LiteSVM::new();
        let bytes = include_bytes!(concat!(env!("CARGO_TARGET_TMPDIR"), "/../deploy/mintguard.so"));
        svm.add_program(mintguard::id(), bytes).unwrap();

        let admin = funded(&mut svm);
        let minter = funded(&mut svm);
        let attestors = [funded(&mut svm), funded(&mut svm), funded(&mut svm)];

        let mint = CreateMint::new(&mut svm, &admin)
            .decimals(6)
            .authority(&admin.pubkey())
            .send()
            .unwrap();
        let (config, reserve) = pdas(&mint);
        Env { svm, admin, minter, attestors, mint, config, reserve }
    }

    pub fn attestor_keys(&self) -> [Pubkey; 3] {
        [self.attestors[0].pubkey(), self.attestors[1].pubkey(), self.attestors[2].pubkey()]
    }

    /// register_token sent by `signer` with the given arguments.
    pub fn register_as(&mut self, signer: &Keypair, attestors: [Pubkey; 3], window: i64) -> TxResult {
        let ix = Instruction::new_with_bytes(
            mintguard::id(),
            &mintguard::instruction::RegisterToken {
                minter: self.minter.pubkey(),
                attestors,
                staleness_window: window,
            }
            .data(),
            mintguard::accounts::RegisterToken {
                admin: signer.pubkey(),
                mint: self.mint,
                config: self.config,
                reserve: self.reserve,
                token_program: TOKEN_ID,
                system_program: system_program::ID,
            }
            .to_account_metas(None),
        );
        send(&mut self.svm, &[ix], signer, &[])
    }

    /// The happy path: the admin registers with three distinct attestors and a 24h window.
    pub fn register(&mut self) -> TxResult {
        let admin = self.admin.insecure_clone();
        let attestors = self.attestor_keys();
        self.register_as(&admin, attestors, WINDOW)
    }

    /// post_attestation signed by `a` and `b` (`a` pays the fee).
    pub fn attest_with(&mut self, a: &Keypair, b: &Keypair, amount: u64, timestamp: i64) -> TxResult {
        let ix = Instruction::new_with_bytes(
            mintguard::id(),
            &mintguard::instruction::PostAttestation { amount, timestamp }.data(),
            mintguard::accounts::PostAttestation {
                attestor_a: a.pubkey(),
                attestor_b: b.pubkey(),
                mint: self.mint,
                config: self.config,
                reserve: self.reserve,
            }
            .to_account_metas(None),
        );
        send(&mut self.svm, &[ix], a, &[b])
    }

    /// The happy path: attestors 0 and 1 sign.
    pub fn attest(&mut self, amount: u64, timestamp: i64) -> TxResult {
        let (a, b) = (self.attestors[0].insecure_clone(), self.attestors[1].insecure_clone());
        self.attest_with(&a, &b, amount, timestamp)
    }

    /// Sets the on-chain clock to the given unix timestamp.
    pub fn set_time(&mut self, unix_timestamp: i64) {
        let mut clock: Clock = self.svm.get_sysvar();
        clock.unix_timestamp = unix_timestamp;
        self.svm.set_sysvar(&clock);
    }

    /// mint_tokens signed by `signer`, sending `amount` to `recipient` (a token account).
    pub fn mint_as(&mut self, signer: &Keypair, recipient: &Pubkey, amount: u64) -> TxResult {
        let ix = Instruction::new_with_bytes(
            mintguard::id(),
            &mintguard::instruction::MintTokens { amount }.data(),
            mintguard::accounts::MintTokens {
                minter: signer.pubkey(),
                config: self.config,
                reserve: self.reserve,
                mint: self.mint,
                recipient_token_account: *recipient,
                token_program: TOKEN_ID,
            }
            .to_account_metas(None),
        );
        send(&mut self.svm, &[ix], signer, &[])
    }

    /// The happy path: the registered minter mints.
    pub fn mint_to(&mut self, recipient: &Pubkey, amount: u64) -> TxResult {
        let minter = self.minter.insecure_clone();
        self.mint_as(&minter, recipient, amount)
    }

    /// Creates the associated token account of `owner` for this mint.
    pub fn token_account_for(&mut self, owner: &Pubkey) -> Pubkey {
        let payer = self.admin.insecure_clone();
        CreateAssociatedTokenAccount::new(&mut self.svm, &payer, &self.mint)
            .owner(owner)
            .send()
            .unwrap()
    }

    pub fn balance(&self, token_account: &Pubkey) -> u64 {
        get_spl_account::<spl_token::state::Account>(&self.svm, token_account).unwrap().amount
    }

    pub fn supply(&self) -> u64 {
        self.mint_state().supply
    }

    pub fn config(&self) -> Config {
        read_account(&self.svm, &self.config)
    }

    pub fn reserve(&self) -> Reserve {
        read_account(&self.svm, &self.reserve)
    }

    pub fn mint_state(&self) -> spl_token::state::Mint {
        get_spl_account(&self.svm, &self.mint).unwrap()
    }

    pub fn mint_authority(&self) -> Option<Pubkey> {
        self.mint_state().mint_authority.into()
    }
}

pub fn funded(svm: &mut LiteSVM) -> Keypair {
    let kp = Keypair::new();
    svm.airdrop(&kp.pubkey(), 10_000_000_000).unwrap();
    kp
}

pub fn pdas(mint: &Pubkey) -> (Pubkey, Pubkey) {
    let (config, _) = Pubkey::find_program_address(&[CONFIG_SEED, mint.as_ref()], &mintguard::id());
    let (reserve, _) = Pubkey::find_program_address(&[RESERVE_SEED, mint.as_ref()], &mintguard::id());
    (config, reserve)
}

pub fn send(svm: &mut LiteSVM, ixs: &[Instruction], payer: &Keypair, extra: &[&Keypair]) -> TxResult {
    let blockhash = svm.latest_blockhash();
    let msg = Message::new_with_blockhash(ixs, Some(&payer.pubkey()), &blockhash);
    // One signature per key, as a wallet would: the same keypair passed twice signs once.
    let mut signers: Vec<&Keypair> = vec![payer];
    for kp in extra {
        if !signers.iter().any(|s| s.pubkey() == kp.pubkey()) {
            signers.push(kp);
        }
    }
    let tx = VersionedTransaction::try_new(VersionedMessage::Legacy(msg), &signers[..]).unwrap();
    let res = svm.send_transaction(tx);
    svm.expire_blockhash(); // so an identical retry is not rejected as a duplicate
    res
}

pub fn read_account<T: AccountDeserialize>(svm: &LiteSVM, key: &Pubkey) -> T {
    let acc = svm.get_account(key).expect("account should exist");
    T::try_deserialize(&mut acc.data.as_slice()).unwrap()
}

/// Asserts the transaction failed with the given MintGuard error.
pub fn assert_error(res: TxResult, expected: MintGuardError) {
    let err = res.expect_err("transaction should have failed");
    let code = ERROR_CODE_OFFSET + expected as u32;
    let dbg = format!("{:?}", err.err);
    assert!(
        dbg.contains(&format!("Custom({code})")),
        "expected {expected:?} (Custom({code})), got {dbg}\nlogs: {:#?}",
        err.meta.logs
    );
}

//! Runs the main MintGuard flow against the program deployed on devnet.
//!
//!     cargo run --example devnet_demo
//!
//! Uses the wallet at ~/.config/solana/id.json as the issuer admin and fee payer (set
//! MINTGUARD_WALLET to use another). It creates a fresh 6-decimal mint, registers it with a
//! new minter and three new attestors, posts a 1,000-token attestation and then:
//!   1. mints 600 tokens            -> accepted
//!   2. mints 500 more (1,100 total) -> refused, exceeds reserves (REQ-16)
//!   3. the old authority mints 1 token directly with the token program -> refused (REQ-19)
//! The refused transactions are sent without preflight so that they land on-chain and
//! can be looked up in the explorer. Every signature is printed with an explorer link.

use {
    anchor_lang::{
        prelude::Pubkey,
        solana_program::{instruction::Instruction, system_program},
        InstructionData, ToAccountMetas,
    },
    mintguard::{CONFIG_SEED, RESERVE_SEED},
    solana_commitment_config::CommitmentConfig,
    solana_keypair::{read_keypair_file, Keypair},
    solana_program_pack::Pack,
    solana_rpc_client::{api::config::RpcSendTransactionConfig, rpc_client::RpcClient},
    solana_signer::Signer,
    solana_system_interface::instruction::create_account,
    solana_transaction::Transaction,
    spl_token_interface::{
        instruction::{initialize_account3, initialize_mint2, mint_to},
        state::{Account as TokenAccount, Mint},
        ID as TOKEN_ID,
    },
    std::{error::Error, thread::sleep, time::Duration},
};

const RPC_URL: &str = "https://api.devnet.solana.com";
const DECIMALS: u8 = 6;
const UNIT: u64 = 10u64.pow(DECIMALS as u32);
const WINDOW: i64 = 24 * 60 * 60;

type Res<T> = Result<T, Box<dyn Error>>;

fn main() -> Res<()> {
    let rpc = RpcClient::new_with_commitment(RPC_URL.to_string(), CommitmentConfig::confirmed());
    let wallet = std::env::var("MINTGUARD_WALLET")
        .unwrap_or_else(|_| format!("{}/.config/solana/id.json", std::env::var("HOME").unwrap()));
    let admin = read_keypair_file(&wallet).map_err(|e| format!("reading {wallet}: {e}"))?;

    let program_id = mintguard::id();
    assert!(rpc.get_account(&program_id)?.executable, "program is not deployed");
    println!("Program   {program_id}");
    println!("Admin     {}", admin.pubkey());

    // Fresh actors. The admin pays every fee, so they need no SOL of their own.
    let minter = Keypair::new();
    let attestors = [Keypair::new(), Keypair::new(), Keypair::new()];
    let mint = Keypair::new();
    let recipient = Keypair::new(); // token account owned by the admin
    let (config, _) = Pubkey::find_program_address(&[CONFIG_SEED, mint.pubkey().as_ref()], &program_id);
    let (reserve, _) = Pubkey::find_program_address(&[RESERVE_SEED, mint.pubkey().as_ref()], &program_id);
    println!("Mint      {}", mint.pubkey());
    println!("Config    {config}");
    println!("Reserve   {reserve}\n");

    // 1. A plain SPL mint with the admin as mint authority, plus a token account to mint into.
    let mint_rent = rpc.get_minimum_balance_for_rent_exemption(Mint::LEN)?;
    let acct_rent = rpc.get_minimum_balance_for_rent_exemption(TokenAccount::LEN)?;
    let setup = [
        create_account(&admin.pubkey(), &mint.pubkey(), mint_rent, Mint::LEN as u64, &TOKEN_ID),
        initialize_mint2(&TOKEN_ID, &mint.pubkey(), &admin.pubkey(), None, DECIMALS)?,
        create_account(&admin.pubkey(), &recipient.pubkey(), acct_rent, TokenAccount::LEN as u64, &TOKEN_ID),
        initialize_account3(&TOKEN_ID, &recipient.pubkey(), &mint.pubkey(), &admin.pubkey())?,
    ];
    let sig = send_ok(&rpc, &setup, &admin, &[&mint, &recipient])?;
    report("create mint and token account", &sig);

    // 2. register_token: the mint authority moves to the config PDA.
    let ix = Instruction::new_with_bytes(
        program_id,
        &mintguard::instruction::RegisterToken {
            minter: minter.pubkey(),
            attestors: [attestors[0].pubkey(), attestors[1].pubkey(), attestors[2].pubkey()],
            staleness_window: WINDOW,
        }
        .data(),
        mintguard::accounts::RegisterToken {
            admin: admin.pubkey(),
            mint: mint.pubkey(),
            config,
            reserve,
            token_program: TOKEN_ID,
            system_program: system_program::ID,
        }
        .to_account_metas(None),
    );
    let sig = send_ok(&rpc, &[ix], &admin, &[])?;
    report("register_token", &sig);
    let authority = Mint::unpack(&rpc.get_account_data(&mint.pubkey())?)?.mint_authority;
    println!("  mint authority is now {:?}", Option::<Pubkey>::from(authority));
    assert_eq!(Option::<Pubkey>::from(authority), Some(config));

    // 3. post_attestation: 1,000 tokens, signed by attestors 0 and 2. The timestamp is a
    //    little behind the cluster's clock so it is never "in the future".
    let now = rpc.get_block_time(rpc.get_slot()?)?;
    let ix = Instruction::new_with_bytes(
        program_id,
        &mintguard::instruction::PostAttestation { amount: 1_000 * UNIT, timestamp: now - 60 }.data(),
        mintguard::accounts::PostAttestation {
            attestor_a: attestors[0].pubkey(),
            attestor_b: attestors[2].pubkey(),
            mint: mint.pubkey(),
            config,
            reserve,
        }
        .to_account_metas(None),
    );
    let sig = send_ok(&rpc, &[ix], &admin, &[&attestors[0], &attestors[2]])?;
    report("post_attestation (1,000 tokens)", &sig);

    // 4. mint_tokens within reserves: accepted.
    let sig = send_ok(&rpc, &[mint_ix(&minter, &mint, &recipient, config, reserve, 600)], &admin, &[&minter])?;
    report("mint_tokens 600 (within reserves)", &sig);
    println!("  supply {}", supply(&rpc, &mint)? / UNIT);

    // 5. mint_tokens above reserves: refused on-chain.
    let ix = mint_ix(&minter, &mint, &recipient, config, reserve, 500);
    let (sig, err) = send_expect_fail(&rpc, &[ix], &admin, &[&minter])?;
    report("mint_tokens 500 more (above reserves)", &sig);
    println!("  refused: {err}");
    println!("  supply {}", supply(&rpc, &mint)? / UNIT);

    // 6. The former authority calls the token program directly: refused on-chain.
    let ix = mint_to(&TOKEN_ID, &mint.pubkey(), &recipient.pubkey(), &admin.pubkey(), &[], UNIT)?;
    let (sig, err) = send_expect_fail(&rpc, &[ix], &admin, &[])?;
    report("direct token-program mint by the old authority", &sig);
    println!("  refused: {err}");

    let final_supply = supply(&rpc, &mint)?;
    println!("\nFinal supply {} tokens, attested reserves 1000 tokens", final_supply / UNIT);
    assert_eq!(final_supply, 600 * UNIT);
    Ok(())
}

fn mint_ix(minter: &Keypair, mint: &Keypair, to: &Keypair, config: Pubkey, reserve: Pubkey, tokens: u64) -> Instruction {
    Instruction::new_with_bytes(
        mintguard::id(),
        &mintguard::instruction::MintTokens { amount: tokens * UNIT }.data(),
        mintguard::accounts::MintTokens {
            minter: minter.pubkey(),
            config,
            reserve,
            mint: mint.pubkey(),
            recipient_token_account: to.pubkey(),
            token_program: TOKEN_ID,
        }
        .to_account_metas(None),
    )
}

fn supply(rpc: &RpcClient, mint: &Keypair) -> Res<u64> {
    Ok(Mint::unpack(&rpc.get_account_data(&mint.pubkey())?)?.supply)
}

fn signed(rpc: &RpcClient, ixs: &[Instruction], payer: &Keypair, extra: &[&Keypair]) -> Res<Transaction> {
    let mut signers: Vec<&Keypair> = vec![payer];
    signers.extend_from_slice(extra);
    let blockhash = rpc.get_latest_blockhash()?;
    Ok(Transaction::new_signed_with_payer(ixs, Some(&payer.pubkey()), &signers, blockhash))
}

fn send_ok(rpc: &RpcClient, ixs: &[Instruction], payer: &Keypair, extra: &[&Keypair]) -> Res<String> {
    let tx = signed(rpc, ixs, payer, extra)?;
    Ok(rpc.send_and_confirm_transaction(&tx)?.to_string())
}

/// Sends without preflight so the failure is recorded on-chain, then returns the
/// signature and the on-chain error. Panics if the transaction succeeds.
fn send_expect_fail(rpc: &RpcClient, ixs: &[Instruction], payer: &Keypair, extra: &[&Keypair]) -> Res<(String, String)> {
    let tx = signed(rpc, ixs, payer, extra)?;
    let cfg = RpcSendTransactionConfig { skip_preflight: true, ..Default::default() };
    let sig = rpc.send_transaction_with_config(&tx, cfg)?;
    for _ in 0..60 {
        if let Some(status) = rpc.get_signature_status(&sig)? {
            return match status {
                Ok(()) => panic!("transaction {sig} should have been refused"),
                Err(e) => Ok((sig.to_string(), e.to_string())),
            };
        }
        sleep(Duration::from_millis(500));
    }
    Err(format!("transaction {sig} was not confirmed in time").into())
}

fn report(step: &str, sig: &str) {
    println!("{step}\n  https://explorer.solana.com/tx/{sig}?cluster=devnet");
}

# MintGuard

Reserve-checked minting for Solana tokens.

MintGuard takes over a token's mint authority through a PDA, so no single person or key can mint on their own. Every mint request is checked against the latest reserve attestation, a report of how much backing the issuer holds, signed by 2 of 3 registered attestors. If the new total supply would go above the attested reserves, or the attestation is older than the staleness window, the mint fails.

An issuer joins by handing its mint authority to MintGuard. Nothing about the token itself has to change.

## Team

- Rahul Krishna ([voidryn_who])
- Leela Sankhar ([0xleelu])

## Scope

In scope:

- An Anchor program on devnet for one stablecoin (SPL Token)
- Mint authority held by a program PDA
- Attestations signed by 2 of 3 attestors
- Mints refused when they would exceed reserves or the attestation is stale
- Tests for each of these cases

Out of scope: releasing the mint authority back to the issuer, real oracles, attestor rotation, multiple tokens, Token-2022.

## Instructions

| ID    | Handler            | Signer             | What it does |
|-------|--------------------|--------------------|--------------|
| IX-01 | `register_token`   | Issuer admin       | Moves the mint authority to the config PDA; records minter, attestors and staleness window |
| IX-02 | `post_attestation` | 2 of 3 attestors   | Replaces the stored reserve amount and timestamp |
| IX-03 | `mint_tokens`      | Minter             | Mints only if a fresh attestation covers the new supply |

Accounts are PDAs of the mint: `config` at `["config", mint]` (also the mint authority) and `reserve` at `["reserve", mint]`.

## Devnet

Program ID: [`4WedZsYFQtY9QFZzPebNekpJMD2ewocUkijvGTpgn4oq`](https://explorer.solana.com/address/4WedZsYFQtY9QFZzPebNekpJMD2ewocUkijvGTpgn4oq?cluster=devnet)

## Build and test

Requirements: Rust (the repo pins 1.98.0), Solana CLI with platform-tools v1.57 (Agave 4.3.0 or later), and Anchor CLI 1.1.2.

Devnet only accepts programs built for sBPF v3, and the tests load the same v3 binary that gets deployed:

```bash
anchor build                      # IDL and types
cd programs/mintguard && cargo build-sbf --tools-version v1.57 --arch v3 && cd ../..
cargo test
```

With Agave 4.3.0 or later as the active Solana CLI, `--tools-version v1.57` can be left out. Anchor 1.1.2 on its own builds sBPF v0, so run the `cargo build-sbf` step after `anchor build`.

The tests run the compiled program in [LiteSVM](https://github.com/LiteSVM/litesvm). They are grouped by instruction, and each test name starts with the requirement it checks (`req01_...` to `req19_...`):

| File | Covers |
|------|--------|
| `tests/register_token.rs` | REQ-01 to REQ-06 |
| `tests/post_attestation.rs` | REQ-07 to REQ-11 |
| `tests/mint_tokens.rs` | REQ-12 to REQ-17 |
| `tests/fuzz.rs` | REQ-18 and REQ-19: long random sequences of attestations, mints and clock moves, with fixed seeds so a failure replays the same way |

## Deploy

Deploying a v3 program needs Solana CLI 4.3.0 or later:

```bash
solana program deploy target/deploy/mintguard.so --program-id target/deploy/mintguard-keypair.json -u devnet
```

## Devnet demo

`programs/mintguard/examples/devnet_demo.rs` runs the main flow against the deployed program. It uses `~/.config/solana/id.json` as the issuer admin and fee payer (`MINTGUARD_WALLET` overrides it), and creates a fresh mint, minter and attestors on every run:

```bash
cargo run --example devnet_demo
```

One run, on mint [`Aw8xmj4cHNVBcWH1f2gj48nd8QadchNEYNGDzzu6UmfY`](https://explorer.solana.com/address/Aw8xmj4cHNVBcWH1f2gj48nd8QadchNEYNGDzzu6UmfY?cluster=devnet):

| Step | Result | Transaction |
|------|--------|-------------|
| `register_token` | Mint authority moves to the config PDA | [3wwjXz…QNky](https://explorer.solana.com/tx/3wwjXz7YGqVYaddEKQJNYzEZKwgmtdepG5Ti7kR31VeRYSM1FtPMXgoAYwFCFTwqHS4k8tsCeBW5bWVCA4aTQNky?cluster=devnet) |
| `post_attestation`, 1,000 tokens, attestors 1 and 3 | Accepted | [BpE7NK…732jF](https://explorer.solana.com/tx/BpE7NKLF1HKbgKxv1DXPzMX2TaZViXuAjGTXcn76CPZXmyTDKHR8TMsraMvG6kvW7Vt8fCbMF1HV1F1ytt732jF?cluster=devnet) |
| `mint_tokens` 600 | Accepted, supply 600 | [2ageup…G6tLq](https://explorer.solana.com/tx/2ageupcc3P8ts9MdEt4K4m9otzLwKnSVYPfBeuftdWAYJyZsSVZorxTuYBZLJKPkExJqsNqANEH2HW5mwJYG6tLq?cluster=devnet) |
| `mint_tokens` 500 more | Refused, `ExceedsReserves` (0x177b); supply stays 600 | [2ysTxF…DD25](https://explorer.solana.com/tx/2ysTxFKDBu28eRUn9zfWU9rGunWsvoCTgnVYvUgGQWTgZDzyP6moS7VrYYjGQtBK3xmFpreziAAchwHxnTZ5DD25?cluster=devnet) |
| Old authority mints 1 token directly with the token program | Refused, `OwnerMismatch` (0x4) | [3nXeSu…CCKMD](https://explorer.solana.com/tx/3nXeSuFrHvQKufu5iLZgdzvMjTByXgjZsGLwjxzzmyetP9xAUmhAjHvHcySs6hy4ZK6gsWqyHQsKAhdHCcPcCKMD?cluster=devnet) |

## Status

All three instructions are built, covered by 31 tests that run the same sBPF v3 binary that is deployed, and checked on devnet with the demo above.

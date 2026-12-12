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

If time allows: releasing the mint authority back to the issuer.

Out of scope: real oracles, attestor rotation, multiple tokens, Token-2022.

## Instructions

| ID    | Handler            | Signer             | What it does |
|-------|--------------------|--------------------|--------------|
| IX-01 | `register_token`   | Issuer admin       | Moves the mint authority to the config PDA; records minter, attestors and staleness window |
| IX-02 | `post_attestation` | 2 of 3 attestors   | Replaces the stored reserve amount and timestamp |
| IX-03 | `mint_tokens`      | Minter             | Mints only if a fresh attestation covers the new supply |

## Status

Work in progress.

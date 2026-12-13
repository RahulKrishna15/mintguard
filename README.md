# MintGuard

**Reserve-checked minting for Solana tokens.** MintGuard holds a token's mint authority in a PDA and refuses any mint that would push supply above the reserves that 2 of 3 attestors last signed for, or that relies on an attestation older than the staleness window.

Program ID (devnet): [`C8aMyjfk4RTBJhj5Ugj9RynJyJni1XzAVx3cuFyxCHrU`](https://explorer.solana.com/address/C8aMyjfk4RTBJhj5Ugj9RynJyJni1XzAVx3cuFyxCHrU?cluster=devnet)

---

## What it does

A stablecoin promises that every token is backed by something real, but today the only thing enforcing that is whoever holds the mint key. If that key leaks, or the minting code has a bug, unbacked tokens hit the market before anyone notices. Cashio lost about $52.8M this way in March 2022. MintGuard turns "trust our monthly report" into a rule the chain checks on every mint.

- **Issuer Admin**: registers an existing token, handing its mint authority to MintGuard, and sets the minter, the three attestors and the staleness window.
- **Attestors**: post reserve reports. Each report needs signatures from 2 different registered attestors and replaces the previous one.
- **Minter**: the issuer's operations key. It asks for new mints, and MintGuard decides whether they go through.

**The mint authority is a PDA.** `register_token` moves the token's mint authority to the `config` PDA with `set_authority`. From then on no wallet can call the token program's `mint_to` directly. Every mint goes through `mint_tokens`, which signs the CPI with the PDA's seeds only after the checks pass.

**Nothing about the token changes.** It is a plain SPL Token mint. An issuer joins by handing over the mint authority; holders, accounts and decimals stay the same.

**Units.** Reserves are stored in the token's base units (6 decimals), so `supply` and `reserve.amount` are compared directly.

---

## Screenshots

| Tests | Devnet deploy |
|-------|---------------|
| ![31 tests passing](ss/screenshot-2026-12-13_20-43-55-zed.png) | ![Program deployed to devnet](ss/screenshot-2026-12-13_21-01-21-zed.png) |

---

## Architecture

```
  Issuer Admin ── register_token ──►  not registered yet?  signer is mint authority?
                                      3 different attestors?  window > 0?
                                            │
                                            ├──► creates [config PDA]   minter, attestors, window
                                            ├──► creates [reserve PDA]  amount 0, t = 0
                                            └──► token::set_authority (signed by admin)
                                                 mint authority ──► [config PDA]

  any 2 of X/Y/Z ── post_attestation ──►  2 different signers?  both registered?
                                          newer than stored?  not in the future?
                                            │
                                            ▼
                                       [reserve PDA]  amount, timestamp   (replaced)
                                            │
                                            │ read by mint_tokens
                                            ▼
  Minter ── mint_tokens ──►  signer is minter?  amount > 0?  attestation exists?
                             attestation within window?  supply + amount <= reserve?
                                            │ yes
                                            ▼
                             token::mint_to (signed by [config PDA] seeds)
                                            │
                                            ▼
                             recipient token account += amount,  mint supply += amount

  any other wallet ── token::mint_to directly ──►  refused by the token program
                                                   (the mint authority is the config PDA)
```

The program enforces:

- Only the token's current mint authority can register it, and only once.
- An attestation needs two different registered attestors. One attestor signing twice, or an outsider co-signing, is refused.
- A mint is refused when no attestation exists, when the latest one is older than the staleness window, when the new supply would exceed reserves, or when the amount is zero.
- After registration, no wallet can mint the token except through MintGuard.

---

## Instructions

| Instruction | Caller | Effect |
|-------------|--------|--------|
| `register_token(minter, attestors, staleness_window)` | issuer admin (current mint authority) | Creates `config` and `reserve`, moves the mint authority to the `config` PDA |
| `post_attestation(amount, timestamp)` | 2 of 3 attestors | Replaces the stored reserve amount and timestamp |
| `mint_tokens(amount)` | minter | Mints to the recipient if a fresh attestation covers the new supply |

Errors:

| Instruction | Errors |
|-------------|--------|
| `register_token` | `NotMintAuthority`, `AlreadyRegistered`, `DuplicateAttestors`, `ZeroWindow` |
| `post_attestation` | `NotAttestor`, `NotEnoughAttestors`, `TimestampNotNewer`, `TimestampInFuture` |
| `mint_tokens` | `NotMinter`, `NoAttestation`, `StaleAttestation`, `ExceedsReserves`, `ZeroAmount` |

---

## Accounts & PDAs

| Account | Seeds | Fields |
|---------|-------|--------|
| `Config` | `["config", mint]` | `admin`, `mint`, `minter`, `attestors: [Pubkey; 3]`, `staleness_window`, `bump` |
| `Reserve` | `["reserve", mint]` | `amount`, `timestamp`, `bump` |

The `config` PDA is also the token's mint authority. A `reserve` with `timestamp = 0` means no attestation has been posted yet.

---

## What changed from the original spec

The program follows the specification's three instructions and nineteen requirements. A few details were tightened while building it:

- **A negative staleness window is refused too.** The spec only names zero. A negative window is just as unusable, so `ZeroWindow` covers both.
- **`config` and `reserve` use `init_if_needed`.** A second registration then reaches the handler and fails with `AlreadyRegistered`, not a generic "account already in use" error.
- **Extra edge cases are tested.** An attestation exactly at the window edge is accepted, a timestamp equal to now is accepted, reserves can go down (and stop minting), a huge amount cannot overflow, and a recipient account or `config` for a different mint is refused.
- **SPL Token only.** The Letter of Intent mentioned Token-2022; the spec moved it out of scope.
- **The terminal app replaces the devnet example script.** It runs the same flow, plus every refusal case, against Surfpool or devnet.

---

## Layout

```
mintguard/
├── programs/mintguard/
│   ├── src/
│   │   ├── lib.rs                    # program entry, instruction handlers
│   │   ├── state.rs                  # Config, Reserve
│   │   ├── error.rs                  # MintGuardError, one per refusal
│   │   ├── constants.rs              # PDA seeds
│   │   └── instructions/
│   │       ├── register_token.rs     # IX-01
│   │       ├── post_attestation.rs   # IX-02
│   │       └── mint_tokens.rs        # IX-03
│   └── tests/
│       ├── common/mod.rs             # LiteSVM setup and helpers
│       ├── register_token.rs         # REQ-01 to REQ-06
│       ├── post_attestation.rs       # REQ-07 to REQ-11
│       ├── mint_tokens.rs            # REQ-12 to REQ-17
│       └── fuzz.rs                   # REQ-18, REQ-19
├── app/src/
│   ├── main.rs                       # terminal app entry and event loop
│   ├── app.rs                        # actions and state
│   ├── chain.rs                      # RPC, role keypairs, Surfpool
│   └── ui.rs                         # ratatui screens
├── ss/                               # screenshots
└── Anchor.toml
```

Tests run the compiled sBPF v3 program in [LiteSVM](https://github.com/LiteSVM/litesvm). Each test name starts with the requirement it checks (`req01_...` to `req19_...`). The fuzz tests run long random sequences of attestations, mints and clock moves with fixed seeds, so a failure replays the same way.

---

## Run it yourself

**1. Install the tools.** Rust (the repo pins 1.98.0), Solana CLI 4.3.0 or later (platform-tools v1.57), Anchor CLI 1.1.2, and [Surfpool](https://github.com/txtx/surfpool) for the local app.

**2. Build.** Devnet only accepts sBPF v3 programs, and Anchor 1.1.2 on its own builds v0, so run `cargo build-sbf` after `anchor build`:

```bash
anchor build
cd programs/mintguard && cargo build-sbf --tools-version v1.57 --arch v3 && cd ../..
```

**3. Test.** Runs all 31 tests against the same binary that gets deployed:

```bash
cargo test
```

**5. Run the terminal app.** Pick **Local test** (the app starts Surfpool and loads the program) or **Devnet test** (the deployed program, paid for by `~/.config/solana/id.json`, which needs at least 0.05 SOL). The minter, attestors X, Y, Z and an outsider each get a keypair in `app/keys/`, so you can act as any role from one screen:

```bash
cargo run -p mintguard-app
```

From the app you can create a stablecoin, register it, post attestations (X + Y, Y + Z, X alone, X + outsider), mint, try to mint directly or take the authority back, and on local move the clock 6 or 25 hours to watch an attestation go stale. On devnet the staleness window is 120 seconds, since the clock can't be moved there.

---

## Roadmap

Things the two-week scope left out:

- **`release_authority`**: a paused, time-delayed way for the issuer to take the mint authority back.
- **Real oracles**: read reserves from a Proof of Reserve feed instead of attestor reports.
- **Attestor rotation**: replace an attestor without re-registering the token.
- **Multiple tokens** per deployment, and **Token-2022** support.

so on..

---

Turbin3 Q4 26 Builders Capstone by **Rahul Krishna [@RahulKrishna15](https://github.com/RahulKrishna15)** & **Leela Sankhar [@0xleelu](https://github.com/0xleelu)**

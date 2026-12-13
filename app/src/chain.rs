//! Everything that talks to the network: role keypairs, the local Surfpool process,
//! the MintGuard and token instructions, sending transactions, reading the on-chain
//! status and the Surfpool cheatcodes (load the program, move the clock).

use {
    anchor_lang::{
        prelude::Pubkey,
        solana_program::{instruction::Instruction, system_program},
        AccountDeserialize, InstructionData, ToAccountMetas,
    },
    anyhow::{anyhow, bail, Context, Result},
    mintguard::{error::MintGuardError, Config, Reserve, CONFIG_SEED, RESERVE_SEED},
    serde_json::json,
    solana_commitment_config::CommitmentConfig,
    solana_keypair::{read_keypair_file, write_keypair_file, Keypair},
    solana_program_pack::Pack,
    solana_rpc_client::{
        api::{config::RpcSendTransactionConfig, request::RpcRequest},
        rpc_client::RpcClient,
    },
    solana_signer::Signer,
    solana_system_interface::instruction::{create_account, transfer},
    solana_transaction::Transaction,
    spl_token_interface::{
        instruction::{initialize_account3, initialize_mint2, mint_to, set_authority, AuthorityType},
        state::{Account as TokenAccount, Mint},
        ID as TOKEN_ID,
    },
    std::{
        cell::RefCell,
        path::PathBuf,
        process::{Child, Command, Stdio},
        thread::sleep,
        time::{Duration, Instant},
    },
};

pub const DECIMALS: u8 = 6;
pub const UNIT: u64 = 10u64.pow(DECIMALS as u32);
pub const HOUR: i64 = 60 * 60;
pub const LAMPORTS_PER_SOL: u64 = 1_000_000_000;
/// Devnet: the issuer needs this much SOL for fees and the rent of new accounts.
pub const DEVNET_MIN_LAMPORTS: u64 = 50_000_000;
pub const LOCAL_URL: &str = "http://127.0.0.1:8899";
pub const DEVNET_URL: &str = "https://api.devnet.solana.com";
const CLOCK_SYSVAR: Pubkey = anchor_lang::pubkey!("SysvarC1ock11111111111111111111111111111111");

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Network {
    /// Surfpool on localhost: the app starts it, loads the program and can move the clock.
    Local,
    Devnet,
}

impl Network {
    pub fn name(self) -> &'static str {
        match self {
            Network::Local => "local",
            Network::Devnet => "devnet",
        }
    }
    pub fn url(self) -> &'static str {
        match self {
            Network::Local => LOCAL_URL,
            Network::Devnet => DEVNET_URL,
        }
    }
    /// Staleness window used when registering. Devnet can't move the clock, so the
    /// window is short there to make "stale" reachable during a demo.
    pub fn window(self) -> i64 {
        match self {
            Network::Local => 24 * HOUR,
            Network::Devnet => 120,
        }
    }
}

/// One keypair per actor. Local: all from app/keys/. Devnet: the issuer is the Solana
/// CLI wallet (~/.config/solana/id.json), the others still come from app/keys/.
pub struct Roles {
    pub issuer: Keypair,
    pub minter: Keypair,
    pub attestors: [Keypair; 3],
    pub outsider: Keypair,
    pub recipient: Keypair,
}

impl Roles {
    pub fn load(network: Network) -> Result<Self> {
        let dir = keys_dir();
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let get = |name: &str| -> Result<Keypair> {
            let path = dir.join(format!("{name}.json"));
            if path.exists() {
                read_keypair_file(&path).map_err(|e| anyhow!("reading {}: {e}", path.display()))
            } else {
                let kp = Keypair::new();
                write_keypair_file(&kp, &path).map_err(|e| anyhow!("writing {}: {e}", path.display()))?;
                Ok(kp)
            }
        };
        let issuer = match network {
            Network::Local => get("issuer")?,
            Network::Devnet => {
                let path = cli_wallet_path();
                read_keypair_file(&path).map_err(|e| anyhow!("reading the Solana CLI wallet {}: {e}", path.display()))?
            }
        };
        Ok(Roles {
            issuer,
            minter: get("minter")?,
            attestors: [get("attestor-x")?, get("attestor-y")?, get("attestor-z")?],
            outsider: get("outsider")?,
            recipient: get("recipient")?,
        })
    }

    /// A readable name for a known address.
    pub fn label(&self, key: &Pubkey, config: Option<Pubkey>) -> String {
        if Some(*key) == config {
            return "MintGuard PDA".into();
        }
        let names = [
            (self.issuer.pubkey(), "Issuer"),
            (self.minter.pubkey(), "Minter"),
            (self.attestors[0].pubkey(), "X"),
            (self.attestors[1].pubkey(), "Y"),
            (self.attestors[2].pubkey(), "Z"),
            (self.outsider.pubkey(), "Outsider"),
        ];
        names.iter().find(|(k, _)| k == key).map(|(_, n)| n.to_string()).unwrap_or_else(|| short(key))
    }
}

pub fn keys_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("keys")
}

pub fn cli_wallet_path() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config/solana/id.json")
}

pub fn short(key: &impl ToString) -> String {
    let s = key.to_string();
    if s.len() <= 10 {
        return s;
    }
    format!("{}…{}", &s[..4], &s[s.len() - 4..])
}

/// A Surfpool process started by the app. Stopped when dropped (when the app exits).
pub struct LocalNet {
    child: Option<Child>,
}

impl LocalNet {
    /// Uses a Surfpool that is already running on :8899, or starts one (offline, no
    /// auto-deploy) in a temp folder.
    pub fn start() -> Result<Self> {
        let probe = RpcClient::new(LOCAL_URL.to_string());
        if probe.get_health().is_ok() {
            return Ok(LocalNet { child: None });
        }
        let dir = std::env::temp_dir().join("mintguard-surfpool");
        std::fs::create_dir_all(&dir)?;
        let log = std::fs::File::create(dir.join("surfpool.log"))?;
        let child = Command::new("surfpool")
            .args(["start", "--offline", "--no-tui", "--no-deploy", "--no-studio"])
            .env("NO_DNA", "1")
            .current_dir(&dir)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn()
            .context("starting surfpool (is it installed and on PATH?)")?;
        let net = LocalNet { child: Some(child) };
        for _ in 0..60 {
            if probe.get_health().is_ok() {
                return Ok(net);
            }
            sleep(Duration::from_millis(500));
        }
        bail!("surfpool did not start within 30 s (log: {})", dir.join("surfpool.log").display())
    }

    pub fn started_by_app(&self) -> bool {
        self.child.is_some()
    }
}

impl Drop for LocalNet {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The token being demoed: its mint, the PDAs and a token account to mint into.
#[derive(Clone, Copy)]
pub struct Token {
    pub mint: Pubkey,
    pub config: Pubkey,
    pub reserve: Pubkey,
    pub recipient_account: Pubkey,
}

impl Token {
    fn new(mint: Pubkey, recipient_account: Pubkey) -> Self {
        let (config, _) = Pubkey::find_program_address(&[CONFIG_SEED, mint.as_ref()], &mintguard::id());
        let (reserve, _) = Pubkey::find_program_address(&[RESERVE_SEED, mint.as_ref()], &mintguard::id());
        Token { mint, config, reserve, recipient_account }
    }
}

/// What the status panel shows. Every field is read from the chain, never assumed.
#[derive(Default, Clone)]
pub struct Status {
    /// The cluster's clock when this status was read, and when (on this machine).
    pub now: i64,
    pub fetched_at: Option<Instant>,
    pub issuer_lamports: u64,
    pub supply: u64,
    pub mint_authority: Option<Pubkey>,
    pub config: Option<Config>,
    pub reserve: Option<Reserve>,
    pub recipient_balance: u64,
}

pub enum Gate {
    NoToken,
    NotRegistered,
    NoAttestation,
    Stale { age: i64, window: i64 },
    ReservesBelowSupply,
    Open { headroom: u64 },
}

impl Status {
    /// The cluster's clock right now: the last value read plus the time since, so the
    /// countdown keeps moving between refreshes.
    pub fn now_estimate(&self) -> i64 {
        self.now + self.fetched_at.map(|t| t.elapsed().as_secs() as i64).unwrap_or(0)
    }

    /// Seconds left before the attestation goes stale (negative once it has), with the
    /// window. None when there is no attestation yet.
    pub fn freshness(&self, now: i64) -> Option<(i64, i64)> {
        let (config, reserve) = (self.config.as_ref()?, self.reserve.as_ref()?);
        (reserve.timestamp != 0)
            .then(|| (config.staleness_window - (now - reserve.timestamp), config.staleness_window))
    }

    /// Whether the minter could mint at `now`, and if not, why. Mirrors the checks in
    /// mint_tokens so the audience can predict the program's answer.
    pub fn gate(&self, token: Option<&Token>, now: i64) -> Gate {
        let (Some(_), Some(config), Some(reserve)) = (token, &self.config, &self.reserve) else {
            return if token.is_none() { Gate::NoToken } else { Gate::NotRegistered };
        };
        if reserve.timestamp == 0 {
            return Gate::NoAttestation;
        }
        let age = now - reserve.timestamp;
        if age > config.staleness_window {
            return Gate::Stale { age, window: config.staleness_window };
        }
        if reserve.amount <= self.supply {
            return Gate::ReservesBelowSupply;
        }
        Gate::Open { headroom: reserve.amount - self.supply }
    }
}

pub struct Chain {
    pub rpc: RpcClient,
    pub network: Network,
    /// The blockhash of the last transaction we sent, so two identical clicks in a row
    /// don't produce byte-identical (duplicate) transactions.
    last_blockhash: RefCell<String>,
}

/// The outcome of one transaction, ready for the log.
pub struct Outcome {
    pub ok: bool,
    pub detail: String,
    pub signature: Option<String>,
}

impl Chain {
    pub fn connect(network: Network) -> Self {
        let rpc = RpcClient::new_with_commitment(network.url().to_string(), CommitmentConfig::confirmed());
        Chain { rpc, network, last_blockhash: RefCell::new(String::new()) }
    }

    pub fn balance(&self, key: &Pubkey) -> Result<u64> {
        Ok(self.rpc.get_balance(key)?)
    }

    /// Local: load target/deploy/mintguard.so at the real program ID with a Surfpool
    /// cheatcode.
    pub fn load_program(&self) -> Result<()> {
        let so = program_so_path();
        let bytes = std::fs::read(&so)
            .with_context(|| format!("reading {} (build the program first, see README)", so.display()))?;
        for (i, chunk) in bytes.chunks(200_000).enumerate() {
            self.cheat("surfnet_writeProgram", json!([mintguard::id().to_string(), hex(chunk), i * 200_000]))
                .context("loading the program into Surfpool")?;
        }
        Ok(())
    }

    /// Local: give the issuer 100 SOL (it pays every fee).
    pub fn fund_issuer(&self, roles: &Roles) -> Result<()> {
        if self.balance(&roles.issuer.pubkey())? < 10 * LAMPORTS_PER_SOL {
            let sig = self.rpc.request_airdrop(&roles.issuer.pubkey(), 100 * LAMPORTS_PER_SOL)?;
            self.wait(&sig.to_string())?;
        }
        Ok(())
    }

    /// Devnet: the program must be deployed and executable.
    pub fn check_program(&self) -> Result<()> {
        let acc = self.rpc.get_account(&mintguard::id()).context("program not found")?;
        if !acc.executable {
            bail!("{} is not an executable program", mintguard::id());
        }
        Ok(())
    }

    fn cheat(&self, method: &'static str, params: serde_json::Value) -> Result<serde_json::Value> {
        Ok(self.rpc.send(RpcRequest::Custom { method }, params)?)
    }

    /// The cluster's clock, read from the Clock sysvar (what the program sees).
    pub fn now(&self) -> Result<i64> {
        let data = self.rpc.get_account_data(&CLOCK_SYSVAR)?;
        Ok(i64::from_le_bytes(data[32..40].try_into()?))
    }

    /// Local only: move the on-chain clock forward.
    pub fn skip_time(&self, seconds: i64) -> Result<()> {
        if self.network != Network::Local {
            bail!("time travel only works on the local network");
        }
        let target = self.now()? + seconds;
        // Surfpool takes the target in milliseconds.
        self.cheat("surfnet_timeTravel", json!([{ "absoluteTimestamp": target * 1000 }]))?;
        Ok(())
    }

    pub fn status(&self, roles: &Roles, token: Option<&Token>) -> Result<Status> {
        let mut s = Status {
            now: self.now()?,
            fetched_at: Some(Instant::now()),
            issuer_lamports: self.balance(&roles.issuer.pubkey())?,
            ..Default::default()
        };
        let Some(t) = token else { return Ok(s) };
        let accounts = self.rpc.get_multiple_accounts(&[t.mint, t.config, t.reserve, t.recipient_account])?;
        if let Some(mint) = &accounts[0] {
            let m = Mint::unpack(&mint.data)?;
            s.supply = m.supply;
            s.mint_authority = m.mint_authority.into();
        }
        // Only trust account data owned by MintGuard.
        s.config = accounts[1]
            .as_ref()
            .filter(|a| a.owner == mintguard::id())
            .and_then(|a| Config::try_deserialize(&mut a.data.as_slice()).ok());
        s.reserve = accounts[2]
            .as_ref()
            .filter(|a| a.owner == mintguard::id())
            .and_then(|a| Reserve::try_deserialize(&mut a.data.as_slice()).ok());
        if let Some(acc) = &accounts[3] {
            s.recipient_balance = TokenAccount::unpack(&acc.data)?.amount;
        }
        Ok(s)
    }

    /// A fresh plain SPL mint (6 decimals) with the issuer as mint authority, plus a
    /// token account for the recipient: the "existing stablecoin" before it joins.
    pub fn create_token(&self, roles: &Roles) -> Result<(Token, Outcome)> {
        let mint = Keypair::new();
        let account = Keypair::new();
        let issuer = &roles.issuer;
        let mint_rent = self.rpc.get_minimum_balance_for_rent_exemption(Mint::LEN)?;
        let acct_rent = self.rpc.get_minimum_balance_for_rent_exemption(TokenAccount::LEN)?;
        let ixs = [
            create_account(&issuer.pubkey(), &mint.pubkey(), mint_rent, Mint::LEN as u64, &TOKEN_ID),
            initialize_mint2(&TOKEN_ID, &mint.pubkey(), &issuer.pubkey(), None, DECIMALS)?,
            create_account(&issuer.pubkey(), &account.pubkey(), acct_rent, TokenAccount::LEN as u64, &TOKEN_ID),
            initialize_account3(&TOKEN_ID, &account.pubkey(), &mint.pubkey(), &roles.recipient.pubkey())?,
        ];
        let out = self.send(&ixs, issuer, &[&mint, &account], Target::Token);
        Ok((Token::new(mint.pubkey(), account.pubkey()), out))
    }

    /// register_token signed by `signer`, with the roles' minter and attestors. The
    /// signer is the admin and pays for the two new accounts.
    pub fn register(&self, roles: &Roles, t: &Token, signer: &Keypair, attestors: [Pubkey; 3]) -> Outcome {
        let ix = Instruction::new_with_bytes(
            mintguard::id(),
            &mintguard::instruction::RegisterToken {
                minter: roles.minter.pubkey(),
                attestors,
                staleness_window: self.network.window(),
            }
            .data(),
            mintguard::accounts::RegisterToken {
                admin: signer.pubkey(),
                mint: t.mint,
                config: t.config,
                reserve: t.reserve,
                token_program: TOKEN_ID,
                system_program: system_program::ID,
            }
            .to_account_metas(None),
        );
        // Someone other than the issuer (the outsider) has no SOL for the rent of the
        // new accounts, which would fail before MintGuard's own check runs. So the issuer
        // tops it up in the same transaction; if the registration is refused, the
        // top-up is rolled back too.
        let mut ixs = vec![];
        if signer.pubkey() != roles.issuer.pubkey() {
            ixs.push(transfer(&roles.issuer.pubkey(), &signer.pubkey(), 10_000_000));
        }
        ixs.push(ix);
        self.send(&ixs, &roles.issuer, &[signer], Target::MintGuard)
    }

    /// post_attestation signed by `a` and `b`, dated "now" on the cluster's clock.
    pub fn attest(&self, roles: &Roles, t: &Token, a: &Keypair, b: &Keypair, tokens: u64) -> Result<Outcome> {
        let ix = Instruction::new_with_bytes(
            mintguard::id(),
            &mintguard::instruction::PostAttestation { amount: tokens * UNIT, timestamp: self.now()? }.data(),
            mintguard::accounts::PostAttestation {
                attestor_a: a.pubkey(),
                attestor_b: b.pubkey(),
                mint: t.mint,
                config: t.config,
                reserve: t.reserve,
            }
            .to_account_metas(None),
        );
        Ok(self.send(&[ix], &roles.issuer, &[a, b], Target::MintGuard))
    }

    /// mint_tokens signed by `signer`, into the recipient's token account.
    pub fn mint(&self, roles: &Roles, t: &Token, signer: &Keypair, tokens: u64) -> Outcome {
        let ix = Instruction::new_with_bytes(
            mintguard::id(),
            &mintguard::instruction::MintTokens { amount: tokens * UNIT }.data(),
            mintguard::accounts::MintTokens {
                minter: signer.pubkey(),
                config: t.config,
                reserve: t.reserve,
                mint: t.mint,
                recipient_token_account: t.recipient_account,
                token_program: TOKEN_ID,
            }
            .to_account_metas(None),
        );
        self.send(&[ix], &roles.issuer, &[signer], Target::MintGuard)
    }

    /// The bypass attempt: `signer` calls the token program's mint_to directly.
    pub fn direct_mint(&self, roles: &Roles, t: &Token, signer: &Keypair, tokens: u64) -> Result<Outcome> {
        let ix = mint_to(&TOKEN_ID, &t.mint, &t.recipient_account, &signer.pubkey(), &[], tokens * UNIT)?;
        Ok(self.send(&[ix], &roles.issuer, &[signer], Target::Token))
    }

    /// The other bypass attempt: `signer` tries to take the mint authority back.
    pub fn take_authority(&self, roles: &Roles, t: &Token, signer: &Keypair) -> Result<Outcome> {
        let ix = set_authority(&TOKEN_ID, &t.mint, Some(&signer.pubkey()), AuthorityType::MintTokens, &signer.pubkey(), &[])?;
        Ok(self.send(&[ix], &roles.issuer, &[signer], Target::Token))
    }

    /// Sends without preflight so refused transactions also land on-chain (and can be
    /// opened in the explorer), then waits for the result.
    fn send(&self, ixs: &[Instruction], payer: &Keypair, extra: &[&Keypair], target: Target) -> Outcome {
        let run = || -> Result<(String, Option<String>)> {
            let mut signers: Vec<&Keypair> = vec![payer];
            for kp in extra {
                if !signers.iter().any(|s| s.pubkey() == kp.pubkey()) {
                    signers.push(kp);
                }
            }
            let mut blockhash = self.rpc.get_latest_blockhash()?;
            for _ in 0..20 {
                if blockhash.to_string() != *self.last_blockhash.borrow() {
                    break;
                }
                sleep(Duration::from_millis(150));
                blockhash = self.rpc.get_latest_blockhash()?;
            }
            *self.last_blockhash.borrow_mut() = blockhash.to_string();
            let tx = Transaction::new_signed_with_payer(ixs, Some(&payer.pubkey()), &signers, blockhash);
            let cfg = RpcSendTransactionConfig { skip_preflight: true, ..Default::default() };
            let sig = self.rpc.send_transaction_with_config(&tx, cfg)?.to_string();
            let err = self.wait(&sig)?;
            Ok((sig, err))
        };
        match run() {
            Ok((sig, None)) => Outcome { ok: true, detail: "accepted".into(), signature: Some(sig) },
            Ok((sig, Some(err))) => Outcome { ok: false, detail: explain(&err, target), signature: Some(sig) },
            Err(e) => Outcome { ok: false, detail: explain(&format!("{e:#}"), target), signature: None },
        }
    }

    /// Waits for a signature; returns the transaction error, if any.
    fn wait(&self, sig: &str) -> Result<Option<String>> {
        let sig = sig.parse()?;
        for _ in 0..100 {
            if let Some(status) = self.rpc.get_signature_status(&sig)? {
                return Ok(status.err().map(|e| e.to_string()));
            }
            sleep(Duration::from_millis(300));
        }
        bail!("transaction {sig} was not confirmed in time")
    }

    /// Solana Explorer link. Local links point the explorer at the local Surfpool, so
    /// they work while it is running.
    pub fn explorer(&self, sig: &str) -> String {
        match self.network {
            Network::Devnet => format!("https://explorer.solana.com/tx/{sig}?cluster=devnet"),
            Network::Local => {
                format!("https://explorer.solana.com/tx/{sig}?cluster=custom&customUrl=http%3A%2F%2F127.0.0.1%3A8899")
            }
        }
    }
}

/// Opens a URL in the default browser, without blocking or printing into the TUI.
pub fn open_in_browser(url: &str) {
    let cmd = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let _ = Command::new(cmd).arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}

#[derive(Clone, Copy)]
enum Target {
    MintGuard,
    Token,
}

/// Turns "custom program error: 0x177b" into "ExceedsReserves".
fn explain(raw: &str, target: Target) -> String {
    let Some(hex_code) = raw.split("custom program error: 0x").nth(1) else {
        return simplify(raw);
    };
    let digits: String = hex_code.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    let Ok(code) = u32::from_str_radix(&digits, 16) else { return simplify(raw) };
    match target {
        Target::MintGuard => {
            if let Some(e) = MINTGUARD_ERRORS.iter().find(|e| u32::from(**e) == code) {
                return format!("{e:?}");
            }
            match code {
                2001 => "ConstraintHasOne".into(),
                2006 => "ConstraintSeeds".into(),
                3012 => "AccountNotInitialized".into(),
                _ => format!("program error {code}"),
            }
        }
        Target::Token => match code {
            4 => "OwnerMismatch (not the mint authority)".into(),
            _ => format!("token program error {code}"),
        },
    }
}

fn simplify(raw: &str) -> String {
    if raw.contains("insufficient lamports") || raw.contains("InsufficientFunds") {
        return "insufficient SOL".into();
    }
    raw.lines().next().unwrap_or(raw).chars().take(80).collect()
}

const MINTGUARD_ERRORS: [MintGuardError; 13] = [
    MintGuardError::NotMintAuthority,
    MintGuardError::AlreadyRegistered,
    MintGuardError::DuplicateAttestors,
    MintGuardError::ZeroWindow,
    MintGuardError::NotAttestor,
    MintGuardError::NotEnoughAttestors,
    MintGuardError::TimestampNotNewer,
    MintGuardError::TimestampInFuture,
    MintGuardError::NotMinter,
    MintGuardError::NoAttestation,
    MintGuardError::StaleAttestation,
    MintGuardError::ExceedsReserves,
    MintGuardError::ZeroAmount,
];

fn program_so_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/deploy/mintguard.so")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

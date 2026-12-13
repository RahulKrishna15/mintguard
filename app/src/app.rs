//! Demo state: which screen is showing, the action menu (grouped by role), the
//! transaction list, and what each action does on-chain.

use {
    crate::chain::{Chain, LocalNet, Network, Outcome, Roles, Status, Token, HOUR},
    anyhow::Result,
    ratatui::{layout::Rect, widgets::{ListState, TableState}},
    solana_signer::Signer,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    CreateToken,
    Register,
    DirectMint,
    TakeBack,
    AttestXY,
    AttestYZ,
    AttestXTwice,
    AttestXOutsider,
    Mint,
    MintZero,
    OutsiderRegister,
    OutsiderMint,
    Skip6h,
    Skip25h,
}

/// A row in the action menu: either a role heading or an action.
pub enum Row {
    Header(&'static str),
    Item(Action, &'static str),
}

const MENU: &[Row] = &[
    Row::Header("ISSUER"),
    Row::Item(Action::CreateToken, "Create stablecoin"),
    Row::Item(Action::Register, "Register with MintGuard"),
    Row::Item(Action::DirectMint, "Mint directly (bypass)"),
    Row::Item(Action::TakeBack, "Reclaim mint authority (bypass)"),
    Row::Header("ATTESTORS"),
    Row::Item(Action::AttestXY, "Attest reserves  X + Y"),
    Row::Item(Action::AttestYZ, "Attest reserves  Y + Z"),
    Row::Item(Action::AttestXTwice, "Attest reserves  X alone"),
    Row::Item(Action::AttestXOutsider, "Attest reserves  X + Outsider"),
    Row::Header("MINTER"),
    Row::Item(Action::Mint, "Mint"),
    Row::Item(Action::MintZero, "Mint 0"),
    Row::Header("OUTSIDER"),
    Row::Item(Action::OutsiderRegister, "Register the token"),
    Row::Item(Action::OutsiderMint, "Mint"),
    Row::Header("CLOCK"),
    Row::Item(Action::Skip6h, "Forward 6 hours"),
    Row::Item(Action::Skip25h, "Forward 25 hours"),
];

impl Action {
    /// Actions that ask for a token amount first, with its default.
    pub fn amount_prompt(self) -> Option<(&'static str, u64)> {
        match self {
            Action::AttestXY | Action::AttestYZ | Action::AttestXTwice | Action::AttestXOutsider => {
                Some(("Reserves to attest, in tokens", 1_000))
            }
            Action::Mint | Action::OutsiderMint => Some(("Tokens to mint", 100)),
            Action::DirectMint => Some(("Tokens to mint", 1_000_000)),
            _ => None,
        }
    }

    pub fn actor(self) -> &'static str {
        match self {
            Action::CreateToken | Action::Register | Action::DirectMint | Action::TakeBack => "Issuer",
            Action::AttestXY => "X + Y",
            Action::AttestYZ => "Y + Z",
            Action::AttestXTwice => "X + X",
            Action::AttestXOutsider => "X + Outsider",
            Action::Mint | Action::MintZero => "Minter",
            Action::OutsiderRegister | Action::OutsiderMint => "Outsider",
            Action::Skip6h | Action::Skip25h => "Clock",
        }
    }

    /// The instruction this action sends, as shown in the transaction list.
    pub fn instruction(self) -> &'static str {
        match self {
            Action::CreateToken => "create_mint",
            Action::Register | Action::OutsiderRegister => "register_token",
            Action::DirectMint => "token::mint_to",
            Action::TakeBack => "token::set_authority",
            Action::AttestXY | Action::AttestYZ | Action::AttestXTwice | Action::AttestXOutsider => "post_attestation",
            Action::Mint | Action::MintZero | Action::OutsiderMint => "mint_tokens",
            Action::Skip6h | Action::Skip25h => "time travel",
        }
    }

    pub fn label(self) -> &'static str {
        MENU.iter()
            .find_map(|r| match r {
                Row::Item(a, l) if *a == self => Some(*l),
                _ => None,
            })
            .unwrap_or("")
    }

    fn local_only(self) -> bool {
        matches!(self, Action::Skip6h | Action::Skip25h)
    }
}

/// One line in the transaction list.
pub struct Tx {
    pub n: usize,
    pub actor: &'static str,
    pub instruction: &'static str,
    pub arg: String,
    pub ok: bool,
    pub result: String,
    pub signature: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    Waiting,
    Running,
    Done,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Actions,
    Transactions,
}

/// Everything that exists once a network is chosen and ready.
pub struct Session {
    pub chain: Chain,
    pub roles: Roles,
    pub token: Option<Token>,
    pub status: Status,
    // Kept alive for the session: dropping it stops the Surfpool the app started.
    pub _localnet: Option<LocalNet>,
}

pub struct App {
    pub session: Option<Session>,
    /// Start screen: 0 = local, 1 = devnet.
    pub choice: usize,
    pub start_error: Option<String>,
    /// While a network is being prepared: (step, state).
    pub steps: Vec<(String, StepState)>,
    pub txs: Vec<Tx>,
    pub menu: ListState,
    pub table: TableState,
    pub focus: Focus,
    /// Some while the amount box is open: (action, text typed so far).
    pub input: Option<(Action, String)>,
    pub busy: Option<String>,
    pub notice: Option<String>,
    pub quit: bool,
    // Where things were drawn last frame, for mouse clicks.
    pub hit_choices: [Rect; 2],
    pub hit_menu: Rect,
    pub hit_table: Rect,
}

impl App {
    pub fn new() -> Self {
        App {
            session: None,
            choice: 0,
            start_error: None,
            steps: vec![],
            txs: vec![],
            menu: ListState::default(),
            table: TableState::default(),
            focus: Focus::Actions,
            input: None,
            busy: None,
            notice: None,
            quit: false,
            hit_choices: [Rect::default(); 2],
            hit_menu: Rect::default(),
            hit_table: Rect::default(),
        }
    }

    pub fn network(&self) -> Option<Network> {
        self.session.as_ref().map(|s| s.chain.network)
    }

    /// The menu rows for the current network (the clock only exists locally).
    pub fn menu_rows(&self) -> Vec<&'static Row> {
        let local = self.network() != Some(Network::Devnet);
        MENU.iter()
            .filter(|r| match r {
                Row::Header(h) => local || *h != "CLOCK",
                Row::Item(a, _) => local || !a.local_only(),
            })
            .collect()
    }

    pub fn enter_main(&mut self, session: Session) {
        self.session = Some(session);
        self.steps.clear();
        self.start_error = None;
        let first = self.menu_rows().iter().position(|r| matches!(r, Row::Item(..)));
        self.menu.select(first);
        self.refresh();
    }

    pub fn refresh(&mut self) {
        let Some(s) = &mut self.session else { return };
        match s.chain.status(&s.roles, s.token.as_ref()) {
            Ok(status) => s.status = status,
            Err(e) => self.notice = Some(format!("Could not read status: {e:#}")),
        }
    }

    pub fn move_menu(&mut self, down: bool) {
        let rows = self.menu_rows();
        let n = rows.len();
        let mut i = self.menu.selected().unwrap_or(0);
        for _ in 0..n {
            i = if down { (i + 1) % n } else { (i + n - 1) % n };
            if matches!(rows[i], Row::Item(..)) {
                break;
            }
        }
        self.menu.select(Some(i));
    }

    pub fn move_table(&mut self, down: bool) {
        if self.txs.is_empty() {
            return;
        }
        let i = self.table.selected().unwrap_or(0);
        let i = if down { (i + 1).min(self.txs.len() - 1) } else { i.saturating_sub(1) };
        self.table.select(Some(i));
    }

    pub fn selected_action(&self) -> Option<Action> {
        match self.menu_rows().get(self.menu.selected()?)? {
            Row::Item(a, _) => Some(*a),
            Row::Header(_) => None,
        }
    }

    pub fn selected_link(&self) -> Option<String> {
        let s = self.session.as_ref()?;
        let tx = self.txs.get(self.table.selected()?)?;
        Some(s.chain.explorer(tx.signature.as_deref()?))
    }

    /// Runs an action. `amount` is in whole tokens for actions that take one.
    pub fn run(&mut self, action: Action, amount: u64) {
        self.notice = None;
        let arg = match action.amount_prompt() {
            Some(_) => fmt_int(amount),
            None if action == Action::MintZero => "0".into(),
            None => String::new(),
        };
        let out = match self.execute(action, amount) {
            Ok(Some(out)) => out,
            Ok(None) => {
                self.refresh();
                return;
            }
            Err(e) => Outcome { ok: false, detail: format!("{e:#}"), signature: None },
        };
        let n = self.txs.len() + 1;
        self.txs.insert(
            0,
            Tx {
                n,
                actor: action.actor(),
                instruction: action.instruction(),
                arg,
                ok: out.ok,
                result: out.detail,
                signature: out.signature,
            },
        );
        self.table.select(Some(0));
        self.refresh();
    }

    /// Ok(None) = nothing was sent (e.g. no token yet), with a notice instead.
    fn execute(&mut self, action: Action, amount: u64) -> Result<Option<Outcome>> {
        let s = self.session.as_mut().expect("session");
        if action == Action::CreateToken {
            let (token, out) = s.chain.create_token(&s.roles)?;
            if out.ok {
                s.token = Some(token);
            }
            return Ok(Some(out));
        }
        if action.local_only() {
            let secs = if action == Action::Skip6h { 6 * HOUR } else { 25 * HOUR };
            s.chain.skip_time(secs)?;
            self.notice = Some(format!("Clock moved forward {} hours", secs / HOUR));
            return Ok(None);
        }
        let Some(t) = s.token else {
            self.notice = Some("Create a stablecoin first (Issuer → Create stablecoin)".into());
            return Ok(None);
        };
        let (c, r) = (&s.chain, &s.roles);
        let [x, y, z] = &r.attestors;
        let all = [x.pubkey(), y.pubkey(), z.pubkey()];
        let out = match action {
            Action::Register => c.register(r, &t, &r.issuer, all),
            Action::OutsiderRegister => c.register(r, &t, &r.outsider, all),
            Action::DirectMint => c.direct_mint(r, &t, &r.issuer, amount)?,
            Action::TakeBack => c.take_authority(r, &t, &r.issuer)?,
            Action::AttestXY => c.attest(r, &t, x, y, amount)?,
            Action::AttestYZ => c.attest(r, &t, y, z, amount)?,
            Action::AttestXTwice => c.attest(r, &t, x, x, amount)?,
            Action::AttestXOutsider => c.attest(r, &t, x, &r.outsider, amount)?,
            Action::Mint => c.mint(r, &t, &r.minter, amount),
            Action::MintZero => c.mint(r, &t, &r.minter, 0),
            Action::OutsiderMint => c.mint(r, &t, &r.outsider, amount),
            Action::CreateToken | Action::Skip6h | Action::Skip25h => unreachable!(),
        };
        Ok(Some(out))
    }
}

/// 1234567 → "1,234,567".
pub fn fmt_int(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

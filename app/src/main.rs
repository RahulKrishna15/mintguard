//! MintGuard terminal demo.
//!
//!     cargo run -p mintguard-app
//!
//! Pick "Local test" (the app starts Surfpool itself and loads the program) or "Devnet
//! test" (the deployed program, paid for by the Solana CLI wallet). Every other role
//! (minter, attestors X/Y/Z, outsider) has its own keypair in app/keys/, so you act as
//! any of them from one screen, without switching wallets.

mod app;
mod chain;
mod ui;

use {
    anyhow::{bail, Result},
    app::{Action, App, Focus, Row, Session, StepState},
    chain::{Chain, LocalNet, Network, Roles, DEVNET_MIN_LAMPORTS, LAMPORTS_PER_SOL},
    ratatui::{
        crossterm::{
            event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, MouseButton, MouseEventKind},
            execute,
        },
        layout::{Position, Rect},
        DefaultTerminal,
    },
    solana_signer::Signer,
    std::time::{Duration, Instant},
};

fn main() -> Result<()> {
    let mut terminal = ratatui::init();
    execute!(std::io::stdout(), EnableMouseCapture)?;
    let mut app = App::new();
    let result = run(&mut terminal, &mut app);
    let _ = execute!(std::io::stdout(), DisableMouseCapture);
    ratatui::restore();
    // Dropping the app stops a Surfpool the app started.
    drop(app);
    result
}

fn run(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    let mut last_refresh = Instant::now();
    while !app.quit {
        terminal.draw(|f| ui::draw(f, app))?;

        // No key for a moment: redraw so the countdown ticks, and now and then re-read
        // the chain so the status stays true (devnet less often, its RPC is slower).
        if !event::poll(Duration::from_millis(250))? {
            let every = match app.network() {
                Some(Network::Devnet) => Duration::from_secs(5),
                _ => Duration::from_secs(2),
            };
            if app.session.is_some() && app.input.is_none() && last_refresh.elapsed() >= every {
                app.refresh();
                last_refresh = Instant::now();
            }
            continue;
        }
        match event::read()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => on_key(terminal, app, key.code)?,
            Event::Mouse(m) => {
                let pos = Position::new(m.column, m.row);
                match m.kind {
                    MouseEventKind::Down(MouseButton::Left) => on_click(terminal, app, pos)?,
                    MouseEventKind::ScrollDown if app.hit_table.contains(pos) => app.move_table(true),
                    MouseEventKind::ScrollUp if app.hit_table.contains(pos) => app.move_table(false),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn on_key(terminal: &mut DefaultTerminal, app: &mut App, code: KeyCode) -> Result<()> {
    if app.busy.is_some() {
        return Ok(());
    }

    // Start screen.
    if app.session.is_none() {
        match code {
            KeyCode::Char('q') | KeyCode::Esc => app.quit = true,
            KeyCode::Up | KeyCode::Down | KeyCode::Char('k') | KeyCode::Char('j') | KeyCode::Tab => {
                app.choice = 1 - app.choice
            }
            KeyCode::Enter => launch(terminal, app)?,
            _ => {}
        }
        return Ok(());
    }

    // Amount box open: edit the number.
    if let Some((action, text)) = &mut app.input {
        match code {
            KeyCode::Char(c) if c.is_ascii_digit() && text.len() < 15 => text.push(c),
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Esc => app.input = None,
            KeyCode::Enter => {
                let action = *action;
                let amount = text.parse::<u64>().unwrap_or(0);
                app.input = None;
                send(terminal, app, action, amount)?;
            }
            _ => {}
        }
        return Ok(());
    }

    match code {
        KeyCode::Char('q') | KeyCode::Esc => app.quit = true,
        KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right => {
            app.focus = if app.focus == Focus::Actions { Focus::Transactions } else { Focus::Actions }
        }
        KeyCode::Up | KeyCode::Char('k') => match app.focus {
            Focus::Actions => app.move_menu(false),
            Focus::Transactions => app.move_table(false),
        },
        KeyCode::Down | KeyCode::Char('j') => match app.focus {
            Focus::Actions => app.move_menu(true),
            Focus::Transactions => app.move_table(true),
        },
        KeyCode::Char('r') => app.refresh(),
        KeyCode::Char('o') => open_selected(app),
        KeyCode::Enter => match app.focus {
            Focus::Actions => start_action(terminal, app)?,
            Focus::Transactions => open_selected(app),
        },
        _ => {}
    }
    Ok(())
}

fn on_click(terminal: &mut DefaultTerminal, app: &mut App, pos: Position) -> Result<()> {
    if app.busy.is_some() || app.input.is_some() {
        return Ok(());
    }
    if app.session.is_none() {
        if !app.steps.is_empty() {
            return Ok(());
        }
        if let Some(i) = app.hit_choices.iter().position(|r| r.contains(pos)) {
            app.choice = i;
            launch(terminal, app)?;
        }
        return Ok(());
    }
    // Actions: clicking an action runs it.
    if app.hit_menu.contains(pos) {
        app.focus = Focus::Actions;
        if let Some(i) = row_at(app.hit_menu, app.menu.offset(), pos, &menu_heights(app)) {
            if matches!(app.menu_rows()[i], Row::Item(..)) {
                app.menu.select(Some(i));
                start_action(terminal, app)?;
            }
        }
        return Ok(());
    }
    // Transactions: clicking a row opens it in the explorer (row 0 is the header).
    if app.hit_table.contains(pos) {
        app.focus = Focus::Transactions;
        let line = (pos.y - app.hit_table.y) as usize;
        if line >= 1 {
            let i = app.table.offset() + line - 1;
            if i < app.txs.len() {
                app.table.select(Some(i));
                open_selected(app);
            }
        }
    }
    Ok(())
}

/// Heights of the menu rows as drawn (headings after the first have a blank line).
fn menu_heights(app: &App) -> Vec<u16> {
    app.menu_rows()
        .iter()
        .enumerate()
        .map(|(i, r)| match r {
            Row::Header(_) if i > 0 => 2,
            _ => 1,
        })
        .collect()
}

/// Which list row is at `pos`, given the first visible row and each row's height.
fn row_at(area: Rect, offset: usize, pos: Position, heights: &[u16]) -> Option<usize> {
    let mut y = area.y;
    for (i, h) in heights.iter().enumerate().skip(offset) {
        if pos.y >= y && pos.y < y + h {
            // On a heading's blank spacer line, nothing.
            return (*h == 1 || pos.y == y + h - 1).then_some(i);
        }
        y += h;
    }
    None
}

fn open_selected(app: &mut App) {
    match app.selected_link() {
        Some(link) => {
            chain::open_in_browser(&link);
            app.notice = Some("Opened in your browser".into());
        }
        None => app.notice = Some("This transaction has no signature to open".into()),
    }
}

fn start_action(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    let Some(action) = app.selected_action() else { return Ok(()) };
    match action.amount_prompt() {
        Some((_, default)) => app.input = Some((action, default.to_string())),
        None => send(terminal, app, action, 0)?,
    }
    Ok(())
}

/// Shows a "sending" box while the (blocking) transaction runs.
fn send(terminal: &mut DefaultTerminal, app: &mut App, action: Action, amount: u64) -> Result<()> {
    app.busy = Some(format!("{} …", action.instruction()));
    terminal.draw(|f| ui::draw(f, app))?;
    app.run(action, amount);
    app.busy = None;
    // Drop key presses made while waiting, so they don't fire actions afterwards.
    while event::poll(std::time::Duration::ZERO)? {
        let _ = event::read()?;
    }
    Ok(())
}

/// Prepares the chosen network step by step, showing progress on the start card.
fn launch(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    let network = if app.choice == 0 { Network::Local } else { Network::Devnet };
    let names: &[&str] = match network {
        Network::Local => &["Start Surfpool on 127.0.0.1:8899", "Load the MintGuard program", "Fund the issuer"],
        Network::Devnet => &[
            "Read the Solana CLI wallet (~/.config/solana/id.json)",
            "Find the MintGuard program on devnet",
            "Check the wallet has at least 0.05 SOL",
        ],
    };
    app.start_error = None;
    app.steps = names.iter().map(|n| (n.to_string(), StepState::Waiting)).collect();

    let mut step = |app: &mut App, i: usize, state: StepState| -> Result<()> {
        app.steps[i].1 = state;
        terminal.draw(|f| ui::draw(f, app))?;
        Ok(())
    };

    let result = (|| -> Result<Session> {
        match network {
            Network::Local => {
                step(app, 0, StepState::Running)?;
                let net = LocalNet::start()?;
                if !net.started_by_app() {
                    app.steps[0].0 = "Use the Surfpool already running on 127.0.0.1:8899".into();
                }
                step(app, 0, StepState::Done)?;
                let chain = Chain::connect(network);
                let roles = Roles::load(network)?;
                step(app, 1, StepState::Running)?;
                chain.load_program()?;
                step(app, 1, StepState::Done)?;
                step(app, 2, StepState::Running)?;
                chain.fund_issuer(&roles)?;
                step(app, 2, StepState::Done)?;
                Ok(Session { chain, roles, token: None, status: Default::default(), _localnet: Some(net) })
            }
            Network::Devnet => {
                step(app, 0, StepState::Running)?;
                let roles = Roles::load(network)?;
                step(app, 0, StepState::Done)?;
                let chain = Chain::connect(network);
                step(app, 1, StepState::Running)?;
                chain.check_program()?;
                step(app, 1, StepState::Done)?;
                step(app, 2, StepState::Running)?;
                let lamports = chain.balance(&roles.issuer.pubkey())?;
                if lamports < DEVNET_MIN_LAMPORTS {
                    bail!(
                        "{} has {:.4} SOL on devnet; it needs at least 0.05. Fund it with `solana airdrop 1 -u devnet` or faucet.solana.com, then try again.",
                        roles.issuer.pubkey(),
                        lamports as f64 / LAMPORTS_PER_SOL as f64
                    );
                }
                step(app, 2, StepState::Done)?;
                Ok(Session { chain, roles, token: None, status: Default::default(), _localnet: None })
            }
        }
    })();

    match result {
        Ok(session) => app.enter_main(session),
        Err(e) => {
            if let Some(s) = app.steps.iter_mut().find(|s| s.1 == StepState::Running) {
                s.1 = StepState::Failed;
            }
            terminal.draw(|f| ui::draw(f, app))?;
            std::thread::sleep(std::time::Duration::from_millis(900));
            app.steps.clear();
            app.start_error = Some(format!("{e:#}"));
        }
    }
    Ok(())
}

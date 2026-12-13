//! Drawing. Three screens: start (pick local or devnet), preparing (step list) and the
//! main dashboard (actions · status · transactions).

use {
    crate::{
        app::{fmt_int, App, Focus, Row, StepState},
        chain::{short, Gate, Network, LAMPORTS_PER_SOL, UNIT},
    },
    ratatui::{
        layout::{Constraint, Flex, Layout, Margin, Rect},
        style::{Color, Modifier, Style, Stylize},
        text::{Line, Span},
        widgets::{
            Block, BorderType, Cell, Clear, LineGauge, List, ListItem, Padding, Paragraph, Row as TRow, Table,
        },
        Frame,
    },
    solana_signer::Signer,
};

const ACCENT: Color = Color::Cyan;
const MUTED: Color = Color::DarkGray;
const OK: Color = Color::Green;
const BAD: Color = Color::Red;
const WARN: Color = Color::Yellow;

pub fn draw(f: &mut Frame, app: &mut App) {
    if app.session.is_none() {
        draw_start(f, app);
    } else {
        draw_main(f, app);
    }
    if let Some((action, text)) = &app.input {
        let (prompt, _) = action.amount_prompt().unwrap_or(("Amount", 0));
        draw_input(f, action.label(), prompt, text);
    }
    if let Some(msg) = &app.busy {
        draw_busy(f, msg);
    }
}

fn panel(title: &str, focused: bool) -> Block<'_> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(if focused { ACCENT } else { MUTED }))
        .title(Span::styled(format!(" {title} "), Style::new().fg(if focused { ACCENT } else { Color::Gray })))
        .padding(Padding::horizontal(1))
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let [h] = Layout::horizontal([Constraint::Length(width.min(area.width))]).flex(Flex::Center).areas(area);
    let [v] = Layout::vertical([Constraint::Length(height.min(area.height))]).flex(Flex::Center).areas(h);
    v
}

fn brand() -> Span<'static> {
    Span::styled("◆ MintGuard", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD))
}

// ───────────────────────── start / preparing ─────────────────────────

fn draw_start(f: &mut Frame, app: &mut App) {
    let preparing = !app.steps.is_empty();
    let height = if preparing { 9 + app.steps.len() as u16 } else { 15 };
    let card = centered(f.area(), 62, height);
    f.render_widget(Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(MUTED)), card);
    let inner = card.inner(Margin::new(3, 1));

    let mut y = inner.y;
    let line = |f: &mut Frame, l: Line, y: &mut u16| {
        f.render_widget(Paragraph::new(l), Rect { y: *y, height: 1, ..inner });
        *y += 1;
    };
    line(f, Line::from(brand()), &mut y);
    line(f, Line::from(Span::styled("reserve-checked minting on Solana", Style::new().fg(MUTED))), &mut y);
    y += 1;

    if preparing {
        for (text, state) in &app.steps {
            let (mark, color) = match state {
                StepState::Waiting => ("·", MUTED),
                StepState::Running => ("◌", WARN),
                StepState::Done => ("✓", OK),
                StepState::Failed => ("✗", BAD),
            };
            let style = if *state == StepState::Waiting { Style::new().fg(MUTED) } else { Style::new() };
            line(f, Line::from(vec![Span::styled(format!("{mark}  "), Style::new().fg(color)), Span::styled(text.clone(), style)]), &mut y);
        }
        return;
    }

    let options = [
        ("Local test", "Surfpool on this machine · instant · time travel"),
        ("Devnet test", "the deployed program · your Solana CLI wallet pays"),
    ];
    for (i, (name, desc)) in options.iter().enumerate() {
        let selected = app.choice == i;
        let area = Rect { y, height: 2, ..inner };
        app.hit_choices[i] = area;
        let marker = if selected { Span::styled("▸ ", Style::new().fg(ACCENT)) } else { Span::raw("  ") };
        let name_style = if selected { Style::new().fg(ACCENT).bold() } else { Style::new() };
        f.render_widget(
            Paragraph::new(vec![
                Line::from(vec![marker, Span::styled(*name, name_style)]),
                Line::from(Span::styled(format!("  {desc}"), Style::new().fg(MUTED))),
            ]),
            area,
        );
        y += 3;
    }
    if let Some(err) = &app.start_error {
        let area = Rect { y, height: 3, ..inner };
        f.render_widget(Paragraph::new(err.clone()).fg(BAD).wrap(ratatui::widgets::Wrap { trim: true }), area);
    }
    let hint = Rect { y: inner.bottom().saturating_sub(1), height: 1, ..inner };
    f.render_widget(Paragraph::new("↑↓ choose · enter or click to start · q quit").fg(MUTED), hint);
}

// ───────────────────────── main dashboard ─────────────────────────

fn draw_main(f: &mut Frame, app: &mut App) {
    let [header, body, txs, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(14),
        Constraint::Length(11),
        Constraint::Length(1),
    ])
    .spacing(0)
    .areas(f.area().inner(Margin::new(1, 0)));
    let [menu, status] = Layout::horizontal([Constraint::Length(38), Constraint::Min(40)]).spacing(1).areas(body);

    draw_header(f, app, header);
    draw_menu(f, app, menu);
    draw_status(f, app, status);
    draw_txs(f, app, txs);

    let hint = if app.input.is_some() {
        "type a number · enter confirm · esc cancel".to_string()
    } else if let Some(n) = &app.notice {
        n.clone()
    } else {
        "tab switch panel · ↑↓ move · enter run / open · click works too · r refresh · q quit".to_string()
    };
    let color = if app.notice.is_some() && app.input.is_none() { WARN } else { MUTED };
    f.render_widget(Paragraph::new(format!(" {hint}")).fg(color), footer);
}

fn draw_header(f: &mut Frame, app: &App, area: Rect) {
    let s = app.session.as_ref().expect("session");
    let net = s.chain.network;
    let net_style = Style::new().fg(if net == Network::Devnet { WARN } else { OK });
    let dot = Span::styled("  ·  ", Style::new().fg(MUTED));
    let token = s.token.map(|t| short(&t.mint)).unwrap_or_else(|| "—".into());
    let line = Line::from(vec![
        Span::raw(" "),
        brand(),
        Span::raw("   "),
        Span::styled(format!("● {}", net.name()), net_style),
        dot.clone(),
        Span::styled("program ", Style::new().fg(MUTED)),
        Span::raw(short(&mintguard::id())),
        dot.clone(),
        Span::styled("token ", Style::new().fg(MUTED)),
        Span::raw(token),
        dot,
        Span::styled("issuer ", Style::new().fg(MUTED)),
        Span::raw(format!(
            "{} · {:.3} SOL",
            short(&s.roles.issuer.pubkey()),
            s.status.issuer_lamports as f64 / LAMPORTS_PER_SOL as f64
        )),
    ]);
    f.render_widget(Paragraph::new(line), area);
}

fn draw_menu(f: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Focus::Actions;
    let rows = app.menu_rows();
    let items: Vec<ListItem> = rows
        .iter()
        .enumerate()
        .map(|(i, row)| match row {
            Row::Header(h) => {
                let mut lines = vec![];
                if i > 0 {
                    lines.push(Line::raw(""));
                }
                lines.push(Line::from(Span::styled(*h, Style::new().fg(MUTED).add_modifier(Modifier::BOLD))));
                ListItem::new(lines)
            }
            Row::Item(_, label) => ListItem::new(Line::raw(format!("  {label}"))),
        })
        .collect();
    let block = panel("actions", focused);
    app.hit_menu = block.inner(area);
    let list = List::new(items).block(block).highlight_style(if focused {
        Style::new().fg(Color::Black).bg(ACCENT)
    } else {
        Style::new().fg(ACCENT)
    });
    f.render_stateful_widget(list, area, &mut app.menu);
}

fn draw_status(f: &mut Frame, app: &App, area: Rect) {
    let s = app.session.as_ref().expect("session");
    let st = &s.status;
    let token = s.token.as_ref();
    let now = st.now_estimate();
    let block = panel("status", false);
    let inner = block.inner(area);
    f.render_widget(block, area);

    // Verdict: can the minter mint right now?
    let (title, sub, color) = match st.gate(token, now) {
        Gate::NoToken => ("NO TOKEN YET", "Issuer → Create stablecoin".to_string(), MUTED),
        Gate::NotRegistered => ("NOT REGISTERED", "Issuer → Register with MintGuard".to_string(), WARN),
        Gate::NoAttestation => ("MINTING BLOCKED", "no reserve attestation yet".to_string(), BAD),
        Gate::Stale { age, window } => {
            ("MINTING BLOCKED", format!("attestation expired {} ago · window {}", dur(age - window), dur(window)), BAD)
        }
        Gate::ReservesBelowSupply => ("MINTING BLOCKED", "supply has reached the attested reserves".to_string(), BAD),
        Gate::Open { headroom } => {
            let left = st.freshness(now).map(|(left, _)| format!(" · closes in {}", clock(left))).unwrap_or_default();
            ("MINTING OPEN", format!("{} tokens of headroom{left}", tokens(headroom)), OK)
        }
    };
    let verdict_lines = vec![
            Line::from(Span::styled(format!("● {title}"), Style::new().fg(color).add_modifier(Modifier::BOLD))),
            Line::from(Span::styled(format!("  {sub}"), Style::new().fg(MUTED))),
    ];

    let row = |k: &'static str, v: String| -> Line {
        Line::from(vec![Span::styled(format!("{k:<12}"), Style::new().fg(MUTED)), Span::raw(v)])
    };
    let mut lines = vec![];
    if let Some(t) = token {
        let authority = match st.mint_authority {
            Some(k) => s.roles.label(&k, Some(t.config)),
            None => "none".into(),
        };
        lines.push(row("supply", tokens(st.supply)));
        match &st.reserve {
            Some(r) if r.timestamp != 0 => {
                lines.push(row("reserves", format!("{}   attested {} ago", tokens(r.amount), dur(now - r.timestamp))))
            }
            _ => lines.push(row("reserves", "—".into())),
        }
        lines.push(row("authority", authority));
        if let Some(c) = &st.config {
            let att: Vec<String> = c.attestors.iter().map(|a| s.roles.label(a, None)).collect();
            lines.push(row("minter", s.roles.label(&c.minter, None)));
            lines.push(row("attestors", format!("{}   (2 of 3)", att.join(" · "))));
            lines.push(row("window", dur(c.staleness_window)));
        }
        lines.push(row("recipient", tokens(st.recipient_balance)));
    }
    // verdict · gap · facts · gap · freshness bar · backing bar, top-aligned.
    let [verdict, _, facts, _, fresh_bar, bar, _] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Length(lines.len() as u16),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(inner);
    f.render_widget(Paragraph::new(verdict_lines), verdict);
    f.render_widget(Paragraph::new(lines), facts);

    // Freshness: time left before the attestation goes stale, draining live.
    if let Some((left, window)) = st.freshness(now) {
        let ratio = (left as f64 / window as f64).clamp(0.0, 1.0);
        let (label, color) = if left > 0 {
            let color = if ratio > 0.5 { OK } else if ratio > 0.2 { WARN } else { BAD };
            (format!("fresh    {} left ", clock(left)), color)
        } else {
            (format!("stale    {} ago ", dur(-left)), BAD)
        };
        f.render_widget(
            LineGauge::default()
                .ratio(ratio)
                .label(Span::styled(format!("{label:<24}"), Style::new().fg(color)))
                .filled_style(Style::new().fg(color))
                .unfilled_style(Style::new().fg(MUTED)),
            fresh_bar,
        );
    }

    // Backing: supply as a share of reserves.
    let reserves = st.reserve.as_ref().filter(|r| r.timestamp != 0).map(|r| r.amount).unwrap_or(0);
    if token.is_some() && reserves > 0 {
        let ratio = st.supply as f64 / reserves as f64;
        let color = if ratio > 1.0 { BAD } else if ratio >= 0.9 { WARN } else { OK };
        f.render_widget(
            LineGauge::default()
                .ratio(ratio.min(1.0))
                .label(Span::styled(format!("{:<24}", format!("backing  {:.0}% used ", ratio * 100.0)), Style::new().fg(color)))
                .filled_style(Style::new().fg(color))
                .unfilled_style(Style::new().fg(MUTED)),
            bar,
        );
    }
}

fn draw_txs(f: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Focus::Transactions;
    let block = panel("transactions", focused);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [table_area, detail] = Layout::vertical([Constraint::Min(2), Constraint::Length(1)]).areas(inner);
    app.hit_table = table_area;

    if app.txs.is_empty() {
        f.render_widget(Paragraph::new("Nothing sent yet. Run an action on the left.").fg(MUTED), table_area);
        return;
    }

    let rows: Vec<TRow> = app
        .txs
        .iter()
        .map(|t| {
            let (mark, color) = if t.ok { ("✓", OK) } else { ("✗", BAD) };
            TRow::new(vec![
                Cell::from(Span::styled(format!("{:02}", t.n), Style::new().fg(MUTED))),
                Cell::from(Span::styled(mark, Style::new().fg(color))),
                Cell::from(t.actor),
                Cell::from(Span::styled(t.instruction, Style::new().fg(ACCENT))),
                Cell::from(t.arg.clone()),
                Cell::from(Span::styled(t.result.clone(), Style::new().fg(color))),
                Cell::from(Span::styled(t.signature.as_ref().map(short).unwrap_or_default(), Style::new().fg(MUTED))),
            ])
        })
        .collect();
    let header = TRow::new(["#", "", "signer", "instruction", "amount", "result", "signature"])
        .style(Style::new().fg(MUTED).add_modifier(Modifier::BOLD));
    let widths = [
        Constraint::Length(3),
        Constraint::Length(1),
        Constraint::Length(13),
        Constraint::Length(21),
        Constraint::Length(10),
        Constraint::Min(18),
        Constraint::Length(10),
    ];
    let table = Table::new(rows, widths).header(header).column_spacing(2).row_highlight_style(if focused {
        Style::new().bg(Color::Indexed(236)).add_modifier(Modifier::BOLD)
    } else {
        Style::new()
    });
    f.render_stateful_widget(table, table_area, &mut app.table);

    let selected = app.table.selected().and_then(|i| app.txs.get(i));
    let text = match (selected, app.selected_link()) {
        (Some(t), Some(_)) if focused => Line::from(vec![
            Span::styled(format!("↗ #{:02}  ", t.n), Style::new().fg(ACCENT)),
            Span::raw(t.signature.clone().unwrap_or_default()),
            Span::styled("   enter or click to open in Solana Explorer", Style::new().fg(MUTED)),
        ]),
        (_, Some(_)) => Line::from(Span::styled("tab to browse · click a row to open it in Solana Explorer", Style::new().fg(MUTED))),
        (_, None) => Line::from(Span::styled("no signature (not sent)", Style::new().fg(MUTED))),
    };
    f.render_widget(Paragraph::new(text), detail);
}

// ───────────────────────── overlays ─────────────────────────

fn draw_input(f: &mut Frame, title: &str, prompt: &str, text: &str) {
    let area = centered(f.area(), 46, 6);
    f.render_widget(Clear, area);
    let block = panel(title, true).padding(Padding::new(1, 1, 1, 0));
    f.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(prompt, Style::new().fg(MUTED))),
            Line::from(vec![Span::raw(text.to_string()), Span::styled("▏", Style::new().fg(ACCENT))]),
        ])
        .block(block),
        area,
    );
}

fn draw_busy(f: &mut Frame, msg: &str) {
    let area = centered(f.area(), 44, 3);
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new(Span::styled(msg.to_string(), Style::new().fg(WARN))).block(panel("sending", false)), area);
}

// ───────────────────────── formatting ─────────────────────────

/// Base units → whole tokens (decimals shown only if present).
fn tokens(base: u64) -> String {
    let frac = base % UNIT;
    let whole = fmt_int(base / UNIT);
    if frac == 0 { whole } else { format!("{whole}.{frac:06}") }
}

/// A ticking countdown: 1h 02m 09s / 4m 05s / 37s.
fn clock(secs: i64) -> String {
    let s = secs.max(0);
    if s >= 3600 {
        format!("{}h {:02}m {:02}s", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        dur(s)
    }
}

fn dur(secs: i64) -> String {
    let s = secs.max(0);
    if s >= 3600 {
        format!("{}h {:02}m", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

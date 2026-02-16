use std::{
    cmp::Ordering,
    collections::VecDeque,
    io,
    time::{Duration, Instant},
};

use clap::{Parser, ValueEnum};
use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers,
    },
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Axis, Block, Borders, Cell, Chart, Dataset, GraphType, Paragraph, Row, Table},
    Terminal,
};
use ratatui::symbols::Marker;
use sysinfo::{System, Users};

#[derive(Parser, Debug)]
#[command(name = "ttop", version, about = "A refined top-style process viewer")]
struct Args {
    #[arg(short, long, value_enum, default_value_t = SortByArg::Cpu)]
    sort: SortByArg,

    #[arg(short, long, default_value_t = 30)]
    limit: usize,

    #[arg(short, long, default_value_t = 1000)]
    interval_ms: u64,

    #[arg(short, long, default_value = "")]
    filter: String,

    #[arg(long, default_value_t = false)]
    reverse: bool,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum SortByArg {
    Cpu,
    Mem,
    Pid,
    Name,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum SortBy {
    Cpu,
    Mem,
    Pid,
    Name,
}

struct App {
    sort_by: SortBy,
    reverse: bool,
    limit: usize,
    filter: String,
    filter_mode: bool,
    filter_input: String,
    show_help: bool,
    cpu_history: VecDeque<f32>,
    interval_ms: u64,
}

struct ProcRow {
    pid: u32,
    name: String,
    cpu: f32,
    mem_kb: u64,
    mem_pct: f32,
    user: String,
    status: String,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let mut terminal = setup_terminal()?;

    let app = App {
        sort_by: map_sort(args.sort),
        reverse: args.reverse,
        limit: args.limit,
        filter: args.filter,
        filter_mode: false,
        filter_input: String::new(),
        show_help: false,
        cpu_history: VecDeque::with_capacity(CPU_HISTORY_LEN),
        interval_ms: args.interval_ms,
    };

    let res = run_app(&mut terminal, app, Duration::from_millis(args.interval_ms));
    restore_terminal(&mut terminal)?;

    if let Err(err) = res {
        eprintln!("ttop error: {err}");
    }

    Ok(())
}

fn setup_terminal() -> io::Result<Terminal<CrosstermBackend<io::Stdout>>> {
    terminal::enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    Terminal::new(backend)
}

fn restore_terminal(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
    terminal::disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen, DisableMouseCapture)?;
    terminal.show_cursor()?;
    Ok(())
}

fn map_sort(arg: SortByArg) -> SortBy {
    match arg {
        SortByArg::Cpu => SortBy::Cpu,
        SortByArg::Mem => SortBy::Mem,
        SortByArg::Pid => SortBy::Pid,
        SortByArg::Name => SortBy::Name,
    }
}

fn run_app(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    mut app: App,
    tick_rate: Duration,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut sys = System::new_all();
    let mut users = Users::new_with_refreshed_list();
    sys.refresh_all();
    push_cpu_sample(&mut app.cpu_history, sys.global_cpu_info().cpu_usage());

    let mut last_tick = Instant::now();

    terminal.draw(|f| draw_ui(f, &app, &sys, &users))?;

    loop {
        let timeout = tick_rate.saturating_sub(last_tick.elapsed());
        if event::poll(timeout)? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press {
                    if handle_key_event(&mut app, key) {
                        break;
                    }
                }
            }
        }

        if last_tick.elapsed() >= tick_rate {
            sys.refresh_processes();
            sys.refresh_cpu();
            sys.refresh_memory();
            users.refresh_list();
            push_cpu_sample(&mut app.cpu_history, sys.global_cpu_info().cpu_usage());

            terminal.draw(|f| draw_ui(f, &app, &sys, &users))?;
            last_tick = Instant::now();
        }
    }

    Ok(())
}

fn handle_key_event(app: &mut App, key: KeyEvent) -> bool {
    if app.filter_mode {
        match key.code {
            KeyCode::Esc => {
                app.filter_mode = false;
                app.filter_input.clear();
            }
            KeyCode::Enter => {
                app.filter = app.filter_input.trim().to_string();
                app.filter_input.clear();
                app.filter_mode = false;
            }
            KeyCode::Backspace => {
                app.filter_input.pop();
            }
            KeyCode::Char(c) => {
                if !key.modifiers.contains(KeyModifiers::CONTROL) {
                    app.filter_input.push(c);
                }
            }
            _ => {}
        }
        return false;
    }

    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        return true;
    }

    match key.code {
        KeyCode::Char('q') => return true,
        KeyCode::Char('?') => app.show_help = !app.show_help,
        KeyCode::Char('c') => app.sort_by = SortBy::Cpu,
        KeyCode::Char('m') => app.sort_by = SortBy::Mem,
        KeyCode::Char('p') => app.sort_by = SortBy::Pid,
        KeyCode::Char('n') => app.sort_by = SortBy::Name,
        KeyCode::Char('r') => app.reverse = !app.reverse,
        KeyCode::Char('/') => {
            app.filter_mode = true;
            app.filter_input.clear();
        }
        _ => {}
    }

    false
}

fn draw_ui(f: &mut ratatui::Frame, app: &App, sys: &System, users: &Users) {
    let size = f.size();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Length(7),
            Constraint::Min(5),
            Constraint::Length(2),
        ])
        .split(size);

    let header = header_line(app, sys);
    f.render_widget(header, chunks[0]);

    render_cpu_chart(f, app, chunks[1]);

    let table = process_table(app, sys, users);
    f.render_widget(table, chunks[2]);

    let footer = footer_line(app);
    f.render_widget(footer, chunks[3]);
}

fn header_line(app: &App, sys: &System) -> Paragraph<'static> {
    let total_mem = sys.total_memory().max(1) as f32;
    let used_mem = sys.used_memory() as f32;
    let mem_pct = (used_mem / total_mem) * 100.0;
    let cpu_pct = sys.global_cpu_info().cpu_usage();

    let filter_label = if app.filter.is_empty() {
        "(none)".to_string()
    } else {
        app.filter.clone()
    };

    let desc = is_desc(app.sort_by, app.reverse);
    let sort_label = format!("{:?} {}", app.sort_by, if desc { "desc" } else { "asc" });

    let line = Line::from(vec![
        Span::styled("ttop", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::raw("  "),
        Span::styled(
            format!("CPU {:>5.1}%", cpu_pct),
            Style::default().fg(percent_color(cpu_pct)),
        ),
        Span::raw("  "),
        Span::styled(
            format!("MEM {:>5.1}%", mem_pct),
            Style::default().fg(percent_color(mem_pct)),
        ),
        Span::raw("  "),
        Span::raw(format!("Sort: {sort_label}")),
        Span::raw("  "),
        Span::raw(format!("Filter: {filter_label}")),
    ]);

    Paragraph::new(line).block(Block::default().borders(Borders::BOTTOM))
}

fn footer_line(app: &App) -> Paragraph<'static> {
    let help = if app.show_help {
        "q quit | c cpu | m mem | p pid | n name | r reverse | / filter | ? help"
    } else {
        "? help | / filter"
    };

    let filter_hint = if app.filter_mode {
        format!("Filter: {}", app.filter_input)
    } else {
        help.to_string()
    };

    Paragraph::new(filter_hint)
        .block(Block::default().borders(Borders::TOP))
        .style(Style::default().fg(Color::DarkGray))
}

const CPU_HISTORY_LEN: usize = 60;

fn push_cpu_sample(history: &mut VecDeque<f32>, value: f32) {
    if history.len() == CPU_HISTORY_LEN {
        history.pop_front();
    }
    history.push_back(value);
}

fn render_cpu_chart(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let interval_s = app.interval_ms as f64 / 1000.0;
    let data: Vec<(f64, f64)> = app
        .cpu_history
        .iter()
        .enumerate()
        .map(|(idx, value)| {
            (
                idx as f64 * interval_s,
                (*value as f64).clamp(0.0, 100.0),
            )
        })
        .collect();

    let max_x = ((data.len().saturating_sub(1)).max(1) as f64) * interval_s;
    let mid_x = max_x / 2.0;

    let dataset = Dataset::default()
        .name("CPU")
        .marker(Marker::Braille)
        .graph_type(GraphType::Line)
        .style(Style::default().fg(Color::Cyan))
        .data(&data);

    let chart = Chart::new(vec![dataset])
        .block(Block::default().title("CPU History").borders(Borders::ALL))
        .x_axis(
            Axis::default()
                .bounds([0.0, max_x])
                .labels(vec![
                    Span::from("0s"),
                    Span::from(format!("{mid_x:.0}s")),
                    Span::from(format!("{max_x:.0}s")),
                ]),
        )
        .y_axis(
            Axis::default()
                .bounds([0.0, 100.0])
                .labels(vec![Span::from("0"), Span::from("50"), Span::from("100")]),
        );

    f.render_widget(chart, area);
}

fn process_table(app: &App, sys: &System, users: &Users) -> Table<'static> {
    let rows = build_rows(app, sys, users);

    let header = Row::new(vec![
        Cell::from("PID"),
        Cell::from("CPU"),
        Cell::from("MEM"),
        Cell::from("RSS"),
        Cell::from("USER"),
        Cell::from("STAT"),
        Cell::from("NAME"),
    ])
    .style(Style::default().add_modifier(Modifier::BOLD));

    let widths = [
        Constraint::Length(7),
        Constraint::Length(12),
        Constraint::Length(12),
        Constraint::Length(9),
        Constraint::Length(10),
        Constraint::Length(6),
        Constraint::Min(10),
    ];

    Table::new(rows, widths)
        .header(header)
        .block(Block::default().borders(Borders::NONE))
        .column_spacing(1)
}

fn build_rows(app: &App, sys: &System, users: &Users) -> Vec<Row<'static>> {
    let filter = app.filter.to_lowercase();
    let total_mem = sys.total_memory().max(1) as f32;

    let mut rows: Vec<ProcRow> = Vec::new();

    for (pid, process) in sys.processes() {
        let pid_u32 = pid.as_u32();
        let name = process.name().to_string();
        let cpu = process.cpu_usage();
        let mem_kb = process.memory();
        let mem_pct = (mem_kb as f32 / total_mem) * 100.0;

        let user = process
            .user_id()
            .and_then(|id| users.get_user_by_id(id))
            .map(|u| u.name().to_string())
            .unwrap_or_else(|| "-".to_string());

        let status = format!("{:?}", process.status());

        if !filter.is_empty() {
            let hay = format!("{} {} {}", name.to_lowercase(), user.to_lowercase(), pid_u32);
            if !hay.contains(&filter) {
                continue;
            }
        }

        rows.push(ProcRow {
            pid: pid_u32,
            name,
            cpu,
            mem_kb,
            mem_pct,
            user,
            status,
        });
    }

    sort_rows(&mut rows, app.sort_by, app.reverse);

    rows.into_iter()
        .take(app.limit)
        .map(|row| {
            let cpu_cell = percent_cell(row.cpu, 6);
            let mem_cell = percent_cell(row.mem_pct, 6);

            Row::new(vec![
                Cell::from(row.pid.to_string()),
                cpu_cell,
                mem_cell,
                Cell::from(format_bytes_kib(row.mem_kb)),
                Cell::from(row.user),
                Cell::from(row.status),
                Cell::from(row.name),
            ])
        })
        .collect()
}

fn sort_rows(rows: &mut [ProcRow], sort_by: SortBy, reverse: bool) {
    rows.sort_by(|a, b| match sort_by {
        SortBy::Cpu => a
            .cpu
            .partial_cmp(&b.cpu)
            .unwrap_or(Ordering::Equal),
        SortBy::Mem => a.mem_kb.cmp(&b.mem_kb),
        SortBy::Pid => a.pid.cmp(&b.pid),
        SortBy::Name => a.name.cmp(&b.name),
    });

    if is_desc(sort_by, reverse) {
        rows.reverse();
    }
}

fn is_desc(sort_by: SortBy, reverse: bool) -> bool {
    let default_desc = matches!(sort_by, SortBy::Cpu | SortBy::Mem | SortBy::Pid);
    if reverse {
        !default_desc
    } else {
        default_desc
    }
}

fn percent_cell(percent: f32, width: usize) -> Cell<'static> {
    let percent = percent.clamp(0.0, 100.0);
    let filled = ((percent / 100.0) * width as f32).round() as usize;
    let filled = filled.min(width);
    let empty = width.saturating_sub(filled);

    let color = percent_color(percent);
    let mut spans = Vec::new();
    spans.push(Span::raw(format!("{:>3.0}% ", percent)));
    spans.push(Span::styled("#".repeat(filled), Style::default().fg(color)));
    spans.push(Span::styled(".".repeat(empty), Style::default().fg(Color::DarkGray)));

    Cell::from(Line::from(spans))
}

fn percent_color(percent: f32) -> Color {
    if percent >= 75.0 {
        Color::Red
    } else if percent >= 40.0 {
        Color::Yellow
    } else {
        Color::Green
    }
}

fn format_bytes_kib(kib: u64) -> String {
    let kib_f = kib as f64;
    let mib = kib_f / 1024.0;
    let gib = mib / 1024.0;

    if gib >= 1.0 {
        format!("{gib:>5.1}G")
    } else if mib >= 1.0 {
        format!("{mib:>5.1}M")
    } else {
        format!("{kib:>5}K")
    }
}

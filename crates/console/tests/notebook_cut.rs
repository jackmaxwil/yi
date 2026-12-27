//! A notebook that was cut is a target: the pointer lights the row that says so, and a press
//! on it shows every row.

use std::error::Error;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Direction;
use yi_console::app::{App, MouseKind};
use yi_console::client;
use yi_console::model::{Link, NbCell, PaneContent, SessionId, Zone};
use yi_tui::colors::{ColorTier, Theme};

type TestResult = Result<(), Box<dyn Error>>;

fn draw(app: &mut App, terminal: &mut Terminal<TestBackend>) -> TestResult {
    let theme = Theme::new(ColorTier::TrueColor, true);
    terminal.draw(|frame| {
        let mut view = yi_console::render::compute_view(app, frame.area(), &theme);
        yi_console::render::render(app, frame, &mut view, &theme);
    })?;
    app.dirty = false;
    Ok(())
}

fn row_text(terminal: &Terminal<TestBackend>, y: u16) -> String {
    let buffer = terminal.backend().buffer();
    (0..buffer.area.width)
        .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
        .collect()
}

fn cut_row(terminal: &Terminal<TestBackend>) -> Option<(u16, u16)> {
    let height = terminal.backend().buffer().area.height;
    (0..height).find_map(|y| {
        let row = row_text(terminal, y);
        let at = row.find("[…]")?;
        Some((y, u16::try_from(at).ok()?))
    })
}

fn mouse(app: &mut App, kind: MouseKind, x: u16, y: u16) {
    let (events, _received) = client::events();
    let socket = std::env::temp_dir().join("yi-notebook-cut-no-daemon.sock");
    let (outbound, _threads) = client::spawn(socket, events);
    app.handle_mouse(&outbound, kind, x, y);
    outbound.shutdown();
}

/// A notebook of one cell whose code is longer than the pane draws, so it cuts itself.
fn notebook() -> Result<App, Box<dyn Error>> {
    let mut app = App::new("/repo".to_owned(), Theme::new(ColorTier::TrueColor, true));
    app.state.link = Link::Connected;
    let session = SessionId("s-nb".to_owned());
    let pane = app
        .state
        .split_focused(Direction::Vertical)
        .ok_or("no split")?;
    let slot = app.state.panes.get_mut(&pane).ok_or("no pane")?;
    slot.content = PaneContent::Notebook {
        session: Some(session.clone()),
        full: false,
        drawn: None,
    };
    let code: Vec<String> = (0..40).map(|n| format!("print({n})")).collect();
    app.state.notebooks.insert(
        session,
        vec![NbCell {
            call_id: "c1".to_owned(),
            number: 1,
            code: code.join("\n"),
            ..NbCell::default()
        }],
    );
    app.state.zone = Zone::Panes;
    Ok(app)
}

#[test]
fn a_press_on_a_notebook_cut_row_shows_every_row() -> TestResult {
    let mut app = notebook()?;
    let mut terminal = Terminal::new(TestBackend::new(120, 40))?;
    draw(&mut app, &mut terminal)?;
    let (y, x) = cut_row(&terminal).ok_or("the notebook drew no cut row")?;
    mouse(&mut app, MouseKind::Down, x, y);
    mouse(&mut app, MouseKind::Up, x, y);
    draw(&mut app, &mut terminal)?;
    let rows: Vec<String> = (0..40).map(|y| row_text(&terminal, y)).collect();
    assert!(
        cut_row(&terminal).is_none(),
        "the press shows every row: {rows:#?}"
    );
    assert!(
        rows.iter().any(|row| row.contains("print(39)")),
        "the last line of the cell is on screen: {rows:#?}"
    );
    Ok(())
}

#[test]
fn a_hovered_notebook_cut_row_lights_under_the_pointer() -> TestResult {
    let mut app = notebook()?;
    let mut terminal = Terminal::new(TestBackend::new(120, 40))?;
    draw(&mut app, &mut terminal)?;
    let (y, x) = cut_row(&terminal).ok_or("the notebook drew no cut row")?;
    let ground = |terminal: &Terminal<TestBackend>| {
        (0..120)
            .filter_map(|x| terminal.backend().buffer().cell((x, y)).map(|cell| cell.bg))
            .collect::<Vec<_>>()
    };
    let plain = ground(&terminal);
    mouse(&mut app, MouseKind::Moved, x, y);
    assert_eq!(
        app.hovered().map(|rect| rect.y),
        Some(y),
        "the cut row is the thing under the pointer"
    );
    draw(&mut app, &mut terminal)?;
    let lit = ground(&terminal);
    assert!(
        lit != plain,
        "the row lights under the pointer: {plain:?} -> {lit:?}"
    );
    Ok(())
}

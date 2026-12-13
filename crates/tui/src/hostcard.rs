//! The Hosts card: every machine boxes can start on, one band each, its boxes under it.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;
use yi_types::place_state::{BoxState, Egress, HostState, PlaceState};

use crate::colors::Theme;
use crate::popup::clip;

const RAIL: &str = "│ ";
const MIB_PER_GIB: u64 = 1024;

fn age(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

fn memory(mib: u64) -> String {
    match mib % MIB_PER_GIB {
        0 => format!("{} GiB", mib / MIB_PER_GIB),
        _ => format!("{mib} MiB"),
    }
}

fn network(state: &BoxState) -> (String, &'static str) {
    match state.egress {
        Egress::Open => ("open".to_owned(), "warning"),
        Egress::None => ("none".to_owned(), "dim"),
        Egress::Allow => (format!("allow {}", state.allow.len()), "text"),
    }
}

fn address(state: &BoxState) -> String {
    let ports: Vec<String> = state
        .ports
        .iter()
        .map(|port| format!("127.0.0.1:{}→{}", port.host, port.guest))
        .collect();
    match (ports.is_empty(), state.lane) {
        (false, _) => ports.join(" "),
        (true, true) => "lane mounted".to_owned(),
        (true, false) => String::new(),
    }
}

fn pad(text: &str, width: usize) -> String {
    let text = clip(text, width);
    let fill = width.saturating_sub(text.width());
    format!("{text}{}", " ".repeat(fill))
}

fn dot(running: bool, theme: &Theme) -> Span<'static> {
    match running {
        true => Span::styled("●", Style::default().fg(theme.success)),
        false => Span::styled("○", theme.dim_style()),
    }
}

fn band(host: &HostState, default: bool, width: usize, theme: &Theme) -> Line<'static> {
    let name = Style::default().add_modifier(Modifier::BOLD);
    let mark = match host.reachable {
        true => Span::styled("●", Style::default().fg(theme.success)),
        false => Span::styled("✕", Style::default().fg(theme.error)),
    };
    let mut left = vec![
        mark,
        Span::raw(" "),
        Span::styled(host.name.clone(), name.fg(theme.text)),
    ];
    if default {
        left.push(Span::styled(
            "  ◆ new boxes start here",
            theme.accent_style(),
        ));
    }
    let place = match &host.ssh {
        None => "this machine".to_owned(),
        Some(dest) => format!("{dest} · over ssh"),
    };
    left.push(Span::styled(format!("  {place}"), theme.muted_style()));
    let right = match (&host.error, host.reachable) {
        (Some(why), false) => Span::styled(
            format!("unreachable · {}", clip(why, width / 2)),
            Style::default().fg(theme.error),
        ),
        _ => {
            let runtimes: Vec<String> = host
                .runtimes
                .iter()
                .map(|runtime| format!("{} {}", runtime.name, runtime.version))
                .collect();
            let count = host.boxes.len();
            let noun = if count == 1 { "box" } else { "boxes" };
            let runtimes = match runtimes.is_empty() {
                true => "no runtime found".to_owned(),
                false => runtimes.join(" · "),
            };
            Span::styled(format!("{runtimes} · {count} {noun}"), theme.muted_style())
        }
    };
    let used: usize = left.iter().map(|span| span.content.width()).sum();
    let gap = width.saturating_sub(used + right.content.width());
    left.push(Span::raw(" ".repeat(gap.max(1))));
    left.push(right);
    Line::from(left)
}

fn row(state: &BoxState, taken: u64, width: usize, theme: &Theme) -> Line<'static> {
    let running = state.status == "running";
    let (net, tone) = network(state);
    let net_style = match tone {
        "warning" => Style::default().fg(theme.warning),
        "dim" => theme.dim_style(),
        _ => Style::default().fg(theme.text),
    };
    let up = match running {
        true => age(taken.saturating_sub(state.started_unix)),
        false => state.status.clone(),
    };
    let body = width.saturating_sub(RAIL.width());
    let name_w = 18.min(body / 4).max(8);
    let image_w = 16.min(body / 5).max(6);
    let fixed = 2 + name_w + 1 + image_w + 1 + 8 + 1 + 9 + 1 + 7;
    let addr_w = body.saturating_sub(fixed + 1);
    let mut spans = vec![
        Span::styled(RAIL, theme.dim_style()),
        dot(running, theme),
        Span::raw(" "),
        Span::styled(
            pad(&state.name, name_w),
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(pad(leaf(&state.image), image_w), theme.muted_style()),
        Span::raw(" "),
        Span::styled(
            pad(&state.memory_mib.map(memory).unwrap_or_default(), 8),
            theme.muted_style(),
        ),
        Span::raw(" "),
        Span::styled(pad(&net, 9), net_style),
        Span::raw(" "),
    ];
    if addr_w >= 10 {
        spans.push(Span::styled(
            pad(&address(state), addr_w),
            theme.muted_style(),
        ));
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled(format!("{up:>7}"), theme.muted_style()));
    Line::from(spans)
}

fn leaf(image: &str) -> &str {
    image.rsplit('/').next().unwrap_or(image)
}

fn header(state: &PlaceState, width: usize, theme: &Theme) -> Line<'static> {
    let boxes: usize = state.hosts.iter().map(|host| host.boxes.len()).sum();
    let live = state
        .hosts
        .iter()
        .flat_map(|host| &host.boxes)
        .filter(|state| state.status == "running")
        .count();
    let hosts = state.hosts.len();
    let left = vec![
        Span::styled(
            "Hosts",
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "  {hosts} {} · {live} of {boxes} {} up",
                if hosts == 1 { "host" } else { "hosts" },
                if boxes == 1 { "box" } else { "boxes" }
            ),
            theme.muted_style(),
        ),
    ];
    let right = format!("new boxes start on {}", state.default_host);
    let used: usize = left.iter().map(|span| span.content.width()).sum();
    let gap = width.saturating_sub(used + right.width());
    let mut spans = left;
    spans.push(Span::raw(" ".repeat(gap.max(1))));
    spans.push(Span::styled(right, theme.accent_style()));
    Line::from(spans)
}

/// The card, after the note a `/host <name>` switch leaves above it.
pub fn lines(
    state: &PlaceState,
    note: Option<&str>,
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let width = width.max(40);
    let mut out = vec![Line::default()];
    if let Some(note) = note {
        out.push(Line::from(Span::styled(
            format!("  {}", clip(note, width.saturating_sub(2))),
            theme.dim_style(),
        )));
    }
    out.push(header(state, width.saturating_sub(2), theme));
    for host in &state.hosts {
        out.push(band(
            host,
            host.name == state.default_host,
            width.saturating_sub(2),
            theme,
        ));
        for box_state in &host.boxes {
            out.push(row(
                box_state,
                state.taken_unix,
                width.saturating_sub(2),
                theme,
            ));
        }
        if host.reachable && host.boxes.is_empty() {
            out.push(Line::from(vec![
                Span::styled(RAIL, theme.dim_style()),
                Span::styled("no boxes", theme.dim_style()),
            ]));
        }
    }
    out.push(Line::from(Span::styled(
        "  a box that asks for more than the default waits for your yes · /host <name> picks the default",
        theme.dim_style(),
    )));
    out.into_iter()
        .map(|line| match line.spans.is_empty() {
            true => line,
            false => {
                let mut spans = vec![Span::raw("  ")];
                spans.extend(line.spans);
                fit(Line::from(spans), width)
            }
        })
        .collect()
}

/// The row cut to `width` cells, ending in `…` when anything was cut: a narrow terminal loses the
/// right edge of a row, never wraps it.
fn fit(line: Line<'static>, width: usize) -> Line<'static> {
    use unicode_width::UnicodeWidthChar;
    let total: usize = line.spans.iter().map(|span| span.content.width()).sum();
    if total <= width {
        return line;
    }
    let room = width.saturating_sub(1);
    let mut used = 0;
    let mut spans = Vec::new();
    for span in line.spans {
        let mut kept = String::new();
        for c in span.content.chars() {
            let cells = c.width().unwrap_or(0);
            if used + cells > room {
                break;
            }
            used += cells;
            kept.push(c);
        }
        let whole = kept.chars().count() == span.content.chars().count();
        if !kept.is_empty() {
            spans.push(Span::styled(kept, span.style));
        }
        if !whole {
            break;
        }
    }
    spans.push(Span::raw("…"));
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use yi_types::place_state::{PortRow, RuntimeState};

    use super::*;

    fn text(lines: &[Line<'_>]) -> Vec<String> {
        lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect()
    }

    fn state_of(name: &str, status: &str, egress: Egress, lane: bool) -> BoxState {
        BoxState {
            name: name.to_owned(),
            host: "local".to_owned(),
            image: "kalilinux/kali-rolling".to_owned(),
            status: status.to_owned(),
            memory_mib: Some(2048),
            cpus: Some(2),
            egress,
            allow: vec!["kali.download".to_owned()],
            ports: vec![PortRow {
                host: 58231,
                guest: 80,
            }],
            lane,
            owner: "session 1".to_owned(),
            started_unix: 1000,
        }
    }

    fn place() -> PlaceState {
        PlaceState {
            default_host: "build1".to_owned(),
            taken_unix: 1360,
            hosts: vec![
                HostState {
                    name: "local".to_owned(),
                    ssh: None,
                    reachable: true,
                    error: None,
                    runtimes: vec![RuntimeState {
                        name: "boxlite".to_owned(),
                        version: "0.16.2".to_owned(),
                    }],
                    boxes: vec![
                        state_of("kali-lab", "running", Egress::Allow, false),
                        state_of("web-lab", "stopped", Egress::None, false),
                    ],
                },
                HostState {
                    name: "build1".to_owned(),
                    ssh: Some("me@build1".to_owned()),
                    reachable: true,
                    error: None,
                    runtimes: Vec::new(),
                    boxes: Vec::new(),
                },
                HostState {
                    name: "lab-rack".to_owned(),
                    ssh: Some("me@192.0.2.9".to_owned()),
                    reachable: false,
                    error: Some("timed out".to_owned()),
                    runtimes: Vec::new(),
                    boxes: Vec::new(),
                },
            ],
        }
    }

    #[test]
    fn the_card_names_each_host_its_boxes_and_the_default_a_new_box_lands_on() {
        let rows = text(&lines(
            &place(),
            None,
            118,
            &Theme::new(crate::colors::ColorTier::TrueColor, true),
        ));
        let all = rows.join("\n");
        assert!(
            rows.iter().any(|row| row.contains("Hosts")
                && row.contains("3 hosts")
                && row.contains("1 of 2 boxes up")),
            "{all}"
        );
        assert!(
            rows.iter()
                .any(|row| row.contains("new boxes start on build1")),
            "{all}"
        );
        let build1 = rows
            .iter()
            .find(|row| row.contains("build1") && row.contains("over ssh"))
            .map(String::as_str)
            .unwrap_or("");
        assert!(build1.contains("new boxes start here"), "{all}");
        let kali = rows
            .iter()
            .find(|row| row.contains("kali-lab"))
            .map(String::as_str)
            .unwrap_or("");
        assert!(
            kali.contains("allow 1") && kali.contains("127.0.0.1:58231→80") && kali.contains("6m"),
            "{all}"
        );
        let web = rows
            .iter()
            .find(|row| row.contains("web-lab"))
            .map(String::as_str)
            .unwrap_or("");
        assert!(web.contains("none") && web.contains("stopped"), "{all}");
        assert!(
            rows.iter()
                .any(|row| row.contains("lab-rack") && row.contains("unreachable · timed out")),
            "{all}"
        );
        assert!(
            rows.iter().any(|row| row.contains("no boxes")),
            "an empty reachable host says so: {all}"
        );
    }

    #[test]
    fn no_row_overflows_the_width_it_was_given_even_narrow_and_non_ascii() {
        let mut state = place();
        state.hosts[0].boxes[0].name = "子-ボックス-with-a-very-long-name-indeed".to_owned();
        for width in [40, 60, 80, 118] {
            for row in text(&lines(
                &state,
                Some("new boxes start on build1"),
                width,
                &Theme::new(crate::colors::ColorTier::TrueColor, true),
            )) {
                assert!(row.width() <= width, "{width}: {row:?} is {}", row.width());
            }
        }
    }

    #[test]
    fn a_session_with_no_hosts_still_draws_a_header_and_its_footer() {
        let rows = text(&lines(
            &PlaceState::default(),
            None,
            80,
            &Theme::new(crate::colors::ColorTier::TrueColor, true),
        ));
        assert!(rows.iter().any(|row| row.contains("0 hosts")), "{rows:?}");
        assert!(
            rows.iter().any(|row| row.contains("/host <name>")),
            "{rows:?}"
        );
    }
}

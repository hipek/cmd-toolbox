use crate::twitch::Video;
use crossterm::event::{self, Event, KeyCode};
use ratatui::{
    DefaultTerminal, Frame,
    layout::{Constraint, Direction, Layout},
    style::{Modifier, Style},
    text::Line,
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
};
use std::io;

pub fn select(videos: &[Video]) -> Result<Option<&Video>, String> {
    if videos.is_empty() {
        return Ok(None);
    }

    let items: Vec<ListItem> = videos
        .iter()
        .map(|video| ListItem::new(Line::from(label_for(video))))
        .collect();
    let mut state = ListState::default().with_selected(Some(0));

    let selected =
        ratatui::run(|terminal| run_selector(terminal, &items, videos.len(), &mut state))
            .map_err(|e| format!("video selector failed: {e}"))?;
    Ok(selected.map(|index| &videos[index]))
}

fn label_for(video: &Video) -> String {
    let title = video.title.lines().collect::<Vec<_>>().join(" ");
    format!("{title}  [{}]  {}", video.duration, video.created_at)
}

#[derive(Debug, PartialEq)]
enum Nav {
    Keep,
    Select(usize),
    Cancel,
}

fn apply_key(code: KeyCode, state: &mut ListState, item_count: usize) -> Nav {
    match code {
        KeyCode::Up => {
            let selected = state.selected().unwrap_or(0);
            state.select(Some(selected.saturating_sub(1)));
            Nav::Keep
        }
        KeyCode::Down => {
            let selected = state.selected().unwrap_or(0);
            state.select(Some((selected + 1).min(item_count.saturating_sub(1))));
            Nav::Keep
        }
        KeyCode::Enter => Nav::Select(state.selected().unwrap_or(0)),
        KeyCode::Esc | KeyCode::Char('q') => Nav::Cancel,
        _ => Nav::Keep,
    }
}

fn run_selector(
    terminal: &mut DefaultTerminal,
    items: &[ListItem],
    item_count: usize,
    state: &mut ListState,
) -> io::Result<Option<usize>> {
    loop {
        terminal.draw(|frame| render(frame, items, item_count, state))?;

        let Event::Key(key) = event::read()? else {
            continue;
        };
        match apply_key(key.code, state, item_count) {
            Nav::Keep => {}
            Nav::Select(index) => return Ok(Some(index)),
            Nav::Cancel => return Ok(None),
        }
    }
}

fn render(frame: &mut Frame, items: &[ListItem], item_count: usize, state: &mut ListState) {
    let areas = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(frame.area());

    frame.render_widget(
        Paragraph::new("Select Twitch video • ↑/↓ move • Enter select • q cancel"),
        areas[0],
    );

    let list = List::new(items.iter().cloned())
        .block(Block::default().borders(Borders::ALL).title(" Videos "))
        .highlight_symbol("› ")
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED));
    frame.render_stateful_widget(list, areas[1], state);

    let selected = state.selected().map_or(0, |index| index + 1);
    frame.render_widget(
        Paragraph::new(format!("Video {selected} of {item_count}")),
        areas[2],
    );
}

#[cfg(test)]
mod tests {
    use super::{Nav, apply_key, label_for};
    use crate::twitch::Video;
    use crossterm::event::KeyCode;
    use ratatui::widgets::ListState;

    fn video(title: &str) -> Video {
        Video {
            id: "123".into(),
            title: title.into(),
            created_at: "2024-01-01T00:00:00Z".into(),
            duration: "1h2m3s".into(),
        }
    }

    fn state_at(index: usize) -> ListState {
        ListState::default().with_selected(Some(index))
    }

    #[test]
    fn label_flattens_multiline_titles_and_appends_metadata() {
        assert_eq!(
            label_for(&video("Day 1\nRace 2")),
            "Day 1 Race 2  [1h2m3s]  2024-01-01T00:00:00Z"
        );
    }

    #[test]
    fn down_moves_selection_forward() {
        let mut state = state_at(0);
        assert_eq!(apply_key(KeyCode::Down, &mut state, 3), Nav::Keep);
        assert_eq!(state.selected(), Some(1));
    }

    #[test]
    fn down_stops_at_last_item() {
        let mut state = state_at(2);
        assert_eq!(apply_key(KeyCode::Down, &mut state, 3), Nav::Keep);
        assert_eq!(state.selected(), Some(2));
    }

    #[test]
    fn up_stops_at_first_item() {
        let mut state = state_at(0);
        assert_eq!(apply_key(KeyCode::Up, &mut state, 3), Nav::Keep);
        assert_eq!(state.selected(), Some(0));
    }

    #[test]
    fn down_does_not_underflow_when_item_count_is_zero() {
        let mut state = state_at(0);
        assert_eq!(apply_key(KeyCode::Down, &mut state, 0), Nav::Keep);
        assert_eq!(state.selected(), Some(0));
    }

    #[test]
    fn enter_selects_current_index() {
        let mut state = state_at(2);
        assert_eq!(apply_key(KeyCode::Enter, &mut state, 3), Nav::Select(2));
    }

    #[test]
    fn enter_without_selection_selects_first() {
        let mut state = ListState::default();
        assert_eq!(apply_key(KeyCode::Enter, &mut state, 3), Nav::Select(0));
    }

    #[test]
    fn escape_and_q_cancel() {
        let mut state = state_at(1);
        assert_eq!(apply_key(KeyCode::Esc, &mut state, 3), Nav::Cancel);
        assert_eq!(apply_key(KeyCode::Char('q'), &mut state, 3), Nav::Cancel);
    }

    #[test]
    fn other_keys_are_ignored() {
        let mut state = state_at(1);
        assert_eq!(apply_key(KeyCode::Char('x'), &mut state, 3), Nav::Keep);
        assert_eq!(state.selected(), Some(1));
    }
}

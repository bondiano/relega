//! Pure mapping from terminal [`InputEvent`]s (keyboard, mouse, resize) to MVU [`Msg`]s.

use crate::event::{InputEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crate::model::{HubFocus, Model, Screen};
use crate::mouse::MouseMap;
use crate::msg::Msg;

/// Translate one terminal event into an MVU [`Msg`], consulting `mouse` for hit-testing.
#[must_use]
pub fn message(event: &InputEvent, model: &Model, mouse: &MouseMap) -> Option<Msg> {
    match event {
        InputEvent::Key(key) if key.kind != KeyEventKind::Release => key_message(*key, model),
        InputEvent::Mouse(ev) => mouse.message(*ev),
        InputEvent::Resize(_, _) => Some(Msg::Resize),
        InputEvent::Key(_) => None,
    }
}

/// Translate one keyboard event into an MVU [`Msg`] based on current screen & modal state.
#[must_use]
pub fn key_message(key: KeyEvent, model: &Model) -> Option<Msg> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if ctrl && key.code == KeyCode::Char('c') {
        return Some(Msg::Quit);
    }

    if model.modal.is_some() {
        return Some(Msg::ModalKey(key));
    }

    if (ctrl && key.code == KeyCode::Char('p')) || key.code == KeyCode::Char(':') {
        return Some(Msg::OpenPalette);
    }

    match key.code {
        KeyCode::Char('q') => return Some(Msg::Quit),
        KeyCode::Char('?') => return Some(Msg::OpenHelp),
        KeyCode::Esc => {
            return (model.screen != Screen::Hub).then_some(Msg::GoHub);
        }
        KeyCode::Backspace => return Some(Msg::Back),
        KeyCode::Char('0') => return Some(Msg::GoHub),
        KeyCode::Char('1') => return Some(Msg::GoScreen(Screen::Overview)),
        KeyCode::Char('2') => return Some(Msg::GoScreen(Screen::Actors)),
        KeyCode::Char('3') => return Some(Msg::GoScreen(Screen::Routes)),
        KeyCode::Char('4') => return Some(Msg::GoScreen(Screen::Durable)),
        KeyCode::Char('5') => return Some(Msg::GoScreen(Screen::Cluster)),
        KeyCode::Char('6') => return Some(Msg::GoScreen(Screen::Tap)),
        KeyCode::Char('7') => return Some(Msg::GoScreen(Screen::Agents)),
        KeyCode::Char('8') => return Some(Msg::GoScreen(Screen::Channels)),
        KeyCode::Tab => return Some(Msg::TabPane { back: false }),
        KeyCode::BackTab => return Some(Msg::TabPane { back: true }),
        KeyCode::Char('[') => return Some(Msg::PrevNode),
        KeyCode::Char(']') => return Some(Msg::NextNode),
        _ => {}
    }

    match model.screen {
        Screen::Hub => hub_key(key.code, model),
        Screen::Overview => overview_key(key.code),
        Screen::Actors => actors_key(key.code),
        Screen::Routes => routes_key(key.code),
        Screen::Durable => durable_key(key.code),
        Screen::Cluster => cluster_key(key.code),
        Screen::Tap => tap_key(key.code),
        Screen::Agents => agents_key(key.code),
        Screen::Channels => channels_key(key.code),
    }
}

fn hub_key(code: KeyCode, model: &Model) -> Option<Msg> {
    match code {
        KeyCode::Enter => Some(Msg::Enter),
        KeyCode::Char('a' | '+') => Some(Msg::OpenAddNode),
        KeyCode::Char('d') => Some(Msg::ToggleDemo),
        KeyCode::Char('r') => Some(Msg::RefreshNow),
        KeyCode::Char('m') => Some(Msg::ToggleMotion),
        KeyCode::Delete | KeyCode::Char('x') if model.hub_focus == HubFocus::Nodes => model
            .nodes
            .get(model.hub_nodes.row)
            .map(|n| Msg::RemoveNode(n.id)),
        code if is_move_key(code) => Some(Msg::Move(code)),
        _ => None,
    }
}

fn overview_key(code: KeyCode) -> Option<Msg> {
    match code {
        KeyCode::Enter => Some(Msg::Enter),
        KeyCode::Char('r') => Some(Msg::RefreshNow),
        KeyCode::Char('y') => Some(Msg::CopyCurrent),
        code if is_move_key(code) => Some(Msg::Move(code)),
        _ => None,
    }
}

fn actors_key(code: KeyCode) -> Option<Msg> {
    match code {
        KeyCode::Enter => Some(Msg::Enter),
        KeyCode::Char('r') => Some(Msg::RefreshNow),
        KeyCode::Char('s') => Some(Msg::CycleActorSort),
        KeyCode::Char('f') => Some(Msg::CycleActorFilter),
        KeyCode::Char('/') => Some(Msg::OpenSearch),
        KeyCode::Char('p') => Some(Msg::OpenStateEditor),
        KeyCode::Char('e') => Some(Msg::OpenExternalEditor),
        KeyCode::Char('i') => Some(Msg::OpenInjectEvent),
        KeyCode::Char('t') => Some(Msg::TapSelectedActor),
        KeyCode::Char('x') => Some(Msg::OpenReproducer),
        KeyCode::Char('R') => Some(Msg::PromptResetState),
        KeyCode::Char('E') => Some(Msg::PromptEvictActor),
        KeyCode::Char('U') => Some(Msg::UnquarantineActor),
        KeyCode::Char('c') => Some(Msg::CancelWait),
        KeyCode::Char('y') => Some(Msg::CopyCurrent),
        code if is_move_key(code) => Some(Msg::Move(code)),
        _ => None,
    }
}

fn routes_key(code: KeyCode) -> Option<Msg> {
    match code {
        KeyCode::Enter => Some(Msg::Enter),
        KeyCode::Char('r') => Some(Msg::RefreshNow),
        KeyCode::Char('s') => Some(Msg::CycleHeatmapSort),
        KeyCode::Char('y') => Some(Msg::CopyCurrent),
        code if is_move_key(code) => Some(Msg::Move(code)),
        _ => None,
    }
}

fn durable_key(code: KeyCode) -> Option<Msg> {
    match code {
        KeyCode::Enter => Some(Msg::Enter),
        KeyCode::Char('r') => Some(Msg::OpenReconcile),
        KeyCode::Char('y') => Some(Msg::RetryExhaustedHead),
        KeyCode::Char('c') => Some(Msg::CopyCurrent),
        KeyCode::Char('R') => Some(Msg::RefreshNow),
        code if is_move_key(code) => Some(Msg::Move(code)),
        _ => None,
    }
}

fn cluster_key(code: KeyCode) -> Option<Msg> {
    match code {
        KeyCode::Enter => Some(Msg::Enter),
        KeyCode::Char('r') => Some(Msg::RefreshNow),
        KeyCode::Char('C') => Some(Msg::PromptCompactShard),
        KeyCode::Char('D') => Some(Msg::PromptDrainToggle),
        KeyCode::Char('V') => Some(Msg::OpenReconfigureVoters),
        KeyCode::Char('S') => Some(Msg::TriggerShardSync),
        KeyCode::Char('x') => Some(Msg::OpenClusterReproducer),
        KeyCode::Char('a') => Some(Msg::ConnectSwimPeer),
        KeyCode::Char('y') => Some(Msg::CopyCurrent),
        code if is_move_key(code) => Some(Msg::Move(code)),
        _ => None,
    }
}

fn tap_key(code: KeyCode) -> Option<Msg> {
    match code {
        KeyCode::Enter => Some(Msg::Enter),
        KeyCode::Char(' ') => Some(Msg::ToggleTapPause),
        KeyCode::Char('g') => Some(Msg::SwitchGlobalEvents),
        KeyCode::Char('G') | KeyCode::End => Some(Msg::JumpTapEnd),
        KeyCode::Char('x') => Some(Msg::ClearStream),
        KeyCode::Char('/') => Some(Msg::OpenSearch),
        KeyCode::Char('y') => Some(Msg::CopyCurrent),
        KeyCode::Char('r') => Some(Msg::RefreshNow),
        code if is_move_key(code) && code != KeyCode::Char('g') => Some(Msg::Move(code)),
        _ => None,
    }
}

fn agents_key(code: KeyCode) -> Option<Msg> {
    match code {
        KeyCode::Enter => Some(Msg::Enter),
        KeyCode::Char('a') => Some(Msg::PromptHitlApprove),
        KeyCode::Char('x') => Some(Msg::PromptHitlReject),
        KeyCode::Char('f') => Some(Msg::PromptForkAgentRun),
        KeyCode::Char('y') => Some(Msg::CopyCurrent),
        KeyCode::Char('r') => Some(Msg::RefreshNow),
        code if is_move_key(code) => Some(Msg::Move(code)),
        _ => None,
    }
}

fn channels_key(code: KeyCode) -> Option<Msg> {
    match code {
        KeyCode::Enter => Some(Msg::Enter),
        KeyCode::Char('y') => Some(Msg::CopyCurrent),
        KeyCode::Char('r') => Some(Msg::RefreshNow),
        code if is_move_key(code) => Some(Msg::Move(code)),
        _ => None,
    }
}

const fn is_move_key(code: KeyCode) -> bool {
    matches!(
        code,
        KeyCode::Up
            | KeyCode::Down
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::Char('j' | 'k' | 'h' | 'l' | 'g' | 'G')
    )
}

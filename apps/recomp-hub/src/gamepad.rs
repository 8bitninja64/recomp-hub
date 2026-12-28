//! Controller input on its own thread (gilrs: XInput / Windows.Gaming.Input on Windows, evdev
//! on Linux; Steam Input's virtual pads appear as ordinary controllers). Directions repeat while
//! held; events become navigation actions for the UI thread.

use gilrs::{Axis, Button, EventType, Gilrs};
use hub_i18n::tr;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Up,
    Down,
    Left,
    Right,
    Confirm,
    Back,
}

impl Action {
    /// Moves backwards in the focus order (up and left), else forwards; None for buttons.
    pub fn backwards(self) -> Option<bool> {
        match self {
            Action::Up | Action::Left => Some(true),
            Action::Down | Action::Right => Some(false),
            Action::Confirm | Action::Back => None,
        }
    }
}

/// The direction of the left stick, or None near the center. The larger axis wins.
fn stick_direction(x: f32, y: f32) -> Option<Action> {
    if x.abs().max(y.abs()) <= STICK {
        None
    } else if y.abs() >= x.abs() {
        Some(if y > 0.0 { Action::Up } else { Action::Down })
    } else {
        Some(if x < 0.0 { Action::Left } else { Action::Right })
    }
}

/// Which face-button symbols to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Style {
    #[default]
    Keyboard,
    Xbox,
    PlayStation,
    Nintendo,
}

impl Style {
    pub fn from_name(name: &str) -> Style {
        let n = name.to_ascii_lowercase();
        if n.contains("xbox") || n.contains("xinput") {
            Style::Xbox
        } else if ["playstation", "dualshock", "dualsense", "ps3", "ps4", "ps5", "sony", "wireless controller"].iter().any(|k| n.contains(k)) {
            Style::PlayStation
        } else if ["nintendo", "pro controller", "joy-con", "joycon", "switch"].iter().any(|k| n.contains(k)) {
            Style::Nintendo
        } else {
            Style::Xbox
        }
    }

    /// (confirm, back) symbols.
    pub fn glyphs(self) -> (&'static str, &'static str) {
        match self {
            Style::Keyboard => ("Enter", "Esc"),
            Style::Xbox => ("A", "B"),
            Style::PlayStation => ("✕", "○"),
            Style::Nintendo => ("A", "B"),
        }
    }
}

/// A button's name in a manifest (`hub_manifest::PAD_BUTTONS`: by position on an Xbox
/// controller), or None for one no game control can be on (the guide button).
fn button_id(button: Button) -> Option<&'static str> {
    Some(match button {
        Button::South => "a",
        Button::East => "b",
        Button::West => "x",
        Button::North => "y",
        Button::LeftTrigger => "lb",
        Button::RightTrigger => "rb",
        Button::LeftTrigger2 => "lt",
        Button::RightTrigger2 => "rt",
        Button::Select => "back",
        Button::Start => "start",
        Button::LeftThumb => "ls",
        Button::RightThumb => "rs",
        Button::DPadUp => "dpad_up",
        Button::DPadDown => "dpad_down",
        Button::DPadLeft => "dpad_left",
        Button::DPadRight => "dpad_right",
        _ => return None,
    })
}

/// What a manifest button is called on the player's kind of controller.
pub fn button_label(style: Style, id: &str) -> String {
    // (Xbox and unknown, PlayStation, Nintendo)
    let names = match id {
        "a" => ("A", "×", "B"),
        "b" => ("B", "○", "A"),
        "x" => ("X", "□", "Y"),
        "y" => ("Y", "△", "X"),
        "lb" => ("LB", "L1", "L"),
        "rb" => ("RB", "R1", "R"),
        "lt" => ("LT", "L2", "ZL"),
        "rt" => ("RT", "R2", "ZR"),
        "ls" => ("LS", "L3", "LS"),
        "rs" => ("RS", "R3", "RS"),
        "back" => ("View", "Create", "−"),
        "start" => ("Menu", "Options", "+"),
        // TRANSLATORS: the direction buttons of a controller; {arrow} is an arrow such as ↑.
        "dpad_up" => return tr!("D-pad {arrow}", arrow = "↑"),
        "dpad_down" => return tr!("D-pad {arrow}", arrow = "↓"),
        "dpad_left" => return tr!("D-pad {arrow}", arrow = "←"),
        "dpad_right" => return tr!("D-pad {arrow}", arrow = "→"),
        other => return other.to_string(),
    };
    match style {
        Style::Keyboard | Style::Xbox => names.0,
        Style::PlayStation => names.1,
        Style::Nintendo => names.2,
    }
    .to_string()
}

pub enum Message {
    /// A direction of the stick, or (`repeat`) one that is still held.
    Direction { action: Action, repeat: bool },
    /// A button went down: its name (see [`button_id`]) and what it does in the launcher.
    Press { button: Option<&'static str>, action: Option<Action> },
    /// The connected controllers changed, or a different kind was used.
    Controllers { names: Vec<String>, style: Style },
}

const REPEAT_DELAY: Duration = Duration::from_millis(380);
const REPEAT_EVERY: Duration = Duration::from_millis(110);
const STICK: f32 = 0.6;

/// Runs forever on the calling thread, sending messages through `send`.
pub fn run(send: impl Fn(Message)) {
    let mut gilrs = match Gilrs::new() {
        Ok(g) => g,
        Err(gilrs::Error::NotImplemented(g)) => g,
        Err(e) => {
            eprintln!("controller input unavailable: {e}");
            return;
        }
    };
    let names = |g: &Gilrs| g.gamepads().map(|(_, p)| p.name().to_string()).collect::<Vec<_>>();
    let mut style = gilrs.gamepads().next().map(|(_, p)| Style::from_name(p.name())).unwrap_or_default();
    send(Message::Controllers { names: names(&gilrs), style });

    // The direction held (stick or d-pad), when it started and when it last fired.
    let mut held: Option<(Action, Instant, Instant)> = None;
    let mut stick_dir: Option<Action> = None;
    loop {
        while let Some(event) = gilrs.next_event() {
            let pad_style = Style::from_name(gilrs.gamepad(event.id).name());
            if pad_style != style && !matches!(event.event, EventType::Disconnected) {
                style = pad_style;
                send(Message::Controllers { names: names(&gilrs), style });
            }
            // Nintendo pads report buttons by position: confirm is the right face button (A).
            let (confirm, back) = if style == Style::Nintendo { (Button::East, Button::South) } else { (Button::South, Button::East) };
            match event.event {
                EventType::Connected | EventType::Disconnected => {
                    send(Message::Controllers { names: names(&gilrs), style });
                }
                EventType::ButtonPressed(button, _) => {
                    let action = match button {
                        b if b == confirm => Some(Action::Confirm),
                        b if b == back => Some(Action::Back),
                        Button::DPadUp => Some(Action::Up),
                        Button::DPadDown => Some(Action::Down),
                        Button::DPadLeft => Some(Action::Left),
                        Button::DPadRight => Some(Action::Right),
                        _ => None,
                    };
                    send(Message::Press { button: button_id(button), action });
                    if let Some(action) = action.filter(|a| a.backwards().is_some()) {
                        let now = Instant::now();
                        held = Some((action, now, now));
                    }
                }
                EventType::ButtonReleased(Button::DPadUp | Button::DPadDown | Button::DPadLeft | Button::DPadRight, _) => {
                    held = None;
                }
                EventType::AxisChanged(Axis::LeftStickX | Axis::LeftStickY, _, _) => {
                    let pad = gilrs.gamepad(event.id);
                    let x = pad.value(Axis::LeftStickX);
                    let y = pad.value(Axis::LeftStickY);
                    let dir = stick_direction(x, y);
                    if dir != stick_dir {
                        stick_dir = dir;
                        match dir {
                            Some(action) => {
                                send(Message::Direction { action, repeat: false });
                                let now = Instant::now();
                                held = Some((action, now, now));
                            }
                            None => held = None,
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some((action, since, last)) = held {
            let now = Instant::now();
            if now.duration_since(since) >= REPEAT_DELAY && now.duration_since(last) >= REPEAT_EVERY {
                send(Message::Direction { action, repeat: true });
                held = Some((action, since, now));
            }
        }
        std::thread::sleep(Duration::from_millis(12));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_from_names() {
        assert_eq!(Style::from_name("Xbox Series X Controller"), Style::Xbox);
        assert_eq!(Style::from_name("DualSense Wireless Controller"), Style::PlayStation);
        assert_eq!(Style::from_name("Nintendo Switch Pro Controller"), Style::Nintendo);
        assert_eq!(Style::from_name("Steam Deck"), Style::Xbox);
        assert_eq!(Style::from_name("Steam Virtual Gamepad"), Style::Xbox);
    }

    #[test]
    fn stick_directions() {
        assert_eq!(stick_direction(0.1, 0.2), None);
        assert_eq!(stick_direction(0.0, 0.9), Some(Action::Up));
        assert_eq!(stick_direction(0.0, -0.9), Some(Action::Down));
        assert_eq!(stick_direction(-0.9, 0.3), Some(Action::Left));
        assert_eq!(stick_direction(0.9, -0.3), Some(Action::Right));
        assert_eq!(Action::Left.backwards(), Some(true));
        assert_eq!(Action::Down.backwards(), Some(false));
        assert_eq!(Action::Confirm.backwards(), None);
    }

    #[test]
    fn every_manifest_button_can_be_pressed_and_has_a_name_on_every_controller() {
        let pressed: Vec<&str> = [
            Button::South,
            Button::East,
            Button::West,
            Button::North,
            Button::LeftTrigger,
            Button::RightTrigger,
            Button::LeftTrigger2,
            Button::RightTrigger2,
            Button::Select,
            Button::Start,
            Button::LeftThumb,
            Button::RightThumb,
            Button::DPadUp,
            Button::DPadDown,
            Button::DPadLeft,
            Button::DPadRight,
        ]
        .into_iter()
        .filter_map(button_id)
        .collect();
        assert_eq!(pressed[..2], ["a", "b"]);
        for id in hub_manifest::PAD_BUTTONS {
            assert!(pressed.contains(&id), "{id} cannot be pressed");
        }
        assert_eq!(button_id(Button::Mode), None);
        for style in [Style::Keyboard, Style::Xbox, Style::PlayStation, Style::Nintendo] {
            let names: std::collections::BTreeSet<String> = hub_manifest::PAD_BUTTONS.iter().map(|id| button_label(style, id)).collect();
            assert_eq!(names.len(), hub_manifest::PAD_BUTTONS.len(), "{style:?}: {names:?}");
        }
    }
}

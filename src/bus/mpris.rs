use std::io;
use std::time::Duration;

use super::{Bus, Props, Watch, flag, list, number, rule, text};

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const ROOT: &str = "org.mpris.MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Playback {
    Playing,
    Paused,
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    PlayPause,
    Play,
    Pause,
    Stop,
    Next,
    Previous,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Player {
    pub service: String,
    pub name: String,
    pub playback: Playback,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    pub art: String,
    pub length: Option<Duration>,
    pub position: Option<Duration>,
    pub can_play: bool,
    pub can_pause: bool,
    pub can_next: bool,
    pub can_previous: bool,
}

#[derive(Clone, Debug)]
pub struct Mpris {
    bus: Bus,
}

fn micros(value: Option<i64>) -> Option<Duration> {
    value
        .and_then(|micros| u64::try_from(micros).ok())
        .filter(|micros| *micros > 0)
        .map(Duration::from_micros)
}

impl Control {
    fn method(self) -> &'static str {
        match self {
            Control::PlayPause => "PlayPause",
            Control::Play => "Play",
            Control::Pause => "Pause",
            Control::Stop => "Stop",
            Control::Next => "Next",
            Control::Previous => "Previous",
        }
    }
}

impl Mpris {
    pub fn new(bus: &Bus) -> Mpris {
        Mpris { bus: bus.clone() }
    }

    fn player(&self, service: &str) -> io::Result<Player> {
        let root = self.bus.properties(service, PATH, ROOT).unwrap_or_default();
        let props = self.bus.properties(service, PATH, PLAYER)?;
        let metadata: Props = props
            .get("Metadata")
            .and_then(|value| value.try_clone().ok())
            .and_then(|value| Props::try_from(value).ok())
            .unwrap_or_default();
        let playback = match text(&props, "PlaybackStatus").as_str() {
            "Playing" => Playback::Playing,
            "Paused" => Playback::Paused,
            _ => Playback::Stopped,
        };
        let length = micros(number::<i64>(&metadata, "mpris:length").or_else(|| {
            number::<u64>(&metadata, "mpris:length").and_then(|n| i64::try_from(n).ok())
        }));
        let mut name = text(&root, "Identity");
        if name.is_empty() {
            name = service.trim_start_matches(PREFIX).to_string();
        }
        Ok(Player {
            service: service.to_string(),
            name,
            playback,
            title: text(&metadata, "xesam:title"),
            artists: list::<String>(&metadata, "xesam:artist"),
            album: text(&metadata, "xesam:album"),
            art: text(&metadata, "mpris:artUrl"),
            length,
            position: micros(number::<i64>(&props, "Position")),
            can_play: flag(&props, "CanPlay"),
            can_pause: flag(&props, "CanPause"),
            can_next: flag(&props, "CanGoNext"),
            can_previous: flag(&props, "CanGoPrevious"),
        })
    }

    pub fn players(&self) -> io::Result<Vec<Player>> {
        let mut found: Vec<Player> = self
            .bus
            .names()?
            .iter()
            .filter(|name| name.starts_with(PREFIX))
            .filter_map(|name| self.player(name).ok())
            .collect();
        found.sort_by_key(|player| match player.playback {
            Playback::Playing => 0,
            Playback::Paused => 1,
            Playback::Stopped => 2,
        });
        Ok(found)
    }

    pub fn control(&self, player: &Player, control: Control) -> io::Result<()> {
        self.bus
            .call(&player.service, PATH, PLAYER, control.method(), &())
    }

    pub fn watch(&self) -> io::Result<Watch> {
        self.bus.watch_rules(&[
            rule(&format!(
                "type='signal',interface='org.freedesktop.DBus.Properties',path='{PATH}'"
            ))?,
            rule(&format!(
                "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0namespace='{}'",
                PREFIX.trim_end_matches('.')
            ))?,
        ])
    }
}

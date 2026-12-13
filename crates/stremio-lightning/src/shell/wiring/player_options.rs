//! Player drawer option actions (copy stream/magnet links, open downloads/subtitles).

use super::Wiring;
use crate::plumbing::{clipboard, links};
use crate::screens::player;

impl Wiring {
    pub(super) fn player_choose_option(&self, action: String) {
        let Ok(model) = self.app.runtime().model() else {
            return;
        };
        let target = match action.as_str() {
            "copy-stream" => player::stream_link(&model.player),
            "copy-magnet" => player::magnet_link(&model.player),
            "download" => player::download_link(&model.player),
            "download-subtitles" => {
                let view = self.app.player().view();
                view.subtitles.first().map(|s| s.url.clone())
            }
            _ => None,
        };
        drop(model);
        match action.as_str() {
            "download" | "download-subtitles" => match target {
                Some(url) => links::open(&url),
                None => self.say("Nothing to open"),
            },
            _ => match target {
                Some(url) => {
                    let msg = clipboard::copy(&url).map_or_else(|e| e, |()| "Copied".to_owned());
                    self.say(&msg);
                }
                None => self.say("Nothing to copy"),
            },
        }
    }
}

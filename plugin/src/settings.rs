use bmcbl_plugin_api::ActionEvent;
use bmcbl_plugin_api::prelude::*;

use super::Config;
use super::page::{detail, page_body, row, text};

pub(super) const PAGE_ID: &str = "room-settings";

#[derive(Default)]
pub(super) struct Settings {
    player_name: String,
    game_port: String,
    bootstrap_peers: String,
    disable_p2p: bool,
    status: Option<Result<(), String>>,
}

impl From<&Config> for Settings {
    fn from(config: &Config) -> Self {
        Self {
            player_name: config.player_name.clone(),
            game_port: format_port(config.game_port),
            bootstrap_peers: config.bootstrap_peers.clone(),
            disable_p2p: config.disable_p2p,
            status: None,
        }
    }
}

impl Settings {
    pub(super) fn handle_action(&mut self, action: &ActionEvent, config: &mut Config) -> bool {
        let value = action.value.as_deref().unwrap_or_default();
        match action.action_id.as_str() {
            "player-name" | "player-name-submit" => self.player_name = value.to_owned(),
            "game-port" | "game-port-submit" => self.game_port = value.to_owned(),
            "bootstrap-peers" | "bootstrap-peers-submit" => self.bootstrap_peers = value.to_owned(),
            "disable-p2p" => self.disable_p2p = value == "true",
            "save" => {
                self.status = Some(self.save(config).map_err(|error| error.message));
                return true;
            }
            _ => return false,
        }
        self.status.take().is_some() || action.action_id == "disable-p2p"
    }

    fn save(&self, config: &mut Config) -> PluginResult<()> {
        let port = game_port(&self.game_port)?;
        let player_name = self.player_name.trim();
        let peers = self.bootstrap_peers.trim();
        let mut document = read_config()?
            .parse::<toml_edit::DocumentMut>()
            .map_err(|error| plugin_error("config", error.to_string()))?;
        document["player_name"] = toml_edit::value(player_name);
        document["game_port"] = toml_edit::value(i64::from(port));
        document["bootstrap_peers"] = toml_edit::value(peers);
        document["disable_p2p"] = toml_edit::value(self.disable_p2p);
        write_config(document.to_string())?;
        config.game_port = port;
        config.player_name = player_name.to_owned();
        config.bootstrap_peers = peers.to_owned();
        config.disable_p2p = self.disable_p2p;
        Ok(())
    }

    pub(super) fn render(&self, config: &Config) -> ViewTree {
        // GPUI retains the edits in its inputs. Use the saved values as seeds so an
        // asynchronous render cannot send an earlier keystroke back to a focused input.
        let mut actions = row().full_width();
        actions = actions.child(match &self.status {
            Some(Err(message)) => text(message, ThemeToken::Danger, false, true),
            Some(Ok(())) => detail("已保存，下次联机时生效。"),
            None => detail("下次联机时生效。"),
        });
        let field = |caption: &str, input: View| {
            row()
                .full_width()
                .gap(10)
                .child(text(caption, ThemeToken::PrimaryText, false, false))
                .child(input)
                .finish_view()
        };
        page_body()
            .gap(16)
            .child(bmcbl_plugin_api::form_group(
                "本机设置",
                [
                    field(
                        "玩家名称",
                        View::input(&config.player_name, "留空时自动生成", "player-name"),
                    ),
                    field(
                        "游戏端口",
                        View::input(format_port(config.game_port), "留空时自动检测", "game-port"),
                    ),
                ],
            ))
            .child(bmcbl_plugin_api::form_group(
                "网络设置",
                [
                    field(
                        "引导节点",
                        View::input(
                            &config.bootstrap_peers,
                            "留空时使用公共节点",
                            "bootstrap-peers",
                        ),
                    ),
                    View::toggle("禁用 P2P", self.disable_p2p, "disable-p2p"),
                ],
            ))
            .child(actions.child(View::button("保存设置", "save")))
            .finish()
    }
}

fn format_port(port: u16) -> String {
    if port == 0 {
        String::new()
    } else {
        port.to_string()
    }
}

fn game_port(raw: &str) -> PluginResult<u16> {
    match raw.trim() {
        "" | "0" => Ok(0),
        value => value
            .parse::<u16>()
            .ok()
            .filter(|port| *port >= 1025)
            .ok_or_else(|| plugin_error("game-port", "端口应为 1025–65535，留空时自动探测。")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_draft_preserves_saved_port_and_validates_edits() {
        let config = Config {
            game_port: 19132,
            ..Config::default()
        };
        let mut draft = Settings::from(&config);
        assert_eq!(draft.game_port, "19132");
        draft.game_port = " 65536 ".into();
        assert!(game_port(&draft.game_port).is_err());
        assert_eq!(game_port(" ").unwrap(), 0);
        assert_eq!(game_port(" 19133 ").unwrap(), 19133);
        assert_eq!(config.game_port, 19132);
    }

    #[test]
    fn invalid_port_preserves_config_and_editing_clears_stale_status() {
        let mut saved = Config {
            game_port: 19132,
            ..Default::default()
        };
        let mut draft = Settings::from(&saved);
        let mut change = |id: &str, value: &str| {
            let changed = draft.handle_action(
                &ActionEvent {
                    action_id: id.into(),
                    value: Some(value.into()),
                },
                &mut saved,
            );
            (changed, matches!(draft.status, Some(Err(_))))
        };
        assert_eq!(change("game-port", "65536"), (false, false));
        assert_eq!(change("save", ""), (true, true));
        assert_eq!(change("game-port", "1025"), (true, false));
        assert_eq!(change("disable-p2p", "true"), (true, false));
        assert!(draft.disable_p2p);
        assert_eq!(saved.game_port, 19132);
        assert!(!saved.disable_p2p);
    }
}

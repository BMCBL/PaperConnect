use bmcbl_plugin_api::prelude::*;
use bmcbl_plugin_api::{ButtonNode, Container, InputNode, TextNode, TextSizeToken};
use paperconnect_protocol::Room;

use super::details::{self, Section};
use super::{Connection, PageState, Update};

pub(super) const NATIVE_SETUP: &str = "安装原生组件后即可创建或加入房间。";

pub(super) fn render(state: &PageState) -> ViewTree {
    if !state.component_available() {
        return component_setup(state);
    }

    let busy = state.command_pending();
    let mut page = page_body().gap(24)
        .child(bmcbl_plugin_api::form_group("房间", [room_controls(state, busy)]))
        .child(bmcbl_plugin_api::form_group("连接详情", [session(state, busy), network_nodes(state)]));
    if let Some(recent) = activity(state) {
        page = page.child(bmcbl_plugin_api::form_group("最近活动", [recent]));
    }
    page.finish()
}

fn room_controls(state: &PageState, busy: bool) -> View {
    let room = state.snapshot.room.as_ref();
    let title = match room {
        Some(room) if room.is_host => "我的房间",
        Some(_) => "已加入房间",
        None => "与好友联机",
    };
    let mut body = page_body().child(label(title));
    if let Some(status) = feedback(state) {
        body = body.child(status);
    }
    if let Some(room) = room {
        body = body.child(connected(room, busy));
    } else if !busy {
        body = body
            .child(
                row()
                    .full_width()
                    .child(detail("先进入游戏世界，并开启多人游戏和局域网可见。"))
                    .child(View::secondary_button("创建房间", "host")),
            )
            .child(join_form(state));
    }
    if busy {
        body = body.child(pending_action(state));
    } else if room.is_none() {
        body = body.child(lobby_actions(state));
    }
    body.finish_view()
}

fn pending_action(state: &PageState) -> View {
    let operation = state.operation.unwrap_or("同步会话");
    let stage = match state.connection {
        Connection::Loading(_) => "正在加载原生组件",
        Connection::Creating(..) => "正在创建原生会话",
        _ if state.cancel_job.is_some() => "正在取消",
        _ if state.submit.is_some() => "正在提交请求",
        _ => "正在等待结果",
    };
    let mut progress = row()
        .full_width()
        .child(label(&format!("{operation} · {stage}")));
    if state.request.is_some() && state.cancel_job.is_none() {
        progress = progress.child(flat_action("取消操作", "cancel"));
    }
    progress.finish_view()
}

fn component_setup(state: &PageState) -> ViewTree {
    let mut setup = page_body()
        .child(label("联机组件"))
        .child(detail(NATIVE_SETUP));
    if let Some(status) = feedback(state) {
        setup = setup.child(status);
    }
    if let Some(button) = update_action(state, true) {
        setup = setup.child(button);
    }
    page_body().child(bmcbl_plugin_api::form_group("组件设置", [setup.into()])).finish()
}

fn feedback(state: &PageState) -> Option<View> {
    if let Some(problem) = &state.problem {
        return Some(text(problem, ThemeToken::Danger, true, true));
    }
    (!state.message.is_empty()).then(|| detail(&state.message))
}

fn join_form(state: &PageState) -> Container {
    row()
        .full_width()
        .child(ViewNode::Input(InputNode {
            value: state.room_code.clone(),
            placeholder: "输入好友的联机码".into(),
            action_id: "room-code".into(),
            action_value: None,
            style: ViewStyle {
                text_size: TextSizeToken::Small,
                full_width: true,
                ..default_style()
            },
        }))
        .child(flat_action("粘贴", "paste"))
        .child(compact_action("加入房间", "join", ThemeToken::Accent))
}

fn connected(room: &Room, busy: bool) -> View {
    let mut room_view =
        page_body()
            .child(View::text(&room.code))
            .child(if room.discovery_port_occupied {
                text(
                    "本机发现端口被占用，释放端口后请重试。",
                    ThemeToken::Danger,
                    false,
                    true,
                )
            } else {
                detail(if room.is_host {
                    "将联机码发给好友，即可邀请对方加入。"
                } else {
                    "请在游戏的局域网列表中进入世界。"
                })
            });
    let mut actions = row().child(compact_action("复制联机码", "copy", ThemeToken::Accent));
    if !busy {
        if room.discovery_port_occupied {
            actions = actions.child(flat_action("重试发现", "retry"));
        }
        actions = actions.child(flat_action("断开", "stop"));
    }
    room_view = room_view.child(actions);
    room_view.finish_view()
}

fn lobby_actions(state: &PageState) -> View {
    let mut actions = row().child(flat_action("联机设置", "settings"));
    if let Some(button) = update_action(state, false) {
        actions = actions.child(button);
    }
    actions.finish_view()
}

fn update_action(state: &PageState, setup: bool) -> Option<View> {
    Some(match &state.update {
        Update::Available(update) => View::button(format!("安装 v{}", update.version), "install"),
        Update::Idle if !setup => flat_action("检查组件更新", "check-update"),
        Update::Idle if state.component_load_failed => View::button("重新下载", "install"),
        Update::Idle => View::button("下载并安装", "install"),
        _ => return None,
    })
}

fn activity(state: &PageState) -> Option<View> {
    let mut recent = state
        .activity
        .iter()
        .rev()
        .filter(|line| Some(line.as_str()) != state.problem.as_deref())
        .take(3)
        .peekable();
    recent.peek()?;
    let mut body = page_body()
        .gap(6)
;
    for line in recent {
        body = body.child(detail(line));
    }
    Some(body.finish_view())
}

fn session(state: &PageState, busy: bool) -> View {
    let expanded = state.expanded_details == Some(Section::Diagnostics);
    let room = state.snapshot.room.as_ref();
    let caption = if expanded { "收起诊断" } else { "诊断" };
    let status = match (room, busy) {
        (Some(_), _) => "已连接",
        (_, true) => "处理中",
        _ => "未连接",
    };
    let mut body = page_body()
        .gap(8)
        .child(section_header(
            "当前会话",
            status,
            flat_action(caption, "diagnostics"),
        ));
    if let Some(room) = room {
        if let Some(ip) = &room.virtual_ip {
            body = body.child(session_field("虚拟 IP", ip));
        }
        if let Some(name) = room.hostname.as_deref().filter(|name| !name.is_empty()) {
            body = body.child(session_field("节点名称", name));
        }
        if let Some(port) = room.game_port {
            let (label, value) = match room.game_host.as_deref().filter(|s| !s.is_empty()) {
                Some(host) if host.contains(':') => ("Minecraft 地址", format!("[{host}]:{port}")),
                Some(host) => ("Minecraft 地址", format!("{host}:{port}")),
                None => ("游戏端口", port.to_string()),
            };
            body = body.child(session_field(label, &value));
        }
    }
    if let Some(nat) = state.snapshot.nat {
        body = body.child(session_field("NAT", &details::format_nat(nat)));
    } else if expanded {
        body = body.child(session_field("NAT", "尚未检测"));
    }
    if expanded {
        body = body.child(details::diagnostics(state));
    }
    body.finish_view()
}

pub(super) fn session_field(caption: &str, value: &str) -> View {
    row()
        .full_width()
        .child(detail(caption))
        .child(View::node(ViewNode::Text(TextNode {
            text: value.into(),
            style: ViewStyle {
                align: Align::End,
                full_width: true,
                ..default_style()
            },
        })))
        .finish_view()
}

fn network_nodes(state: &PageState) -> View {
    let expanded = state.expanded_details == Some(Section::Nodes);
    let caption = if expanded { "收起" } else { "查看" };
    let count = format!("{} 个节点", state.snapshot.peers.len());
    let mut body = page_body()
        .gap(8)
        .child(section_header(
            "玩家与节点",
            &count,
            flat_action(caption, "nodes"),
        ));
    if expanded {
        body = body.child(details::nodes(state));
    }
    body.finish_view()
}

pub(super) fn page_body() -> Container {
    View::column().full_width().gap(12).padding(0)
}

fn section_header(title: &str, meta: &str, action: View) -> Container {
    row()
        .full_width()
        .child(text(title, ThemeToken::PrimaryText, true, false))
        .child(detail(meta))
        .child(action)
}

pub(super) fn flat_action(label: &str, action: &str) -> View {
    compact_action(label, action, ThemeToken::SecondaryText)
}

fn compact_action(label: &str, action: &str, color: ThemeToken) -> View {
    View::node(ViewNode::Button(ButtonNode {
        label: label.into(),
        action_id: action.into(),
        action_value: None,
        style: ViewStyle {
            color: Some(color),
            text_size: TextSizeToken::Small,
            ..default_style()
        },
    }))
}

pub(super) fn row() -> Container {
    View::row().padding(0).gap(8).align(Align::Center)
}

pub(super) fn section(title: &str) -> Container {
    View::column()
        .padding(0)
        .gap(8)
        .full_width()
        .child(label(title))
}

pub(super) fn label(value: &str) -> View {
    text(value, ThemeToken::PrimaryText, true, true)
}

pub(super) fn detail(value: impl Into<String>) -> View {
    text(value, ThemeToken::SecondaryText, false, true)
}

pub(super) fn text(
    value: impl Into<String>,
    color: ThemeToken,
    emphasis: bool,
    full_width: bool,
) -> View {
    View::node(ViewNode::Text(TextNode {
        text: value.into(),
        style: ViewStyle {
            color: Some(color),
            emphasis,
            full_width,
            ..default_style()
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;
    use bmcbl_plugin_api::LayoutDirection;
    use bmcbl_plugin_api::native::RequestId;

    fn actions(page: &ViewTree) -> Vec<&str> {
        page.nodes
            .iter()
            .filter_map(|node| match node {
                ViewNode::Button(button) => Some(button.action_id.as_str()),
                _ => None,
            })
            .collect()
    }

    fn assert_lobby_sections(page: &ViewTree) {
        let ViewNode::Container(root) = &page.nodes[page.root as usize] else { panic!("missing lobby") };
        assert_eq!(root.style.direction, LayoutDirection::Column);
        assert_eq!(root.children.len(), 2);
        for (&id, title) in root.children.iter().zip(["房间", "连接详情"]) {
            let ViewNode::Container(group) = &page.nodes[id as usize] else { panic!("missing group") };
            assert!(matches!(&page.nodes[group.children[0] as usize], ViewNode::Text(t) if t.text == title));
            assert!(matches!(&page.nodes[group.children[1] as usize], ViewNode::Container(c) if c.style.background == Some(ThemeToken::Surface)));
        }
    }

    fn configured() -> PageState {
        PageState {
            config: Config {
                native_sha256: Some("configured".into()),
                ..Config::default()
            },
            ..PageState::default()
        }
    }

    #[test]
    fn unavailable_component_exposes_install_as_the_only_action() {
        if option_env!("PAPERCONNECT_NATIVE_SHA256").is_none() {
            let setup = render(&PageState::default());
            assert_eq!(actions(&setup), ["install"]);
            assert!(
                !setup
                    .nodes
                    .iter()
                    .any(|node| matches!(node, ViewNode::Input(_)))
            );
        }
        let state = PageState {
            component_load_failed: true,
            ..configured()
        };
        let repair = render(&state);
        assert_eq!(actions(&repair), ["install"]);
    }

    #[test]
    fn lobby_renders_actions_and_details_in_separate_sections() {
        let mut state = configured();
        let lobby = render(&state);
        assert_lobby_sections(&lobby);
        assert_eq!(
            actions(&lobby),
            [
                "host",
                "paste",
                "join",
                "settings",
                "check-update",
                "diagnostics",
                "nodes",
            ]
        );
        assert!(
            lobby.nodes.iter().any(
                |node| matches!(node, ViewNode::Input(input) if input.action_id == "room-code" && input.style.text_size == TextSizeToken::Small)
            )
        );

        let settings = crate::settings::Settings::from(&state.config).render(&state.config);
        assert!(settings.nodes.iter().any(|n| matches!(n, ViewNode::Text(t) if t.text == "本机设置")));
        assert_eq!(actions(&settings), ["save"]);
        assert!(!actions(&lobby).contains(&"save"));

        state.expanded_details = Some(Section::Diagnostics);
        let diagnostics = render(&state);
        assert_lobby_sections(&diagnostics);
        assert!(actions(&diagnostics).ends_with(&["diagnostics", "detect", "check-nat", "nodes"]));

        state.request = Some(RequestId(1));
        assert_eq!(actions(&render(&state)), ["cancel", "diagnostics", "nodes"]);
        state.request = None;

        state.snapshot.room = Some(Room {
            code: "ROOM".into(),
            is_host: true,
            discovery_port_occupied: true,
            ..Room::default()
        });
        state.expanded_details = Some(Section::Nodes);
        let connected = render(&state);
        assert_lobby_sections(&connected);
        assert_eq!(
            actions(&connected),
            ["copy", "retry", "stop", "diagnostics", "nodes", "refresh"]
        );
    }

    #[test]
    fn room_error_is_visible_next_to_the_retry_action() {
        let mut state = configured();
        state.problem = Some("创建房间失败：未检测到本机局域网世界".into());
        let page = render(&state);
        assert!(page.nodes.iter().any(|n| matches!(n, ViewNode::Text(t) if t.style.color == Some(ThemeToken::Danger) && Some(t.text.as_str()) == state.problem.as_deref())));
        assert_eq!(actions(&page)[0], "host");
    }
}

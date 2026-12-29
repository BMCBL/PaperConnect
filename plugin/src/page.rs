use bmcbl_plugin_api::prelude::*;
use bmcbl_plugin_api::{NativeComponentPanel, NativeComponentStatus};
use bmcbl_plugin_api::{ButtonNode, Container, InputNode, TextNode, TextSizeToken};
use paperconnect_protocol::Room;

use super::details::{self, Section};
use super::{Connection, PageState, Update};

pub(super) const NATIVE_SETUP: &str = "下载联机组件并在 BMCBL 中确认授权后，即可创建或加入房间。";

pub(super) fn render(state: &PageState) -> ViewTree {
    if !state.component_available() {
        return component_setup(state);
    }
    let busy = state.command_pending();
    let has_room = state.snapshot.room.is_some();
    let status = if has_room {
        "已连接"
    } else if busy {
        "处理中"
    } else {
        "未连接"
    };
    let title = if has_room {
        "当前房间"
    } else {
        "好友联机"
    };
    let mut toolbar = row()
        .full_width()
        .gap(10)
        .child(
            page_body()
                .gap(3)
                .child(View::title(title))
                .child(detail(if has_room {
                    "管理当前联机会话"
                } else {
                    "创建自己的房间，或使用好友的联机码。"
                })),
        )
        .child(View::badge_styled(
            status,
            ViewStyle {
                color: Some(if has_room {
                    ThemeToken::Accent
                } else {
                    ThemeToken::SecondaryText
                }),
                text_size: TextSizeToken::Small,
                ..default_style()
            },
        ));
    if has_room && !busy {
        toolbar = toolbar.child(View::secondary_button("断开房间", "stop"));
    }
    if !has_room && !busy {
        toolbar = toolbar.child(View::secondary_button("联机设置", "settings"));
        if let Some(action) = update_action(state) {
            toolbar = toolbar.child(action);
        }
    }
    let mut page = page_body().gap(18).child(toolbar);
    if let Some(problem) = feedback(state) {
        page = page.child(problem);
    }
    if let Some(room) = state.snapshot.room.as_ref() {
        page = page.child(surface([connected(room, busy)]));
    } else if !busy {
        // Dedicated paths, rather than a single long form containing every action.
        // The same left icon, title/subtitle and right command layout is used by
        // BMCBL's settings overview and toolbox list.
        let host = row()
            .full_width()
            .gap(12)
            .child(View::node(icon("users")))
            .child(
                page_body()
                    .gap(4)
                    .child(label("创建房间"))
                    .child(detail("在游戏中打开世界，开启多人游戏与局域网可见。")),
            )
            .child(View::button("创建", "host"));
        let join = page_body()
            .gap(12)
            .child(
                row()
                    .full_width()
                    .gap(12)
                    .child(View::node(icon("network")))
                    .child(
                        page_body()
                            .gap(4)
                            .child(label("加入好友房间"))
                            .child(detail("粘贴或输入好友的联机码（P/ 开头）。")),
                    ),
            )
            .child(join_form(state));
        page = page.child(surface([host.finish_view(), join.finish_view()]));
    }
    if busy {
        page = page.child(pending_action(state));
    }
    page = page.child(
        page_body()
            .gap(8)
            .child(View::title("连接与诊断"))
            .child(surface([session(state, busy), network_nodes(state)])),
    );
    if let Some(recent) = activity(state) {
        page = page.child(
            page_body()
                .gap(8)
                .child(View::title("最近活动"))
                .child(recent),
        );
    }
    page.finish()
}

fn surface(rows: impl IntoIterator<Item = View>) -> View {
    let mut body = page_body().gap(0).background(ThemeToken::Surface);
    for (index, item) in rows.into_iter().enumerate() {
        if index != 0 {
            body = body.child(ViewNode::Separator);
        }
        body = body.child(page_body().padding(14).gap(0).child(item));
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
    use NativeComponentStatus as Status;
    let (status, label, primary) = match &state.update {
        Update::Local { .. } => (Status::Checking, "检查中", None),
        Update::Platform { .. } | Update::Release { .. } => (Status::Checking, "检查中", None),
        Update::Available(component) => (Status::Missing, "可安装", Some(format!("下载并安装 v{}", component.version))),
        Update::Starting { .. } => (Status::Downloading, "下载中", None),
        Update::Installing { .. } => (Status::AwaitingApproval, "下载、校验与授权", None),
        Update::Idle if state.component_load_failed || state.problem.is_some() => (Status::Failed, "需要处理", Some("重试安装".into())),
        Update::Idle => (Status::Missing, "未安装", Some("下载并安装".into())),
    };
    let mut panel = NativeComponentPanel::new("联机原生组件", status, label)
        .description(NATIVE_SETUP);
    if let Some(problem) = &state.problem {
        panel = panel.detail(problem);
    } else if !state.message.is_empty() {
        panel = panel.detail(&state.message);
    }
    if let Some(caption) = primary {
        panel = panel.primary(caption, "install");
    }
    page_body().child(panel.finish()).finish()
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
            placeholder: "P/NNNN-NNNN-SSSS-SSSS".into(),
            action_id: "room-code".into(),
            action_value: None,
            style: ViewStyle {
                text_size: TextSizeToken::Body,
                full_width: true,
                ..default_style()
            },
        }))
        .child(View::secondary_button("粘贴", "paste"))
        .child(View::button("加入", "join"))
}

fn connected(room: &Room, busy: bool) -> View {
    let mut body = page_body().gap(8).child(
        row()
            .full_width()
            .gap(14)
            .child(
                page_body()
                    .gap(4)
                    .child(detail(if room.is_host {
                        "我的联机码"
                    } else {
                        "好友联机码"
                    }))
                    .child(View::title(&room.code)),
            )
            .child(View::button("复制联机码", "copy")),
    );
    if room.discovery_port_occupied {
        let mut recovery = row().full_width().gap(12).child(text(
            "本机发现端口被占用，释放端口后请重试。",
            ThemeToken::Danger,
            false,
            true,
        ));
        if !busy {
            recovery = recovery.child(View::secondary_button("重试发现", "retry"));
        }
        body = body.child(recovery);
    } else {
        body = body.child(detail(if room.is_host {
            "将联机码发给好友，即可邀请对方加入。"
        } else {
            "请在游戏的局域网列表中进入世界。"
        }));
    }
    body.finish_view()
}

fn update_action(state: &PageState) -> Option<View> {
    Some(match &state.update {
        Update::Available(update) => View::secondary_button(format!("更新 v{}", update.version), "install"),
        Update::Idle => View::secondary_button("检查更新", "check-update"),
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
    let mut body = page_body().gap(6);
    for line in recent {
        body = body.child(detail(line));
    }
    Some(body.finish_view())
}

fn session(state: &PageState, _busy: bool) -> View {
    let expanded = state.expanded_details == Some(Section::Diagnostics);
    let room = state.snapshot.room.as_ref();
    let caption = if expanded { "收起诊断" } else { "诊断" };
    let mut body = page_body().gap(8).child(section_header(
        "网络诊断",
        if state.snapshot.nat.is_some() {
            "已有 NAT 检测结果"
        } else {
            "尚未检测 NAT"
        },
        View::secondary_button(caption, "diagnostics"),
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
    let mut body = page_body().gap(8).child(section_header(
        "玩家与节点",
        &count,
        View::secondary_button(caption, "nodes"),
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
        .gap(12)
        .child(View::node(icon(if title == "网络诊断" {
            "activity"
        } else {
            "users"
        })))
        .child(page_body().gap(3).child(label(title)).child(detail(meta)))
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
        let ViewNode::Container(root) = &page.nodes[page.root as usize] else {
            panic!("missing lobby")
        };
        assert_eq!(root.style.direction, LayoutDirection::Column);
        assert!(
            page.nodes
                .iter()
                .any(|node| matches!(node, ViewNode::Text(t) if t.text == "连接与诊断"))
        );
        assert!(
            page.nodes
                .iter()
                .any(|node| matches!(node, ViewNode::Icon(_)))
        );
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
                "settings",
                "check-update",
                "host",
                "paste",
                "join",
                "diagnostics",
                "nodes",
            ]
        );
        assert!(
            lobby.nodes.iter().any(
                |node| matches!(node, ViewNode::Input(input) if input.action_id == "room-code" && input.style.text_size == TextSizeToken::Body)
            )
        );

        let settings = crate::settings::Settings::from(&state.config).render(&state.config);
        assert!(
            settings
                .nodes
                .iter()
                .any(|n| matches!(n, ViewNode::Text(t) if t.text == "本机设置"))
        );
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
            ["stop", "copy", "retry", "diagnostics", "nodes", "refresh"]
        );
    }

    #[test]
    fn lobby_and_active_room_have_disjoint_primary_actions() {
        let mut state = configured();
        let lobby = render(&state);
        assert!(actions(&lobby).contains(&"join"));
        assert!(!actions(&lobby).contains(&"stop"));
        state.snapshot.room = Some(Room {
            code: "P/DEMO-DEMO-1234-1234".into(),
            is_host: true,
            ..Room::default()
        });
        let active = render(&state);
        assert!(actions(&active).contains(&"copy"));
        assert!(actions(&active).contains(&"stop"));
        assert!(!actions(&active).contains(&"join"));
    }
    #[test]
    fn room_error_is_visible_next_to_the_retry_action() {
        let mut state = configured();
        state.problem = Some("创建房间失败：未检测到本机局域网世界".into());
        let page = render(&state);
        assert!(page.nodes.iter().any(|n| matches!(n, ViewNode::Text(t) if t.style.color == Some(ThemeToken::Danger) && Some(t.text.as_str()) == state.problem.as_deref())));
        assert!(actions(&page).contains(&"host"));
    }
}

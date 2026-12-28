use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, VecDeque};

use bmcbl_plugin_api::r#async::Job;
use bmcbl_plugin_api::native::{self, InstanceHandle, ModuleHandle, RequestId};
use bmcbl_plugin_api::prelude::*;
use paperconnect_protocol::{Batch, Command, Event, Peer, Preferences, Snapshot};

mod details;
mod page;
mod room;
mod settings;
mod updates;

use updates::{CheckMode, Update, is_component_load_error};

const PLUGIN: PluginMetadata = plugin_metadata!();

struct PaperConnect;

#[derive(Default)]
struct PageState {
    config: Config,
    connection: Connection,
    pending: Option<Command>,
    submit: Option<Job<RequestId>>,
    read: Option<Job<Vec<u8>>>,
    request: Option<RequestId>,
    cancel_job: Option<Job<()>>,
    early_result: Option<(RequestId, CommandOutcome)>,
    operation: Option<&'static str>,
    update: Update,
    snapshot: Snapshot,
    ports: Option<Vec<u16>>,
    message: String,
    problem: Option<String>,
    activity: VecDeque<String>,
    room_code: String,
    settings: settings::Settings,
    expanded_details: Option<details::Section>,
    component_load_failed: bool,
    sequence: u64,
}

#[derive(Default)]
enum Connection {
    #[default]
    Idle,
    Loading(Job<ModuleHandle>),
    Creating(ModuleHandle, Job<InstanceHandle>),
    Ready(InstanceHandle),
}

enum CommandOutcome {
    Completed,
    Failed(String),
    Cancelled,
}

thread_local! {
    static PAGE: RefCell<PageState> = RefCell::default();
}

impl PageState {
    fn component_available(&self) -> bool {
        matches!(self.connection, Connection::Ready(_))
            || (!self.component_load_failed && self.config.module_digest().is_some())
    }

    fn command_pending(&self) -> bool {
        self.pending.is_some() || self.submit.is_some() || self.request.is_some()
    }

    fn start(&mut self, command: Command) -> PluginResult<()> {
        if self.command_pending() {
            return Err(plugin_error("busy", "正在执行上一条联机命令。"));
        }
        let operation = match &command {
            Command::Host { .. } => "创建房间",
            Command::Join { .. } => "加入房间",
            Command::Stop => "断开联机",
            Command::RetryTransport => "重试本机游戏发现",
            Command::DetectPorts => "检测游戏 UDP 端口",
            Command::CheckNat => "检测 NAT 类型",
            Command::Snapshot => "刷新会话",
        };
        log_info!(module: "session", "PaperConnect {operation}开始");
        match self.connection {
            Connection::Ready(instance) => {
                self.submit = Some(send(instance, &command)?);
            }
            Connection::Idle => {
                let digest = self
                    .config
                    .module_digest()
                    .ok_or_else(|| plugin_error("native-component", page::NATIVE_SETUP))?;
                log_info!(module: "native", "PaperConnect 正在加载原生组件");
                self.connection = Connection::Loading(
                    native::load(digest).map_err(|error| stage_error("加载原生组件", error))?,
                );
                self.pending = Some(command);
            }
            Connection::Loading(_) | Connection::Creating(_, _) => {
                return Err(plugin_error("busy", "联机组件正在启动。"));
            }
        }
        self.operation = Some(operation);
        self.message.clear();
        self.problem = None;
        Ok(())
    }

    fn complete(&mut self, event: &PluginEvent) -> PluginResult<bool> {
        let mut changed = self.advance_update(event);
        let connection = std::mem::take(&mut self.connection);
        self.connection = match connection {
            Connection::Loading(job) if job.is_ready(event) => {
                changed = true;
                let module = match ready(job) {
                    Ok(module) => module,
                    Err(error) => {
                        self.component_load_failed = is_component_load_error(&error);
                        return Err(stage_error("加载原生组件", error));
                    }
                };
                log_info!(module: "native", "PaperConnect 原生组件已加载，正在创建会话");
                Connection::Creating(module, start_instance(module)?)
            }
            Connection::Creating(module, job) if job.is_ready(event) => {
                changed = true;
                let instance = match ready(job) {
                    Ok(instance) => instance,
                    Err(error) => {
                        let _ = native::unload(module);
                        return Err(stage_error("创建原生会话", error));
                    }
                };
                log_info!(module: "native", "PaperConnect 原生会话已就绪");
                Connection::Ready(instance)
            }
            other => other,
        };
        if let Connection::Ready(instance) = self.connection
            && let Some(command) = self.pending.take()
        {
            self.submit = Some(send(instance, &command)?);
        }
        if let Some(job) = self.submit.take_if(|job| job.is_ready(event)) {
            let id = ready(job).map_err(|error| stage_error("提交原生命令", error))?;
            self.request = Some(id);
            log_info!(
                module: "session",
                "PaperConnect {}已提交，请求 #{}",
                self.operation.unwrap_or("同步会话"),
                id.0
            );
            if let Some((id, outcome)) = self.early_result.take() {
                self.finish_command(id.0, outcome);
            }
            changed = true;
        }
        if let Some(job) = self.cancel_job.take_if(|job| job.is_ready(event)) {
            ready(job)?;
            changed = true;
        }
        if let Some(job) = self.read.take_if(|job| job.is_ready(event)) {
            let bytes = ready(job).map_err(|error| stage_error("读取原生事件", error))?;
            if !bytes.is_empty() {
                changed |= self.apply_batch(&bytes)?;
            }
        }
        if let Connection::Ready(instance) = self.connection
            && self.read.is_none()
            && (self.request.is_some() || self.snapshot.room.is_some())
        {
            self.read = Some(native::read_events(instance, 10_000)?);
        }
        Ok(changed)
    }

    fn apply_batch(&mut self, bytes: &[u8]) -> PluginResult<bool> {
        let batch: Batch = serde_json::from_slice(bytes)
            .map_err(|error| plugin_error("native-events", error.to_string()))?;
        let mut gap = batch.gap;
        let mut changed = false;
        let expanded = self.expanded_details == Some(details::Section::Nodes);
        for item in batch.events {
            gap |= self.sequence != 0 && item.sequence != self.sequence.wrapping_add(1);
            self.sequence = item.sequence;
            match item.event {
                Event::Completed { request } => {
                    self.finish_command(request, CommandOutcome::Completed);
                }
                Event::Failed { request, message } => {
                    self.finish_command(request, CommandOutcome::Failed(message));
                }
                Event::Cancelled { request } => {
                    self.finish_command(request, CommandOutcome::Cancelled);
                }
                Event::Ports { ports } => {
                    if self.ports.as_ref() == Some(&ports) {
                        continue;
                    }
                    log_info!(module: "session", "PaperConnect 本机游戏 UDP 端口：{ports:?}");
                    self.ports = Some(ports);
                }
                Event::Snapshot { snapshot } => {
                    if self.snapshot == snapshot {
                        continue;
                    }
                    if self.snapshot.room.is_some() && snapshot.room.is_none() {
                        self.record_activity("已断开联机");
                    }
                    self.snapshot = snapshot;
                }
                Event::RoomChanged { room } => {
                    if self.snapshot.room == room {
                        continue;
                    }
                    if let Some(room) = &room {
                        if self.snapshot.room.is_none() {
                            self.record_activity(if room.is_host {
                                "房间已创建"
                            } else {
                                "已加入房间"
                            });
                            if room.is_host
                                && let Err(error) =
                                    bmcbl_plugin_api::write_clipboard_text(&room.code)
                            {
                                self.report_problem(
                                    "session",
                                    stage_error("复制联机码", error).message,
                                );
                            }
                        }
                    } else {
                        self.record_activity("已断开联机");
                    }
                    self.snapshot.room = room;
                }
                Event::PlayersChanged { joined, left } => {
                    remove_left(&mut self.snapshot.players, &left, String::as_str);
                    self.snapshot.players.extend(joined);
                    if !expanded {
                        continue;
                    }
                }
                Event::PeersChanged { present, left } => {
                    let peers = &mut self.snapshot.peers;
                    let old_count = peers.len();
                    merge_peers(peers, present, &left);
                    // Collapsed panels show the count, never latency or route.
                    // Still merge every update, including replacements/rejoins.
                    if !expanded && old_count == peers.len() {
                        continue;
                    }
                }
                Event::NetworkError { message } => self.report_problem("session", message),
            }
            changed = true;
        }
        if gap && let Connection::Ready(instance) = self.connection {
            log_warn!(module: "session", "PaperConnect 原生事件存在缺口，正在同步会话");
            self.request = None;
            self.submit = Some(send(instance, &Command::Snapshot)?);
        }
        Ok(changed || gap)
    }

    fn record_activity(&mut self, message: impl Into<String>) {
        if self.activity.len() == 8 {
            self.activity.pop_front();
        }
        self.activity.push_back(message.into());
    }

    fn report_problem(&mut self, module: &str, message: String) {
        log_warn!(module: module, "PaperConnect {message}");
        self.record_activity(message.clone());
        self.problem = Some(message);
    }

    fn finish_command(&mut self, request: u64, outcome: CommandOutcome) {
        let id = RequestId(request);
        if request == 0 || self.request == Some(id) {
            self.request = None;
            let operation = self.operation.take().unwrap_or("同步会话");
            match outcome {
                CommandOutcome::Completed => {
                    log_info!(module: "session", "PaperConnect {operation}已完成，请求 #{request}");
                }
                CommandOutcome::Failed(message) => {
                    self.report_problem("session", format!("{operation}失败：{message}"));
                }
                CommandOutcome::Cancelled => {
                    log_info!(module: "session", "PaperConnect {operation}已取消，请求 #{request}");
                    self.message = format!("{operation}已取消。");
                }
            }
        } else if self.submit.is_some() {
            self.early_result = Some((id, outcome));
        }
    }
}

fn remove_left<T>(items: &mut Vec<T>, ids: &[String], key: fn(&T) -> &str) {
    match ids {
        [] => {}
        [id] => items.retain(|item| key(item) != id),
        _ => {
            let left: BTreeSet<_> = ids.iter().map(String::as_str).collect();
            items.retain(|item| !left.contains(key(item)));
        }
    }
}

fn merge_peers(peers: &mut Vec<Peer>, present: Vec<Peer>, left: &[String]) {
    remove_left(peers, left, |peer| &peer.id);
    // Status refreshes usually carry new latency for the same sorted set.
    if peers.len() == present.len()
        && peers.iter().zip(&present).all(|(a, b)| a.id == b.id)
        && peers.windows(2).all(|pair| pair[0].id < pair[1].id)
    {
        *peers = present;
        return;
    }
    // Small changes don't justify a hash table. For bulk updates preserve
    // first matching position, last value wins and append order on rejoin.
    if present.len() <= 4 {
        for peer in present {
            if let Some(current) = peers.iter_mut().find(|p| p.id == peer.id) {
                *current = peer;
            } else {
                peers.push(peer);
            }
        }
    } else {
        let mut index = HashMap::with_capacity(peers.len() + present.len());
        for (i, peer) in peers.iter().enumerate() {
            index.entry(peer.id.clone()).or_insert(i);
        }
        for peer in present {
            if let Some(&i) = index.get(&peer.id) {
                peers[i] = peer;
            } else {
                index.insert(peer.id.clone(), peers.len());
                peers.push(peer);
            }
        }
    }
}

fn stage_error(stage: &str, mut error: PluginError) -> PluginError {
    error.message = format!("{stage}失败（{}）：{}", error.code, error.message);
    error
}

fn start_instance(module: ModuleHandle) -> PluginResult<Job<InstanceHandle>> {
    native::create_instance(module, &[]).map_err(|error| {
        let _ = native::unload(module);
        stage_error("创建原生会话", error)
    })
}

fn ready<T: serde::de::DeserializeOwned>(job: Job<T>) -> PluginResult<T> {
    job.try_take()?
        .ok_or_else(|| plugin_error("native-job", "原生任务尚未完成。"))
}

fn send(instance: InstanceHandle, command: &Command) -> PluginResult<Job<RequestId>> {
    let bytes =
        serde_json::to_vec(command).map_err(|error| plugin_error("command", error.to_string()))?;
    native::submit_command(instance, &bytes).map_err(|error| stage_error("提交原生命令", error))
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Config {
    native_version: Option<String>,
    native_sha256: Option<String>,
    player_name: String,
    bootstrap_peers: String,
    game_port: u16,
    disable_p2p: bool,
}

fn config() -> Config {
    read_config()
        .ok()
        .and_then(|value| toml::from_str(&value).ok())
        .unwrap_or_default()
}

impl Config {
    fn module_digest(&self) -> Option<&str> {
        self.native_sha256
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or(option_env!("PAPERCONNECT_NATIVE_SHA256"))
    }

    fn preferences(&self) -> Preferences {
        Preferences {
            player: self.player_name.clone(),
            peers: self
                .bootstrap_peers
                .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';'))
                .filter(|peer| !peer.is_empty())
                .map(str::to_owned)
                .collect(),
            game_port: (self.game_port >= 1025).then_some(self.game_port),
            disable_p2p: self.disable_p2p,
        }
    }
}

impl PageState {
    fn dispatch(&mut self, event: &PluginEvent) -> PluginResult<bool> {
        if matches!(event.global_event(), Some(("config-changed", _))) {
            let latest = config();
            if self.config.module_digest() != latest.module_digest() {
                self.component_load_failed = false;
            }
            self.config = latest;
            return Ok(true);
        }
        let PluginEventKind::Action(action) = &event.kind else {
            return self.complete(event);
        };
        let id = action.action_id.as_str();
        let value = action.value.as_deref().unwrap_or_default();
        let active = self.command_pending();
        if !active
            && matches!(
                id,
                "host"
                    | "join"
                    | "room-code-submit"
                    | "paste"
                    | "copy"
                    | "install"
                    | "check-update"
            )
        {
            self.problem = None;
            self.message.clear();
        }
        match id {
            "room-code" => {
                value.clone_into(&mut self.room_code);
                return Ok(false);
            }
            "host" => {
                let code =
                    room::generate_room().map_err(|e| plugin_error("room-code", e.to_string()))?;
                self.start(Command::Host {
                    code,
                    preferences: self.config.preferences(),
                })?;
            }
            "join" | "room-code-submit" => {
                if let Some(text) = &action.value {
                    self.room_code.clone_from(text);
                }
                let code = room::room_from_code(&self.room_code)
                    .map_err(|e| plugin_error("room-code", e))?;
                self.start(Command::Join {
                    code,
                    preferences: self.config.preferences(),
                })?;
            }
            "paste" => {
                let code = bmcbl_plugin_api::read_clipboard_text()?
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| plugin_error("room-code", "剪贴板没有联机码。"))?;
                self.room_code = code.trim().replace(['\n', '\r'], " ");
            }
            "copy" => {
                if let Some(room) = &self.snapshot.room {
                    bmcbl_plugin_api::write_clipboard_text(&room.code)?;
                    self.message = "联机码已复制。".into();
                }
            }
            "detect" => self.start(Command::DetectPorts)?,
            "check-nat" => self.start(Command::CheckNat)?,
            "stop" => self.start(Command::Stop)?,
            "retry" => self.start(Command::RetryTransport)?,
            "refresh" => self.start(Command::Snapshot)?,
            "settings" => {
                self.settings = settings::Settings::from(&self.config);
                open_dialog(settings::PAGE_ID, "联机设置", 500, 452)?;
            }
            "diagnostics" | "nodes" => {
                use details::Section::{Diagnostics, Nodes};
                let section = if id == "diagnostics" {
                    Diagnostics
                } else {
                    Nodes
                };
                self.expanded_details = (self.expanded_details != Some(section)).then_some(section);
            }
            "cancel" if self.cancel_job.is_none() => {
                if let (Connection::Ready(instance), Some(request)) =
                    (&self.connection, self.request)
                {
                    self.cancel_job = Some(native::cancel_command(*instance, request)?);
                }
            }
            "install" if !active && self.snapshot.room.is_none() => self.install_native()?,
            "check-update" if !active && self.snapshot.room.is_none() => {
                self.check_native_update(CheckMode::Manual)?
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[bmcbl_plugin]
impl Plugin for PaperConnect {
    fn init(_context: PluginContext) -> PluginResult<Vec<Registration>> {
        PAGE.with_borrow_mut(|state| {
            state.config = config();
            state.check_native_on_startup();
        });
        Ok(registrations! {
            page "main", title = "创建或加入好友房间", tool = Tool::new("联机大厅").icon("users").order(100);
            page settings::PAGE_ID, title = "联机设置";
            subscribe "config-changed";
        })
    }

    fn handle_event(event: PluginEvent) -> PluginResult<()> {
        let page = PAGE.with_borrow_mut(|state| {
            if event.page_id.as_deref() == Some(settings::PAGE_ID)
                && let PluginEventKind::Action(action) = &event.kind
            {
                return state
                    .settings
                    .handle_action(action, &mut state.config)
                    .then_some(settings::PAGE_ID);
            }
            let changed = state.dispatch(&event).unwrap_or_else(|error| {
                if !matches!(state.connection, Connection::Ready(..)) {
                    state.pending = None;
                }
                if !state.command_pending() {
                    state.operation = None;
                }
                state.report_problem("session", error.message);
                true
            });
            changed.then_some("main")
        });
        if let Some(page) = page {
            invalidate_page(page)?;
        }
        Ok(())
    }

    fn render_page(request: PageRenderRequest) -> PluginResult<ViewTree> {
        Ok(PAGE.with_borrow(|state| match request.page_id.as_str() {
            settings::PAGE_ID => state.settings.render(&state.config),
            _ => page::render(state),
        }))
    }
}

fn open_dialog(page: &str, title: &str, width: u32, height: u32) -> PluginResult<()> {
    invalidate_page(page)?;
    PLUGIN
        .modal(page)
        .title(title)
        .size(width, height)
        .open(PLUGIN)
}

#[cfg(test)]
mod tests {
    use super::*;
    use paperconnect_protocol::SequencedEvent;

    fn peer(i: usize, latency: u64) -> Peer {
        Peer {
            id: format!("peer-{i:03}"),
            hostname: format!("host{i}"),
            latency_ms: Some(latency),
            protocol: None,
            relay: None,
        }
    }

    #[test]
    fn bulk_replacements_and_rejoins_preserve_original_order_and_last_value() {
        let mut got = (0..128).map(|i| peer(i, 1)).collect::<Vec<_>>();
        let mut expected = got.clone();
        for turn in 0..100 {
            let present = (0..[128, 1, 3, 64, 0, 5][turn % 6])
                .map(|i| {
                    peer(
                        if turn == 0 { i } else { (i * 26 + turn) % 130 },
                        (i + turn) as u64,
                    )
                })
                .collect::<Vec<_>>();
            let left = (0..turn % 4)
                .map(|i| peer(i + turn, 0).id)
                .collect::<Vec<_>>();
            expected.retain(|p| !left.contains(&p.id));
            for update in &present {
                if let Some(existing) = expected.iter_mut().find(|p| p.id == update.id) {
                    *existing = update.clone();
                } else {
                    expected.push(update.clone());
                }
            }
            merge_peers(&mut got, present, &left);
            assert_eq!(got, expected, "turn {turn}");
        }
    }

    #[test]
    fn hidden_deltas_stay_current_without_suppressing_count_or_expanded_updates() {
        let mut state = PageState::default();
        let events = |i, n| {
            serde_json::to_vec(&Batch {
                gap: false,
                events: vec![SequencedEvent {
                    sequence: i,
                    event: Event::PeersChanged {
                        present: (0..n).map(|idx| peer(idx, i)).collect(),
                        left: vec![],
                    },
                }],
            })
            .unwrap()
        };
        assert!(state.apply_batch(&events(1, 8)).unwrap());
        assert!(!state.apply_batch(&events(2, 8)).unwrap());
        assert_eq!(state.snapshot.peers[5].latency_ms, Some(2));
        assert!(state.apply_batch(&events(3, 10)).unwrap());
        state.expanded_details = Some(details::Section::Nodes);
        assert!(state.apply_batch(&events(4, 10)).unwrap());
        assert_eq!(state.snapshot.peers[5].latency_ms, Some(4));
        assert!(state.apply_batch(b"invalid").is_err());
        assert_eq!(state.sequence, 4);
    }
}

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

use chrono::Utc;
use dashmap::DashMap;
use tokio::sync::{Mutex as AsyncMutex, Notify, OwnedMutexGuard, broadcast, mpsc, watch};
use uuid::Uuid;

use crate::{
    app::agent_executor::{AgentRunEvent, AgentRunPhase},
    domain::{AgentRun, AgentRunStatus},
    error::{AppError, AppResult},
};

const RUN_EVENT_BUFFER: usize = 512;
const MAX_REPLAY_EVENTS: usize = 16_384;
const MAX_REPLAY_BYTES: usize = 8 * 1024 * 1024;
const FINISHED_REPLAY_BUDGET: usize = 64 * 1024 * 1024;
const MAX_RETAINED_FINISHED_RUNS: usize = 64;
const FINISHED_RUN_RETENTION_MINUTES: i64 = 10;
const CANCEL_WAIT_TIMEOUT: Duration = Duration::from_secs(30);
const STEER_QUEUE_CAPACITY: usize = 32;

#[derive(Debug, Clone)]
pub struct SequencedRunEvent {
    pub sequence: u64,
    pub event: AgentRunEvent,
    payload_bytes: usize,
}

struct RunState {
    info: AgentRun,
    events: VecDeque<Arc<SequencedRunEvent>>,
    event_bytes: usize,
}

struct RunRecord {
    state: Mutex<RunState>,
    events: broadcast::Sender<Arc<SequencedRunEvent>>,
    cancel: watch::Sender<bool>,
    steer: Arc<AsyncMutex<mpsc::Sender<SteerMessage>>>,
    finished: Notify,
}

impl RunRecord {
    fn cancel(&self) {
        if !self.state.lock().unwrap().info.status.is_terminal() {
            let _ = self.cancel.send(true);
        }
    }

    async fn wait_for_terminal(&self) -> AgentRun {
        loop {
            // Register before inspecting status so a concurrent finish cannot be missed.
            let notified = self.finished.notified();
            {
                let state = self.state.lock().unwrap();
                if state.info.status.is_terminal() {
                    return state.info.clone();
                }
            }
            notified.await;
        }
    }
}

pub struct RunRegistration {
    pub info: AgentRun,
    pub cancel: watch::Receiver<bool>,
    steer: Option<SteerReceiver>,
    _guard: OwnedMutexGuard<()>,
}

#[derive(Debug, Clone)]
pub struct SteerMessage {
    pub message: crate::domain::ChatMessage,
    pub llm_attachments: Vec<crate::domain::ImageAttachment>,
}

/// Admission and the final empty-queue check share one gate. A guidance
/// request commits its message before releasing this gate to the executor.
pub struct SteerReceiver {
    receiver: mpsc::Receiver<SteerMessage>,
    sender: Arc<AsyncMutex<mpsc::Sender<SteerMessage>>>,
}

impl SteerReceiver {
    pub fn try_recv(&mut self) -> Result<SteerMessage, mpsc::error::TryRecvError> {
        self.receiver.try_recv()
    }

    pub async fn finish_if_empty(&mut self) -> bool {
        let _gate = self.sender.lock().await;
        if !self.receiver.is_empty() {
            return false;
        }
        self.receiver.close();
        true
    }

    pub async fn close(&mut self) {
        let _gate = self.sender.lock().await;
        self.receiver.close();
    }
}

pub struct RunSubscription {
    pub replay: Vec<Arc<SequencedRunEvent>>,
    pub receiver: broadcast::Receiver<Arc<SequencedRunEvent>>,
    pub terminal: bool,
}

pub struct RunManager {
    conversation_locks: DashMap<Uuid, Arc<AsyncMutex<()>>>,
    runs: DashMap<Uuid, Arc<RunRecord>>,
    active_by_conversation: DashMap<Uuid, Uuid>,
}

impl RunManager {
    pub fn new() -> Self {
        Self {
            conversation_locks: DashMap::new(),
            runs: DashMap::new(),
            active_by_conversation: DashMap::new(),
        }
    }

    pub fn try_start(&self, conversation_id: Uuid) -> AppResult<OwnedMutexGuard<()>> {
        self.cleanup();
        let lock = self
            .conversation_locks
            .entry(conversation_id)
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone();
        lock.try_lock_owned().map_err(|_| {
            AppError::Conflict("a run is already active for this conversation".to_string())
        })
    }

    pub fn create(&self, conversation_id: Uuid) -> AppResult<RunRegistration> {
        let guard = self.try_start(conversation_id)?;
        let id = Uuid::new_v4();
        let info = AgentRun {
            agent_id: None,
            id,
            conversation_id,
            user_message_id: None,
            status: AgentRunStatus::Running,
            phase: Some("waiting_for_model".to_string()),
            latest_sequence: 0,
            error: None,
            created_at: Utc::now(),
            finished_at: None,
        };
        let (event_sender, _) = broadcast::channel(RUN_EVENT_BUFFER);
        let (cancel_sender, cancel_receiver) = watch::channel(false);
        let (steer_sender, steer_receiver) = mpsc::channel(STEER_QUEUE_CAPACITY);
        let steer_sender = Arc::new(AsyncMutex::new(steer_sender));
        self.runs.insert(
            id,
            Arc::new(RunRecord {
                state: Mutex::new(RunState {
                    info: info.clone(),
                    events: VecDeque::new(),
                    event_bytes: 0,
                }),
                events: event_sender,
                cancel: cancel_sender,
                steer: steer_sender.clone(),
                finished: Notify::new(),
            }),
        );
        self.active_by_conversation.insert(conversation_id, id);
        Ok(RunRegistration {
            info,
            cancel: cancel_receiver,
            steer: Some(SteerReceiver {
                receiver: steer_receiver,
                sender: steer_sender,
            }),
            _guard: guard,
        })
    }

    pub fn take_steer_receiver(&self, registration: &mut RunRegistration) -> SteerReceiver {
        registration
            .steer
            .take()
            .expect("run steer receiver can only be taken once")
    }

    fn record(&self, run_id: Uuid) -> AppResult<Arc<RunRecord>> {
        self.runs
            .get(&run_id)
            .map(|entry| entry.clone())
            .ok_or(AppError::NotFound)
    }

    pub async fn steer(
        &self,
        run_id: Uuid,
        message: SteerMessage,
        persist: impl std::future::Future<Output = AppResult<()>>,
    ) -> AppResult<()> {
        let record = self.record(run_id)?;
        let sender = record.steer.lock().await;
        if record.state.lock().unwrap().info.status.is_terminal() {
            return Err(AppError::Conflict(
                "the run has already finished".to_string(),
            ));
        }
        let permit = sender.try_reserve().map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => {
                AppError::Conflict("the run guidance queue is full".to_string())
            }
            mpsc::error::TrySendError::Closed(_) => {
                AppError::Conflict("the run is no longer accepting guidance".to_string())
            }
        })?;
        persist.await?;
        permit.send(message);
        Ok(())
    }

    pub fn set_responder(&self, run_id: Uuid, agent_id: Uuid) {
        if let Some(record) = self.runs.get(&run_id) {
            record.state.lock().unwrap().info.agent_id = Some(agent_id);
        }
    }

    pub fn set_user_message(&self, run_id: Uuid, message_id: Uuid) {
        if let Some(record) = self.runs.get(&run_id) {
            record.state.lock().unwrap().info.user_message_id = Some(message_id);
        }
    }

    pub fn record_event(&self, run_id: Uuid, mut event: AgentRunEvent) {
        let Ok(record) = self.record(run_id) else {
            return;
        };
        // The persisted message owns model-only state. It is never sent via SSE.
        if let AgentRunEvent::User(message) | AgentRunEvent::Assistant(message) = &mut event {
            message.openai_response_items = Vec::new();
        }
        let payload_bytes = run_event_size(&event);
        let mut state = record.state.lock().unwrap();
        state.info.latest_sequence += 1;
        if let AgentRunEvent::Phase { phase, .. } = &event {
            state.info.phase = Some(phase_name(*phase).to_string());
        }
        let sequenced = Arc::new(SequencedRunEvent {
            sequence: state.info.latest_sequence,
            event,
            payload_bytes,
        });
        state.event_bytes += payload_bytes;
        state.events.push_back(sequenced.clone());
        trim_replay_events(&mut state);
        // Assign sequence, publish and take subscription snapshots under the same lock.
        let _ = record.events.send(sequenced);
    }

    pub fn finish(&self, run_id: Uuid, status: AgentRunStatus, error: Option<String>) {
        let Ok(record) = self.record(run_id) else {
            return;
        };
        let conversation_id = {
            let mut state = record.state.lock().unwrap();
            state.info.status = status;
            state.info.phase = None;
            state.info.error = error;
            state.info.finished_at = Some(Utc::now());
            state.info.conversation_id
        };
        self.active_by_conversation
            .remove_if(&conversation_id, |_, active_id| *active_id == run_id);
        record.finished.notify_waiters();
        self.cleanup();
    }

    pub fn get(&self, run_id: Uuid) -> AppResult<AgentRun> {
        self.runs
            .get(&run_id)
            .map(|record| record.state.lock().unwrap().info.clone())
            .ok_or(AppError::NotFound)
    }

    pub fn active_for_conversation(&self, conversation_id: Uuid) -> Option<AgentRun> {
        let run_id = *self.active_by_conversation.get(&conversation_id)?;
        self.get(run_id).ok()
    }

    pub fn active_for_conversations(&self, conversation_ids: &[Uuid]) -> Vec<AgentRun> {
        conversation_ids
            .iter()
            .filter_map(|conversation_id| self.active_for_conversation(*conversation_id))
            .collect()
    }

    pub fn subscribe(&self, run_id: Uuid, after: u64) -> AppResult<RunSubscription> {
        let record = self.record(run_id)?;
        let state = record.state.lock().unwrap();
        let first = state
            .events
            .partition_point(|event| event.sequence <= after);
        Ok(RunSubscription {
            replay: state.events.range(first..).cloned().collect(),
            receiver: record.events.subscribe(),
            terminal: state.info.status.is_terminal(),
        })
    }

    pub async fn cancel_and_wait(&self, run_id: Uuid) -> AppResult<AgentRun> {
        let record = self.record(run_id)?;
        record.cancel();
        tokio::time::timeout(CANCEL_WAIT_TIMEOUT, record.wait_for_terminal())
            .await
            .map_err(|_| AppError::Process("timed out waiting for run cancellation".to_string()))
    }

    pub async fn wait_for_terminal(&self, run_id: Uuid) -> AppResult<AgentRun> {
        Ok(self.record(run_id)?.wait_for_terminal().await)
    }

    pub async fn cancel_conversation_and_wait(&self, conversation_id: Uuid) -> AppResult<()> {
        let Some(run_id) = self
            .active_by_conversation
            .get(&conversation_id)
            .map(|entry| *entry)
        else {
            return Ok(());
        };
        self.cancel_and_wait(run_id).await?;
        Ok(())
    }

    pub async fn cancel_all_and_wait(&self) -> AppResult<()> {
        // Signal everyone before waiting. Shutdown has one deadline, regardless
        // of how many runs need to stop or whether one of them is stuck.
        let records: Vec<_> = self
            .active_by_conversation
            .iter()
            .filter_map(|entry| self.record(*entry.value()).ok())
            .collect();
        for record in &records {
            record.cancel();
        }
        tokio::time::timeout(CANCEL_WAIT_TIMEOUT, async {
            for record in records {
                record.wait_for_terminal().await;
            }
        })
        .await
        .map_err(|_| AppError::Process("timed out waiting for run cancellation".to_string()))
    }

    fn cleanup(&self) {
        self.cleanup_finished_runs(FINISHED_REPLAY_BUDGET);
        self.conversation_locks.retain(|conversation_id, lock| {
            self.active_by_conversation.contains_key(conversation_id) || Arc::strong_count(lock) > 1
        });
    }

    fn cleanup_finished_runs(&self, mut remaining: usize) {
        let cutoff = Utc::now() - chrono::Duration::minutes(FINISHED_RUN_RETENTION_MINUTES);
        let mut finished = self
            .runs
            .iter()
            .filter_map(|entry| {
                let state = entry.state.lock().ok()?;
                state
                    .info
                    .finished_at
                    .map(|finished_at| (*entry.key(), finished_at))
            })
            .collect::<Vec<_>>();

        finished.sort_unstable_by_key(|(_, time)| std::cmp::Reverse(*time));
        for (index, (id, time)) in finished.into_iter().enumerate() {
            if time < cutoff || index >= MAX_RETAINED_FINISHED_RUNS {
                self.runs.remove(&id);
                continue;
            }
            // Preserve terminal status for polling even after old payloads expire.
            if let Some(record) = self.runs.get(&id) {
                let mut state = record.state.lock().unwrap();
                let bytes = state.event_bytes + state.events.len() * size_of::<SequencedRunEvent>();
                if bytes <= remaining {
                    remaining -= bytes;
                } else {
                    // A reconnect must still be able to observe completion.
                    let terminal = state.events.pop_back().filter(|last| {
                        matches!(
                            last.event,
                            AgentRunEvent::Done
                                | AgentRunEvent::Cancelled
                                | AgentRunEvent::Error(_)
                        )
                    });
                    state.event_bytes = terminal.as_ref().map_or(0, |last| last.payload_bytes);
                    state.events = terminal.into_iter().collect();
                    remaining = 0;
                }
            }
        }
    }
}

fn trim_replay_events(state: &mut RunState) {
    while state.events.len() > MAX_REPLAY_EVENTS || state.event_bytes > MAX_REPLAY_BYTES {
        let Some(event) = state.events.pop_front() else {
            break;
        };
        state.event_bytes -= event.payload_bytes;
    }
}

fn run_event_size(event: &AgentRunEvent) -> usize {
    match event {
        AgentRunEvent::User(message) | AgentRunEvent::Assistant(message) => {
            use crate::domain::ImageSource;
            let attachments = message
                .attachments
                .iter()
                .map(|image| {
                    image.id.len()
                        + image.name.len()
                        + image.media_type.len()
                        + match &image.source {
                            ImageSource::Base64 { data } => data.len(),
                            ImageSource::Local { path } => path.len(),
                            ImageSource::Url { url } => url.len(),
                        }
                })
                .sum::<usize>();
            attachments
                + message.content.len()
                + message.reasoning_content.as_ref().map_or(0, String::len)
                + message.tool_calls.as_ref().map_or(0, estimate_json_bytes)
                + message.tool_call_id.as_ref().map_or(0, String::len)
                + message
                    .usage
                    .as_ref()
                    .map_or(0, |usage| usage.model_id.len())
                + message
                    .shortcut_actions
                    .iter()
                    .map(|action| action.name.len() + action.id.len())
                    .sum::<usize>()
        }
        AgentRunEvent::Usage(usage) => usage.model_id.len(),
        AgentRunEvent::ContextCompacted(_) => 0,
        AgentRunEvent::Delta(delta)
        | AgentRunEvent::ReasoningDelta(delta)
        | AgentRunEvent::Error(delta) => delta.len(),
        AgentRunEvent::ToolCall {
            call_id,
            name,
            arguments,
            ..
        } => call_id.len() + name.len() + estimate_json_bytes(arguments),
        AgentRunEvent::ToolCallStarted { call_id, name, .. } => call_id.len() + name.len(),
        AgentRunEvent::ToolCallArgsDelta { call_id, arguments } => call_id.len() + arguments.len(),
        AgentRunEvent::ToolResult { call_id, result } => call_id.len() + tool_result_size(result),
        AgentRunEvent::ApprovalRequired {
            call_id,
            command,
            approval_id,
            cwd,
            justification,
            runtime,
            permission,
            ..
        } => {
            call_id.len()
                + runtime.len()
                + permission.len()
                + command.len()
                + approval_id.len()
                + cwd.as_deref().map_or(0, str::len)
                + justification.as_deref().map_or(0, str::len)
        }
        AgentRunEvent::Phase { call_id, .. } => call_id.as_deref().map_or(0, str::len),
        AgentRunEvent::Retry { reason, .. } => reason.len(),
        AgentRunEvent::PlanModeInteraction { call_id, arguments } => {
            call_id.len() + estimate_json_bytes(arguments)
        }
        AgentRunEvent::Done | AgentRunEvent::Cancelled => 0,
    }
}

/// Approximate serialized size without allocating; the replay budget only
/// needs a rough byte count, not the exact JSON length.
fn estimate_json_bytes(value: &serde_json::Value) -> usize {
    use serde_json::Value;
    match value {
        Value::Null => 4,
        Value::Bool(_) => 5,
        Value::Number(_) => 12,
        Value::String(text) => text.len() + 2,
        Value::Array(values) => 2 + values.iter().map(estimate_json_bytes).sum::<usize>(),
        Value::Object(map) => {
            2 + map
                .iter()
                .map(|(key, value)| key.len() + 4 + estimate_json_bytes(value))
                .sum::<usize>()
        }
    }
}

fn tool_result_size(result: &crate::domain::ToolResult) -> usize {
    use crate::domain::ToolResult;
    const FIXED_OVERHEAD: usize = 64;
    FIXED_OVERHEAD
        + match result {
            ToolResult::Completed {
                stdout,
                stderr,
                runtime,
                cwd,
                structured_content,
                ..
            } => {
                stdout.len()
                    + stderr.len()
                    + runtime.as_deref().map_or(0, str::len)
                    + cwd.as_ref().map_or(0, String::len)
                    + structured_content.as_ref().map_or(0, estimate_json_bytes)
            }
            ToolResult::Running {
                process_id,
                message,
                stdout,
                stderr,
                runtime,
                cwd,
                ..
            } => {
                process_id.len()
                    + message.len()
                    + stdout.len()
                    + stderr.len()
                    + cwd.as_ref().map_or(0, String::len)
                    + runtime.as_deref().map_or(0, str::len)
            }
            ToolResult::Blocked {
                reason,
                code,
                details,
            } => {
                reason.len()
                    + code.as_ref().map_or(0, String::len)
                    + details.as_ref().map_or(0, estimate_json_bytes)
            }
            ToolResult::Rejected { reason } | ToolResult::Interrupted { reason } => reason.len(),
            ToolResult::PendingApproval {
                command,
                approval_id,
            } => command.len() + approval_id.len(),
            ToolResult::Error { message } => message.len(),
        }
}

fn phase_name(phase: AgentRunPhase) -> &'static str {
    match phase {
        AgentRunPhase::WaitingForModel => "waiting_for_model",
        AgentRunPhase::CompactingContext => "compacting_context",
        AgentRunPhase::ExecutingTool => "executing_tool",
        AgentRunPhase::WaitingForApproval => "waiting_for_approval",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guidance() -> SteerMessage {
        SteerMessage {
            message: serde_json::from_value(serde_json::json!({
                "id": Uuid::new_v4(), "agent_id": Uuid::new_v4(),
                "conversation_id": Uuid::new_v4(), "role": "user", "content": "guidance",
                "created_at": Utc::now(),
            }))
            .unwrap(),
            llm_attachments: Vec::new(),
        }
    }

    #[tokio::test]
    async fn final_queue_check_waits_for_admitted_guidance_to_commit() {
        let manager = Arc::new(RunManager::new());
        let mut registration = manager.create(Uuid::new_v4()).unwrap();
        let run_id = registration.info.id;
        let mut receiver = manager.take_steer_receiver(&mut registration);
        let (started, ready) = tokio::sync::oneshot::channel();
        let (release, wait) = tokio::sync::oneshot::channel();
        let writer = manager.clone();
        let admission = tokio::spawn(async move {
            writer
                .steer(run_id, guidance(), async {
                    started.send(()).unwrap();
                    wait.await.unwrap();
                    Ok(())
                })
                .await
        });
        ready.await.unwrap();
        let finishing = tokio::spawn(async move {
            let finished = receiver.finish_if_empty().await;
            (finished, receiver)
        });
        tokio::task::yield_now().await;
        assert!(!finishing.is_finished());
        release.send(()).unwrap();
        admission.await.unwrap().unwrap();
        let (finished, mut receiver) = finishing.await.unwrap();
        assert!(
            !finished,
            "a committed message must be consumed before finishing"
        );
        assert_eq!(receiver.try_recv().unwrap().message.content, "guidance");
        assert!(receiver.finish_if_empty().await);
        assert!(
            manager
                .steer(run_id, guidance(), async {
                    panic!("closed admission must not persist")
                })
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn failed_guidance_persistence_does_not_publish_or_reserve_capacity() {
        let manager = RunManager::new();
        let mut registration = manager.create(Uuid::new_v4()).unwrap();
        let mut receiver = manager.take_steer_receiver(&mut registration);
        assert!(
            manager
                .steer(registration.info.id, guidance(), async {
                    Err(AppError::Database("test failure".into()))
                })
                .await
                .is_err()
        );
        assert!(receiver.try_recv().is_err());
        assert!(receiver.finish_if_empty().await);
    }

    #[test]
    fn rejects_concurrent_runs_for_the_same_conversation() {
        let manager = RunManager::new();
        let conversation_id = Uuid::new_v4();
        let first = manager.create(conversation_id).unwrap();
        assert!(manager.create(conversation_id).is_err());
        manager.finish(first.info.id, AgentRunStatus::Completed, None);
        drop(first);
        assert!(manager.create(conversation_id).is_ok());
    }

    #[test]
    fn conversation_lock_does_not_create_an_active_run() {
        let manager = RunManager::new();
        let conversation_id = Uuid::new_v4();
        let lock = manager.try_start(conversation_id).unwrap();
        assert!(manager.active_for_conversation(conversation_id).is_none());
        drop(lock);
        assert!(manager.create(conversation_id).is_ok());
    }

    #[test]
    fn replays_events_after_requested_sequence() {
        let manager = RunManager::new();
        let registration = manager.create(Uuid::new_v4()).unwrap();
        manager.record_event(
            registration.info.id,
            AgentRunEvent::Delta("one".to_string()),
        );
        manager.record_event(
            registration.info.id,
            AgentRunEvent::Delta("two".to_string()),
        );
        let subscription = manager.subscribe(registration.info.id, 1).unwrap();
        assert_eq!(subscription.replay.len(), 1);
        assert_eq!(subscription.replay[0].sequence, 2);
        assert!(matches!(
            &subscription.replay[0].event,
            AgentRunEvent::Delta(delta) if delta == "two"
        ));
    }

    #[test]
    fn subscribers_share_payloads_and_receive_each_sequence_once() {
        let manager = RunManager::new();
        let run = manager.create(Uuid::new_v4()).unwrap();
        let mut live = manager.subscribe(run.info.id, 0).unwrap();
        manager.record_event(run.info.id, AgentRunEvent::Delta("hello".into()));
        let mut resumed = manager.subscribe(run.info.id, 0).unwrap();
        assert!(Arc::ptr_eq(
            &live.receiver.try_recv().unwrap(),
            &resumed.replay[0]
        ));
        manager.record_event(run.info.id, AgentRunEvent::Done);
        assert_eq!(resumed.receiver.try_recv().unwrap().sequence, 2);
    }

    #[tokio::test]
    async fn shutdown_signals_every_run_before_waiting() {
        let manager = RunManager::new();
        let mut first = manager.create(Uuid::new_v4()).unwrap();
        let mut second = manager.create(Uuid::new_v4()).unwrap();
        let shutdown = async {
            first.cancel.changed().await.unwrap();
            second.cancel.changed().await.unwrap();
            manager.finish(first.info.id, AgentRunStatus::Cancelled, None);
            manager.finish(second.info.id, AgentRunStatus::Cancelled, None);
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(manager.cancel_all_and_wait(), shutdown)
        })
        .await
        .unwrap();
        result.unwrap();
    }

    #[test]
    fn replay_budget_includes_images_and_keeps_finished_status() {
        let manager = RunManager::new();
        let run = manager.create(Uuid::new_v4()).unwrap();
        let id = run.info.id;
        let mut message = guidance().message;
        message.reasoning_content = Some("r".repeat(100));
        message.attachments.push(crate::domain::ImageAttachment {
            id: "img".into(),
            name: "test.png".into(),
            media_type: "image/png".into(),
            is_mask: false,
            source: crate::domain::ImageSource::Base64 {
                data: "a".repeat(4096),
            },
        });
        manager.record_event(id, AgentRunEvent::User(message));
        manager.cleanup_finished_runs(1);
        let snapshot = manager.subscribe(id, 0).unwrap();
        assert!(snapshot.replay[0].payload_bytes >= 4196);
        manager.record_event(id, AgentRunEvent::Done);
        manager.finish(id, AgentRunStatus::Completed, None);
        manager.cleanup_finished_runs(1);
        assert_eq!(manager.get(id).unwrap().status, AgentRunStatus::Completed);
        let after = manager.subscribe(id, 0).unwrap();
        assert!(after.terminal);
        assert_eq!(after.replay.len(), 1);
        assert_eq!(after.replay[0].sequence, 2);
    }

    #[test]
    fn bounds_replay_history() {
        let manager = RunManager::new();
        let registration = manager.create(Uuid::new_v4()).unwrap();
        for iteration in 0..(MAX_REPLAY_EVENTS + 10) {
            manager.record_event(
                registration.info.id,
                AgentRunEvent::Phase {
                    phase: AgentRunPhase::WaitingForModel,
                    iteration,
                    call_id: None,
                },
            );
        }
        let subscription = manager.subscribe(registration.info.id, 0).unwrap();
        assert_eq!(subscription.replay.len(), MAX_REPLAY_EVENTS);
        assert!(subscription.replay[0].sequence > 1);
    }

    #[test]
    fn evicts_old_finished_runs_and_idle_conversation_locks() {
        let manager = RunManager::new();
        let first_conversation_id = Uuid::new_v4();
        for index in 0..(MAX_RETAINED_FINISHED_RUNS + 2) {
            let conversation_id = if index == 0 {
                first_conversation_id
            } else {
                Uuid::new_v4()
            };
            let registration = manager.create(conversation_id).unwrap();
            manager.finish(registration.info.id, AgentRunStatus::Completed, None);
            drop(registration);
        }
        manager.cleanup();
        assert!(manager.runs.len() <= MAX_RETAINED_FINISHED_RUNS);
        assert!(
            !manager
                .conversation_locks
                .contains_key(&first_conversation_id)
        );
    }

    #[tokio::test]
    async fn cancellation_notifies_the_background_run() {
        let manager = RunManager::new();
        let mut registration = manager.create(Uuid::new_v4()).unwrap();
        manager.record(registration.info.id).unwrap().cancel();
        registration.cancel.changed().await.unwrap();
        assert!(*registration.cancel.borrow());
    }
}

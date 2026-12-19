use async_trait::async_trait;
use cleanmyagent::agents::{AdapterError, AdapterListResult, AgentAdapter, DeleteError};
use cleanmyagent::cleanup::CleanupService;
use cleanmyagent::model::{
    Activity, AgentKind, CleanupStatus, DeleteSupport, DeletionScope, SessionKey, SessionRecord,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
enum DeleteBehavior {
    Remove,
    OkButStillPresent,
    Failed(String),
    Unsupported(String),
}

struct MockState {
    current: Vec<SessionRecord>,
    list_calls: usize,
    delete_calls: Vec<String>,
    behaviors: HashMap<String, DeleteBehavior>,
    fail_first_list: bool,
    fail_relist: bool,
}

struct MockAdapter {
    agent: AgentKind,
    state: Arc<Mutex<MockState>>,
}

impl MockAdapter {
    fn new(agent: AgentKind, sessions: Vec<SessionRecord>) -> (Arc<Self>, Arc<Mutex<MockState>>) {
        let state = Arc::new(Mutex::new(MockState {
            current: sessions,
            list_calls: 0,
            delete_calls: Vec::new(),
            behaviors: HashMap::new(),
            fail_first_list: false,
            fail_relist: false,
        }));
        (
            Arc::new(Self {
                agent,
                state: Arc::clone(&state),
            }),
            state,
        )
    }
}

fn session(agent: AgentKind, id: &str, activity: Activity, title: &str) -> SessionRecord {
    SessionRecord {
        agent,
        id: id.to_string(),
        summary: title.to_string(),
        preview: Some(format!("Preview for {title}")),
        profile: match agent {
            AgentKind::Codex => "codex-openrouter",
            AgentKind::OpenCode => "opencode",
            AgentKind::ClaudeCode => "default",
        }
        .to_string(),
        project: Some(format!("/tmp/{agent}")),
        created_at_ms: Some(1_797_000_000_000),
        updated_at_ms: Some(1_797_500_000_000),
        size_bytes: Some(4096),
        archived: false,
        activity,
        activity_detail: None,
        delete_support: DeleteSupport::Supported,
        deletion_scope: if agent == AgentKind::ClaudeCode {
            DeletionScope::LocalTranscript
        } else {
            DeletionScope::LocalAgentData
        },
        removes_child_sessions: matches!(agent, AgentKind::Codex | AgentKind::OpenCode),
        deletion_note: None,
        local_summary: None,
        summary_model: None,
    }
}

#[async_trait]
impl AgentAdapter for MockAdapter {
    fn agent(&self) -> AgentKind {
        self.agent
    }

    async fn list(&self) -> Result<AdapterListResult, AdapterError> {
        let mut state = self.state.lock().unwrap();
        state.list_calls += 1;
        if state.fail_first_list && state.list_calls == 1 {
            return Err(AdapterError::Unavailable("mock CLI missing".into()));
        }
        if state.fail_relist && state.list_calls > 1 {
            return Err(AdapterError::Failed("mock re-list failed".into()));
        }
        let mut result =
            AdapterListResult::empty(Some("mock official interface".into()), Some("mock".into()));
        result.sessions = state.current.clone();
        Ok(result)
    }

    async fn delete(&self, target: &SessionRecord) -> Result<(), DeleteError> {
        let mut state = self.state.lock().unwrap();
        state.delete_calls.push(target.id.clone());
        let behavior = state
            .behaviors
            .get(&target.id)
            .cloned()
            .unwrap_or(DeleteBehavior::Remove);
        match behavior {
            DeleteBehavior::Remove => {
                state.current.retain(|item| item.id != target.id);
                Ok(())
            }
            DeleteBehavior::OkButStillPresent => Ok(()),
            DeleteBehavior::Failed(message) => Err(DeleteError::Failed(message)),
            DeleteBehavior::Unsupported(message) => Err(DeleteError::Unsupported(message)),
        }
    }
}

fn service(adapters: Vec<Arc<dyn AgentAdapter>>) -> CleanupService {
    CleanupService::new(adapters)
}

#[tokio::test]
async fn preview_is_read_only_and_reports_adapters_and_unavailable_interfaces() {
    let (codex, codex_state) = MockAdapter::new(
        AgentKind::Codex,
        vec![session(
            AgentKind::Codex,
            "t-idle",
            Activity::Idle,
            "Idle Codex thread",
        )],
    );
    let (opencode, opencode_state) = MockAdapter::new(
        AgentKind::OpenCode,
        vec![
            session(
                AgentKind::OpenCode,
                "ses_run",
                Activity::Running,
                "Running OpenCode session",
            ),
            session(
                AgentKind::OpenCode,
                "ses_idle",
                Activity::Idle,
                "Idle OpenCode session",
            ),
        ],
    );
    let (claude, claude_state) = MockAdapter::new(AgentKind::ClaudeCode, vec![]);
    {
        let mut state = claude_state.lock().unwrap();
        state.fail_first_list = true;
    }
    let svc = service(vec![codex, opencode, claude]);
    let report = svc.preview().await;
    assert_eq!(report.sessions.len(), 3);
    assert!(report.sessions.iter().any(|s| s.id == "t-idle"));
    assert!(report.sessions.iter().any(|s| s.id == "ses_run"));
    assert_eq!(report.adapters.len(), 3);
    let claude_summary = report
        .adapters
        .iter()
        .find(|a| a.agent == AgentKind::ClaudeCode)
        .unwrap();
    assert!(!claude_summary.available);
    assert!(claude_summary
        .message
        .as_deref()
        .unwrap()
        .contains("mock CLI missing"));
    assert!(report
        .issues
        .iter()
        .any(|i| i.agent == AgentKind::ClaudeCode && i.message.contains("mock CLI missing")));
    // Preview never deletes anything.
    assert!(codex_state.lock().unwrap().delete_calls.is_empty());
    assert!(opencode_state.lock().unwrap().delete_calls.is_empty());
    assert_eq!(claude_state.lock().unwrap().delete_calls.len(), 0);
}

#[tokio::test]
async fn cleanup_skips_running_unknown_unsupported_and_missing_then_verifies_via_relist() {
    let mut unsupported = session(
        AgentKind::Codex,
        "t-unsupported",
        Activity::Idle,
        "Unsupported version",
    );
    unsupported.delete_support = DeleteSupport::unsupported("old Codex app-server");
    let (codex, codex_state) = MockAdapter::new(
        AgentKind::Codex,
        vec![
            session(
                AgentKind::Codex,
                "t-good",
                Activity::Idle,
                "Deletable Codex thread",
            ),
            session(
                AgentKind::Codex,
                "t-running",
                Activity::Running,
                "Running Codex thread",
            ),
            session(
                AgentKind::Codex,
                "t-unknown",
                Activity::Unknown,
                "Unknown Codex thread",
            ),
            unsupported,
        ],
    );
    let (claude, claude_state) = MockAdapter::new(
        AgentKind::ClaudeCode,
        vec![session(
            AgentKind::ClaudeCode,
            "c-good",
            Activity::Idle,
            "Deletable Claude transcript",
        )],
    );
    let svc = service(vec![codex, claude]);

    let selectors: Vec<SessionKey> = [
        "codex:t-good",
        "codex:t-running",
        "codex:t-unknown",
        "codex:t-unsupported",
        "codex:t-missing",
        "claude:c-good",
        "codex:t-good", // duplicate
    ]
    .iter()
    .map(|s| SessionKey::parse(s).unwrap())
    .collect();

    let report = svc.cleanup(&selectors).await;
    assert_eq!(
        report.items.len(),
        6,
        "duplicate selector should be collapsed"
    );
    assert_eq!(report.verified, 2);
    assert_eq!(report.skipped, 4);
    assert_eq!(report.failed, 0);

    let status_of = |key: &str| {
        report
            .items
            .iter()
            .find(|item| item.key.to_string() == key)
            .map(|item| item.status.clone())
            .unwrap()
    };
    assert!(matches!(
        status_of("codex:t-good"),
        CleanupStatus::VerifiedDeleted
    ));
    assert!(matches!(
        status_of("claude:c-good"),
        CleanupStatus::VerifiedDeleted
    ));
    match status_of("codex:t-running") {
        CleanupStatus::Skipped { reason } => assert!(reason.contains("currently running")),
        other => panic!("unexpected {other:?}"),
    }
    match status_of("codex:t-unknown") {
        CleanupStatus::Skipped { reason } => {
            assert!(reason.contains("cannot be safely determined"))
        }
        other => panic!("unexpected {other:?}"),
    }
    match status_of("codex:t-unsupported") {
        CleanupStatus::Skipped { reason } => assert!(reason.contains("not supported")),
        other => panic!("unexpected {other:?}"),
    }
    match status_of("codex:t-missing") {
        CleanupStatus::Skipped { reason } => {
            assert!(reason.contains("not found when the official list was refreshed"))
        }
        other => panic!("unexpected {other:?}"),
    }

    // Only safe, supported, present sessions reached the official delete interface.
    assert_eq!(
        codex_state.lock().unwrap().delete_calls,
        vec!["t-good".to_string()]
    );
    assert_eq!(
        claude_state.lock().unwrap().delete_calls,
        vec!["c-good".to_string()]
    );
    // Each affected adapter was listed before deleting and re-listed to verify.
    assert_eq!(codex_state.lock().unwrap().list_calls, 2);
    assert_eq!(claude_state.lock().unwrap().list_calls, 2);
    // The deleted sessions are gone from the mock's official listing.
    assert!(!codex_state
        .lock()
        .unwrap()
        .current
        .iter()
        .any(|s| s.id == "t-good"));
    assert!(!claude_state
        .lock()
        .unwrap()
        .current
        .iter()
        .any(|s| s.id == "c-good"));
    // Skipped sessions remain untouched.
    assert!(codex_state
        .lock()
        .unwrap()
        .current
        .iter()
        .any(|s| s.id == "t-running"));
    assert!(codex_state
        .lock()
        .unwrap()
        .current
        .iter()
        .any(|s| s.id == "t-unknown"));
}

#[tokio::test]
async fn unsupported_delete_is_reported_and_never_falls_back() {
    let (codex, state) = MockAdapter::new(
        AgentKind::Codex,
        vec![session(
            AgentKind::Codex,
            "t-unsupported-at-delete",
            Activity::Idle,
            "Unsupported app-server",
        )],
    );
    {
        let mut locked = state.lock().unwrap();
        locked.behaviors.insert(
            "t-unsupported-at-delete".into(),
            DeleteBehavior::Unsupported("thread/delete method not found".into()),
        );
    }
    let svc = service(vec![codex]);
    let report = svc
        .cleanup(&[SessionKey::parse("codex:t-unsupported-at-delete").unwrap()])
        .await;
    assert_eq!(report.items.len(), 1);
    match &report.items[0].status {
        CleanupStatus::Skipped { reason } => {
            assert!(reason.contains("not supported"));
            assert!(reason.contains("thread/delete method not found"));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(report.skipped, 1);
    assert_eq!(report.failed, 0);
    let locked = state.lock().unwrap();
    assert_eq!(
        locked.delete_calls,
        vec!["t-unsupported-at-delete".to_string()]
    );
    assert_eq!(
        locked.list_calls, 1,
        "no delete succeeded, so no verification re-list is expected"
    );
    assert!(locked
        .current
        .iter()
        .any(|s| s.id == "t-unsupported-at-delete"));
}

#[tokio::test]
async fn delete_failures_unverified_successes_and_relist_failures_are_reported() {
    // Case 1: official delete fails.
    let (codex, codex_state) = MockAdapter::new(
        AgentKind::Codex,
        vec![session(
            AgentKind::Codex,
            "t-fail",
            Activity::Idle,
            "Fails in app-server",
        )],
    );
    codex_state.lock().unwrap().behaviors.insert(
        "t-fail".into(),
        DeleteBehavior::Failed("app-server refused deletion".into()),
    );
    let report = service(vec![codex])
        .cleanup(&[SessionKey::parse("codex:t-fail").unwrap()])
        .await;
    match &report.items[0].status {
        CleanupStatus::Failed { reason } => assert!(reason.contains("refused deletion")),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(report.failed, 1);

    // Case 2: delete reports success but the re-list still contains the session.
    let (opencode, opencode_state) = MockAdapter::new(
        AgentKind::OpenCode,
        vec![session(
            AgentKind::OpenCode,
            "ses_ghost",
            Activity::Idle,
            "Ghost session",
        )],
    );
    opencode_state
        .lock()
        .unwrap()
        .behaviors
        .insert("ses_ghost".into(), DeleteBehavior::OkButStillPresent);
    let report = service(vec![opencode])
        .cleanup(&[SessionKey::parse("opencode:ses_ghost").unwrap()])
        .await;
    match &report.items[0].status {
        CleanupStatus::Failed { reason } => {
            assert!(reason.contains("still present after re-listing"))
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(report.failed, 1);
    assert_eq!(opencode_state.lock().unwrap().list_calls, 2);

    // Case 3: delete succeeds but verification re-listing fails.
    let (claude, claude_state) = MockAdapter::new(
        AgentKind::ClaudeCode,
        vec![session(
            AgentKind::ClaudeCode,
            "c-verify",
            Activity::Idle,
            "Claude transcript",
        )],
    );
    {
        let mut locked = claude_state.lock().unwrap();
        locked.fail_relist = true;
        locked
            .behaviors
            .insert("c-verify".into(), DeleteBehavior::OkButStillPresent);
    }
    // Simulate the SDK deleting the transcript while the verification listing fails.
    {
        let mut locked = claude_state.lock().unwrap();
        locked
            .behaviors
            .insert("c-verify".into(), DeleteBehavior::Remove);
        locked.fail_relist = true;
    }
    let report = service(vec![claude])
        .cleanup(&[SessionKey::parse("claude:c-verify").unwrap()])
        .await;
    match &report.items[0].status {
        CleanupStatus::Failed { reason } => {
            assert!(reason.contains("verification re-listing failed"));
            assert!(reason.contains("mock re-list failed"));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(report.failed, 1);
}

#[tokio::test]
async fn cleanup_with_no_selectors_and_initial_list_failures() {
    let (codex, state) = MockAdapter::new(
        AgentKind::Codex,
        vec![session(AgentKind::Codex, "t1", Activity::Idle, "Thread")],
    );
    let svc = service(vec![codex]);
    let empty = svc.cleanup(&[]).await;
    assert!(empty.items.is_empty());
    assert_eq!(empty.verified + empty.skipped + empty.failed, 0);
    assert_eq!(state.lock().unwrap().list_calls, 0);

    state.lock().unwrap().fail_first_list = true;
    let report = svc.cleanup(&[SessionKey::parse("codex:t1").unwrap()]).await;
    match &report.items[0].status {
        CleanupStatus::Failed { reason } => {
            assert!(reason.contains("could not refresh the official session list before deletion"))
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(state.lock().unwrap().delete_calls.is_empty());
}

#[tokio::test]
async fn multi_profile_codex_adapters_preview_and_route_deletes_per_profile() {
    let mut default_session = session(
        AgentKind::Codex,
        "t-default",
        Activity::Idle,
        "Default Codex",
    );
    default_session.profile = "default".to_string();
    let mut router_session = session(
        AgentKind::Codex,
        "t-router",
        Activity::Idle,
        "DeepSeek Codex",
    );
    router_session.profile = "codex-openrouter".to_string();
    let (default_adapter, default_state) =
        MockAdapter::new(AgentKind::Codex, vec![default_session]);
    let (router_adapter, router_state) = MockAdapter::new(AgentKind::Codex, vec![router_session]);
    let svc = service(vec![default_adapter, router_adapter]);

    let preview = svc.preview().await;
    assert_eq!(preview.sessions.len(), 2, "both Codex profiles must appear");
    assert!(preview
        .sessions
        .iter()
        .any(|s| s.id == "t-default" && s.profile == "default"));
    assert!(preview
        .sessions
        .iter()
        .any(|s| s.id == "t-router" && s.profile == "codex-openrouter"));
    assert_eq!(
        preview
            .adapters
            .iter()
            .filter(|a| a.agent == AgentKind::Codex)
            .count(),
        2,
        "each Codex profile has its own adapter summary"
    );

    let default_lists_before = default_state.lock().unwrap().list_calls;
    let router_lists_before = router_state.lock().unwrap().list_calls;
    let report = svc
        .cleanup(&[
            SessionKey::parse("codex:t-default").unwrap(),
            SessionKey::parse("codex:t-router").unwrap(),
        ])
        .await;
    assert_eq!(report.verified, 2);
    assert_eq!(report.skipped, 0);
    assert_eq!(report.failed, 0);
    assert_eq!(
        default_state.lock().unwrap().delete_calls,
        vec!["t-default".to_string()]
    );
    assert_eq!(
        router_state.lock().unwrap().delete_calls,
        vec!["t-router".to_string()]
    );
    assert_eq!(
        default_state.lock().unwrap().list_calls,
        default_lists_before + 2,
        "one refresh before delete and one verification re-list"
    );
    assert_eq!(
        router_state.lock().unwrap().list_calls,
        router_lists_before + 2,
        "one refresh before delete and one verification re-list"
    );

    // The same session id present in two profiles is ambiguous and must not delete either one.
    let mut duplicate_a = session(AgentKind::Codex, "t-duplicate", Activity::Idle, "Profile A");
    duplicate_a.profile = "default".to_string();
    let mut duplicate_b = session(AgentKind::Codex, "t-duplicate", Activity::Idle, "Profile B");
    duplicate_b.profile = "codex-openrouter".to_string();
    let (adapter_a, state_a) = MockAdapter::new(AgentKind::Codex, vec![duplicate_a]);
    let (adapter_b, state_b) = MockAdapter::new(AgentKind::Codex, vec![duplicate_b]);
    let svc = service(vec![adapter_a, adapter_b]);
    let report = svc
        .cleanup(&[SessionKey::parse("codex:t-duplicate").unwrap()])
        .await;
    assert_eq!(report.failed, 1);
    assert_eq!(report.verified, 0);
    match &report.items[0].status {
        CleanupStatus::Failed { reason } => {
            assert!(
                reason.contains("more than one selected profile"),
                "{reason}"
            )
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(state_a.lock().unwrap().delete_calls.is_empty());
    assert!(state_b.lock().unwrap().delete_calls.is_empty());
}

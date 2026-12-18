//! 集成测试：串起配置 → 存储 → 协议 → 状态机的端到端骨架流程。

use bageshuo_rs::app::{AppState, DictationPhase, Mode};
use bageshuo_rs::config::{SettingsStore, SettingsV2};
use bageshuo_rs::protocol::ticket::{RequestMeta, SignContext, TicketRequest};
use bageshuo_rs::protocol::ws::{decode_server_frame, ServerEvent};
use bageshuo_rs::store::{demo_history_row, HistoryStore};

#[test]
fn end_to_end_skeleton_flow() {
    // 1) 配置：写入 → 读取
    let dir = tempfile::tempdir().expect("tempdir");
    let store = SettingsStore::with_dir(dir.path());
    let mut cfg = SettingsV2::default();
    cfg.settings.auto_paste = false;
    cfg.settings.target_language = "ja".into();
    store.save(&cfg).expect("save config");
    let loaded = store.load().expect("load config");
    assert!(!loaded.settings.auto_paste);
    assert_eq!(loaded.settings.target_language, "ja");

    // 2) 存储：初始化 schema → 插入 → 查询
    let db = HistoryStore::open(dir.path().join("h.sqlite3")).expect("open db");
    let row = demo_history_row("legacy:account-e2e");
    db.upsert_history(&row).expect("upsert");
    assert_eq!(db.count().expect("count"), 1);
    let list = db.list_history("legacy:account-e2e", 10, 0).expect("list");
    assert_eq!(list.len(), 1);

    // 3) 协议：签名 + 事件解析
    let ctx = SignContext::new("typeless_pc_main", "self-owned-test-key").expect("signing");
    let request = TicketRequest::build(&ctx, &RequestMeta::windows_default(), 1_700_000_000_000)
        .expect("ticket");
    assert_eq!(
        request.params.get("sign").map(|s| s.len()),
        Some(32),
        "MD5 hex 应为 32 字符"
    );
    let event =
        decode_server_frame(r#"{"type":"transcript.final","payload":{"rawText":"测试通过"}}"#)
            .expect("decode");
    assert_eq!(
        event,
        ServerEvent::TranscriptFinal {
            text: "测试通过".into(),
            payload: serde_json::json!({ "rawText": "测试通过" })
        }
    );

    // 4) 状态机：完整阶段迁移
    let mut app = AppState::new();
    assert!(app.begin(Mode::Dictation));
    for phase in [
        DictationPhase::Capturing,
        DictationPhase::AwaitingTicket,
        DictationPhase::Connected,
        DictationPhase::Streaming,
        DictationPhase::Finalizing,
        DictationPhase::Pasting,
        DictationPhase::Done,
    ] {
        assert!(
            app.advance(phase),
            "应能从 {:?} 迁移到 {:?}",
            app.phase,
            phase
        );
    }
}

#[test]
fn no_credentials_in_source_or_config() {
    // 防御性验证：配置序列化后不含敏感键名
    let dir = tempfile::tempdir().expect("tempdir");
    let store = SettingsStore::with_dir(dir.path());
    let cfg = SettingsV2::default();
    store.save(&cfg).expect("save");
    let text = std::fs::read_to_string(store.settings_path()).expect("read");
    for secret in ["accountSessionToken", "\"pci\"", "\"pc\"", "SECRET_KEY"] {
        assert!(!text.contains(secret), "配置不应包含敏感字段 {}", secret);
    }
}

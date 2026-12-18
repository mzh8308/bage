//! 实时转写端到端联调（需真实登录 Cookie，默认 `#[ignore]`）。
//!
//! 运行方式（凭据只从环境变量读取，绝不入库）：
//!
//! ```bash
//! BAGESHUO_SECRET=<official-secret> \
//! BAGESHUO_COOKIE='DICT_UT=...; DICT_SESS=...; DICT_LOGIN=...' \
//!   cargo test --test e2e_realtime -- --ignored --nocapture
//! ```
//!
//! 可选 `BAGESHUO_TEST_PCM=/path/to/speech.pcm`（16kHz 单声道 PCM16LE）
//! 用来跑完整语音 → 转写 → 润色链路；不提供时用 1 秒静音验证握手与空结果语义。

use std::time::Duration;

use bageshuo_rs::api::client::ApiClient;
use bageshuo_rs::protocol::ticket::{RequestMeta, SignContext};
use bageshuo_rs::protocol::ws::{Operation, ServerEvent, StartPayload};
use bageshuo_rs::realtime::RealtimeSession;

const DEFAULT_BASE_URL: &str = "https://dict-typeless.youdao.com";

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn env_trim(name: &str) -> String {
    std::env::var(name).unwrap_or_default().trim().to_string()
}

#[tokio::test]
#[ignore = "需要 BAGESHUO_COOKIE 真实登录态（以及内置签名凭据）"]
async fn realtime_ticket_and_ws_handshake() {
    let cookie = env_trim("BAGESHUO_COOKIE");
    if cookie.is_empty() {
        eprintln!("跳过：缺少 BAGESHUO_COOKIE");
        return;
    }
    let base_url = std::env::var("BAGESHUO_BASE_URL")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());

    let ctx = SignContext::from_env().expect("sign context");
    let meta = RequestMeta::windows_default();
    let client = ApiClient::with_auth(base_url, None, Some(cookie)).expect("api client");
    let ticket = client
        .fetch_ticket(&ctx, &meta, now_ms())
        .await
        .expect("取票失败（Cookie 失效或签名被拒）");
    assert!(!ticket.ticket.is_empty(), "ticket 为空");
    assert!(!ticket.websocket_url.is_empty(), "websocketUrl 为空");
    assert!(
        ticket.audio_policy.recommended_frame_duration_ms > 0
            || ticket.audio_policy.max_audio_frame_bytes > 0,
        "票据缺少音频策略"
    );

    let mut session = RealtimeSession::connect(ticket).await.expect("ws connect");
    let payload = StartPayload::new(Operation::Polish, None).expect("start payload");
    session.start_utterance(payload).await.expect("send start");

    // 必须先等到 utterance.ready 才能发音频（否则服务端返回 AUDIO_BEFORE_READY）。
    let mut saw_ready = false;
    let ready_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while !saw_ready && tokio::time::Instant::now() < ready_deadline {
        match tokio::time::timeout(Duration::from_secs(10), session.next_event()).await {
            Ok(Ok(Some(ServerEvent::Utterance { kind, .. }))) if kind == "utterance.ready" => {
                saw_ready = true;
            }
            Ok(Ok(Some(ServerEvent::Error { code, message, .. }))) => {
                panic!("服务端返回错误 {}：{}", code, message);
            }
            Ok(Ok(Some(_))) => {}
            Ok(Ok(None)) => break,
            Ok(Err(err)) => panic!("ws 读取失败: {err}"),
            Err(_) => break,
        }
    }
    assert!(saw_ready, "未收到 utterance.ready");

    // 1 秒静音：按服务端推荐 40ms/1280 字节分帧
    let silence = vec![0u8; 1_280];
    for _ in 0..25 {
        session.send_audio(&silence).await.expect("send audio");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    session.end_utterance().await.expect("send end");

    let mut saw_empty_failure = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while tokio::time::Instant::now() < deadline {
        let event = match tokio::time::timeout(Duration::from_secs(10), session.next_event()).await
        {
            Ok(Ok(Some(ev))) => ev,
            Ok(Ok(None)) => break,
            Ok(Err(err)) => panic!("ws 读取失败: {err}"),
            Err(_) => break,
        };
        match &event {
            ServerEvent::GenerationFailed { code, message, .. } => {
                saw_empty_failure = true;
                eprintln!("generation.failed: {code} {message}");
                break;
            }
            ServerEvent::Error { code, message, .. } => {
                panic!("服务端返回错误 {}：{}", code, message);
            }
            other => eprintln!("事件：{}", other.kind()),
        }
    }
    assert!(saw_empty_failure, "静音应返回 ASR_EMPTY_RESULT");
    session.close().await;
}

#[tokio::test]
#[ignore = "需要 BAGESHUO_COOKIE 与 BAGESHUO_TEST_PCM 真实语音文件"]
async fn realtime_full_dictation_roundtrip() {
    let cookie = env_trim("BAGESHUO_COOKIE");
    let pcm_path = env_trim("BAGESHUO_TEST_PCM");
    if cookie.is_empty() || pcm_path.is_empty() {
        eprintln!("跳过：缺少 BAGESHUO_COOKIE 或 BAGESHUO_TEST_PCM");
        return;
    }
    let pcm = std::fs::read(&pcm_path).expect("读取测试 PCM 失败");
    let base_url = std::env::var("BAGESHUO_BASE_URL")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());

    let ctx = SignContext::from_env().expect("sign context");
    let meta = RequestMeta::windows_default();
    let client = ApiClient::with_auth(base_url, None, Some(cookie)).expect("api client");
    let ticket = client
        .fetch_ticket(&ctx, &meta, now_ms())
        .await
        .expect("取票失败");

    let mut session = RealtimeSession::connect(ticket).await.expect("ws connect");
    let payload = StartPayload::new(Operation::Polish, None).expect("start payload");
    session.start_utterance(payload).await.expect("send start");

    // 等 utterance.ready 后才推流（否则服务端返回 AUDIO_BEFORE_READY）。
    let ready_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut ready = false;
    while !ready && tokio::time::Instant::now() < ready_deadline {
        match tokio::time::timeout(Duration::from_secs(10), session.next_event()).await {
            Ok(Ok(Some(ServerEvent::Utterance { kind, .. }))) if kind == "utterance.ready" => {
                ready = true;
            }
            Ok(Ok(Some(ServerEvent::Error { code, message, .. }))) => {
                panic!("服务端返回错误 {}：{}", code, message);
            }
            Ok(Ok(Some(_))) => {}
            Ok(Ok(None)) => break,
            Ok(Err(err)) => panic!("ws 读取失败: {err}"),
            Err(_) => break,
        }
    }
    assert!(ready, "未收到 utterance.ready");

    let frame_size = 1_280usize;
    for chunk in pcm.chunks(frame_size) {
        session.send_audio(chunk).await.expect("send audio");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    session.end_utterance().await.expect("send end");

    let mut transcript = String::new();
    let mut generated: Option<String> = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while tokio::time::Instant::now() < deadline {
        let event = match tokio::time::timeout(Duration::from_secs(15), session.next_event()).await
        {
            Ok(Ok(Some(ev))) => ev,
            Ok(Ok(None)) => break,
            Ok(Err(err)) => panic!("ws 读取失败: {err}"),
            Err(_) => break,
        };
        match event {
            ServerEvent::TranscriptPartial { full_text, .. } => {
                eprintln!("partial: {full_text}");
            }
            ServerEvent::TranscriptFinal { text, .. } => {
                eprintln!("final: {text}");
                transcript = text;
            }
            ServerEvent::GenerationCompleted {
                result_text,
                generation_id,
                billed_chars,
                ..
            } => {
                eprintln!("completed: {generation_id} billed={billed_chars}");
                generated = Some(result_text);
                break;
            }
            ServerEvent::GenerationFailed { code, message, .. } => {
                panic!("generation.failed: {code} {message}");
            }
            ServerEvent::Error { code, message, .. } => {
                panic!("服务端错误 {}：{}", code, message);
            }
            other => eprintln!("事件：{}", other.kind()),
        }
    }
    session.close().await;
    assert!(!transcript.trim().is_empty(), "未收到转写结果");
    assert!(generated.is_some(), "未收到 generation.completed");
}

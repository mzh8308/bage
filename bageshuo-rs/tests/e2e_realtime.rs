//! 实时转写端到端联调（需凭据，默认 `#[ignore]`）。
//!
//! 运行方式（凭据只从环境变量读取，绝不入库）：
//!
//! ```bash
//! BAGESHUO_KEY_ID=typeless_pc_main \
//! BAGESHUO_SECRET=<your-secret> \
//! BAGESHUO_TOKEN=<account-session-token> \
//!   cargo test --test e2e_realtime -- --ignored --nocapture
//! ```
//!
//! 校验目标（P0 验收）：能取到票据、能建连、能对 1 秒静音 PCM 收到
//! `utterance.ready` 或一条明确的服务端 `error`（说明签名已被服务端接受）。

use std::time::Duration;

use bageshuo_rs::protocol::ticket::{RequestMeta, SignContext, TicketRequest, TicketResponse};
use bageshuo_rs::protocol::ws::{
    decode_server_frame, ClientControl, ServerEvent, AUDIO_FRAME_BYTES, SAMPLE_RATE_HZ,
};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;

const DEFAULT_BASE_URL: &str = "https://dict-typeless.youdao.com";
const TICKET_PATH: &str = "/api/v1/realtime/tickets";

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

#[tokio::test]
#[ignore = "需要 BAGESHUO_SECRET / BAGESHUO_TOKEN 真实凭据"]
async fn realtime_ticket_and_ws_handshake() {
    let secret = std::env::var("BAGESHUO_SECRET").unwrap_or_default();
    let token = std::env::var("BAGESHUO_TOKEN").unwrap_or_default();
    if secret.trim().is_empty() || token.trim().is_empty() {
        eprintln!("跳过：缺少 BAGESHUO_SECRET 或 BAGESHUO_TOKEN");
        return;
    }

    let base_url = env_or("BAGESHUO_BASE_URL", DEFAULT_BASE_URL);
    let ctx = SignContext::from_env().expect("sign context");
    let request = TicketRequest::build(&ctx, &RequestMeta::pc_default(), now_ms()).expect("ticket");

    let client = reqwest::Client::new();
    let response = client
        .post(format!("{}{}", base_url, TICKET_PATH))
        .header("X-Typeless-User", &token)
        .json(&request.params)
        .send()
        .await
        .expect("ticket request");
    let status = response.status();
    let body = response.text().await.expect("ticket body");
    assert!(status.is_success(), "票据接口返回 {}：{}", status, body);
    let ticket: TicketResponse = serde_json::from_str(&body).expect("ticket parse");
    assert!(!ticket.ticket.is_empty(), "ticket 为空");
    assert!(!ticket.websocket_url.is_empty(), "websocketUrl 为空");

    let (mut socket, _) = tokio_tungstenite::connect_async(&ticket.websocket_url)
        .await
        .expect("ws connect");
    let start = ClientControl::UtteranceStart {
        request_id: uuid::Uuid::new_v4().to_string(),
        utterance_id: uuid::Uuid::new_v4().to_string(),
        payload: bageshuo_rs::protocol::ws::StartPayload::new(
            bageshuo_rs::protocol::ws::Operation::Polish,
            None,
        )
        .expect("start payload"),
    };
    socket
        .send(Message::Text(
            bageshuo_rs::protocol::ws::encode_control_frame(&start).expect("encode"),
        ))
        .await
        .expect("send start");

    // 1 秒静音：20 × 5120 字节（160ms/帧）
    let silence = vec![0u8; AUDIO_FRAME_BYTES];
    for _ in 0..20 {
        socket
            .send(Message::Binary(silence.clone()))
            .await
            .expect("send audio");
    }

    let mut saw_ready = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        let Some(next) = tokio::time::timeout(Duration::from_secs(10), socket.next())
            .await
            .ok()
            .flatten()
        else {
            break;
        };
        match next.expect("ws frame") {
            Message::Text(text) => {
                let event = decode_server_frame(&text).expect("decode");
                match &event {
                    ServerEvent::Utterance { kind, .. } if kind == "utterance.ready" => {
                        saw_ready = true;
                    }
                    ServerEvent::Error { code, message, .. } => {
                        panic!("服务端返回错误 {}：{}（签名或凭据被拒绝）", code, message);
                    }
                    other => eprintln!("事件：{}", other.kind()),
                }
            }
            Message::Close(frame) => {
                eprintln!("连接关闭：{:?}", frame);
                break;
            }
            _ => {}
        }
        if saw_ready {
            break;
        }
    }
    assert!(saw_ready, "10 秒内未收到 utterance.ready");
    assert_eq!(SAMPLE_RATE_HZ, 16_000);
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

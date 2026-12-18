//! 实时语音会话（P1/P2）：连接票据给出的 WebSocket，发送控制帧与音频帧，读取事件。
//!
//! 协议细节见 [`crate::protocol::ws`]（Observed）。本模块只做传输与会话封装，
//! 不含业务状态机（见 [`crate::app::AppState`]）。

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::{connect_async, tungstenite::Message, MaybeTlsStream, WebSocketStream};
use url::Url;

use crate::error::{BsError, Result};
use crate::protocol::ticket::TicketResponse;
use crate::protocol::ws::{
    decode_server_frame, encode_control_frame, encode_ping_frame, validate_audio_frame,
    ClientControl, EndPayload, ServerEvent, StartPayload,
};

/// 底层 WS 流类型别名（TLS 或明文）。
pub type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// 一条实时会话。
pub struct RealtimeSession {
    socket: WsStream,
    ticket: TicketResponse,
    utterance_id: String,
    /// 本次会话已上行的 PCM 字节数（用于 `utterance.end.audioBytesSent`）。
    audio_bytes_sent: u64,
    closed: bool,
}

impl RealtimeSession {
    /// 用票据中的 `websocketUrl` 建连。仅接受 `ws://` / `wss://`。
    pub async fn connect(ticket: TicketResponse) -> Result<Self> {
        let url = session_url(&ticket)?;
        let (socket, _) = connect_async(url.as_str())
            .await
            .map_err(|e| BsError::Protocol(format!("WebSocket 连接失败: {}", e)))?;
        Ok(Self {
            socket,
            ticket,
            utterance_id: uuid::Uuid::new_v4().to_string(),
            audio_bytes_sent: 0,
            closed: false,
        })
    }

    pub fn ticket(&self) -> &TicketResponse {
        &self.ticket
    }

    pub fn utterance_id(&self) -> &str {
        &self.utterance_id
    }

    /// 已上行的 PCM16 字节数。
    pub fn audio_bytes_sent(&self) -> u64 {
        self.audio_bytes_sent
    }

    /// 连接是否已关闭。
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// 在复用的长连接上开启新一次话语：分配新的 `utterance_id` 并清零字节计数。
    pub fn reset_utterance(&mut self) {
        self.utterance_id = uuid::Uuid::new_v4().to_string();
        self.audio_bytes_sent = 0;
    }

    /// 服务端要求的心跳间隔（缺省 20 秒）。
    pub fn heartbeat_interval(&self) -> std::time::Duration {
        let ms = self.ticket.connection_policy.heartbeat_interval_ms;
        std::time::Duration::from_millis(if ms == 0 { 20_000 } else { ms })
    }

    /// 发送 `utterance.start`，返回本次请求的 requestId。
    pub async fn start_utterance(&mut self, payload: StartPayload) -> Result<String> {
        let request_id = uuid::Uuid::new_v4().to_string();
        let control = ClientControl::UtteranceStart {
            request_id: request_id.clone(),
            utterance_id: self.utterance_id.clone(),
            payload,
        };
        self.send_text(&control).await?;
        Ok(request_id)
    }

    /// 发送一帧 PCM16 单声道 16kHz 音频（二进制消息）。
    pub async fn send_audio(&mut self, frame: &[u8]) -> Result<()> {
        validate_audio_frame(frame)?;
        self.ensure_open()?;
        self.socket
            .send(Message::Binary(frame.to_vec()))
            .await
            .map_err(|e| BsError::Protocol(format!("音频帧发送失败: {}", e)))?;
        self.audio_bytes_sent += frame.len() as u64;
        Ok(())
    }

    /// 批量发送多帧 PCM16 音频，合并为一次底层 flush（用于 `utterance.ready` 后排空缓存帧）。
    pub async fn send_audio_batch(&mut self, frames: &[Vec<u8>]) -> Result<()> {
        if frames.is_empty() {
            return Ok(());
        }
        self.ensure_open()?;
        for frame in frames {
            validate_audio_frame(frame)?;
            self.socket
                .feed(Message::Binary(frame.clone()))
                .await
                .map_err(|e| BsError::Protocol(format!("音频帧发送失败: {}", e)))?;
            self.audio_bytes_sent += frame.len() as u64;
        }
        self.socket
            .flush()
            .await
            .map_err(|e| BsError::Protocol(format!("音频帧刷写失败: {}", e)))?;
        Ok(())
    }

    /// 发送 `utterance.end`，payload 带本次上行字节数与时长。
    pub async fn end_utterance(&mut self) -> Result<()> {
        let request_id = uuid::Uuid::new_v4().to_string();
        let payload = serde_json::to_value(EndPayload::from_bytes(self.audio_bytes_sent))
            .map_err(|e| BsError::Protocol(format!("utterance.end 序列化失败: {}", e)))?;
        let control = ClientControl::UtteranceEnd {
            request_id,
            utterance_id: self.utterance_id.clone(),
            payload,
        };
        self.send_text(&control).await
    }

    /// 发送 `utterance.cancel`。
    pub async fn cancel_utterance(&mut self) -> Result<()> {
        let request_id = uuid::Uuid::new_v4().to_string();
        let control = ClientControl::UtteranceCancel {
            request_id,
            utterance_id: self.utterance_id.clone(),
        };
        self.send_text(&control).await
    }

    /// 应用层心跳：文本帧 `{v:1, type:"ping", requestId, payload:{}}`（Observed）。
    pub async fn ping(&mut self) -> Result<()> {
        self.ensure_open()?;
        let text = encode_ping_frame(&uuid::Uuid::new_v4().to_string())?;
        self.socket
            .send(Message::Text(text))
            .await
            .map_err(|e| BsError::Protocol(format!("ping 发送失败: {}", e)))
    }

    /// 在一次话语完成后排空服务端尾包（`audio.stored` / `utterance.completed`），
    /// 避免下一句立刻复用连接时触发 `UTTERANCE_ALREADY_ACTIVE`。
    /// 返回 `true` 表示连接确认已回到空闲可复用状态，`false` 表示连接已关闭或异常。
    pub async fn drain_until_idle(&mut self, max_wait: std::time::Duration) -> bool {
        if self.closed {
            return false;
        }
        let deadline = tokio::time::Instant::now() + max_wait;
        loop {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return !self.closed;
            }
            match tokio::time::timeout(deadline - now, self.next_event()).await {
                Ok(Ok(Some(ServerEvent::Utterance { kind, .. })))
                    if kind == "utterance.completed"
                        || kind == "utterance.cancelled"
                        || kind == "utterance.failed" =>
                {
                    return !self.closed;
                }
                Ok(Ok(Some(_))) => continue,
                Ok(Ok(None)) | Ok(Err(_)) => return false,
                Err(_) => return !self.closed,
            }
        }
    }

    /// 空闲保活：发送应用层 `ping` 并短暂排空回包，及时发现服务端 4001 空闲断开。
    pub async fn keepalive_ping(&mut self) -> bool {
        if self.closed || self.ping().await.is_err() {
            return false;
        }
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(250);
        loop {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return !self.closed;
            }
            match tokio::time::timeout(deadline - now, self.next_event()).await {
                Ok(Ok(Some(_))) => continue,
                Ok(Ok(None)) | Ok(Err(_)) => return false,
                Err(_) => return !self.closed,
            }
        }
    }

    /// 读取下一帧；连接正常关闭返回 `Ok(None)`。
    pub async fn next_event(&mut self) -> Result<Option<ServerEvent>> {
        loop {
            let frame = match self.socket.next().await {
                Some(Ok(frame)) => frame,
                Some(Err(e)) => {
                    self.closed = true;
                    return Err(BsError::Protocol(format!("WS 接收失败: {}", e)));
                }
                None => {
                    self.closed = true;
                    return Ok(None);
                }
            };
            match frame {
                Message::Text(text) => return decode_server_frame(text.as_str()).map(Some),
                Message::Close(_) => {
                    self.closed = true;
                    return Ok(None);
                }
                // 音频回执/二进制帧与协议无关，忽略；Ping/Pong 由底层处理
                Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {
                    continue
                }
            }
        }
    }

    /// 正常关闭连接。
    pub async fn close(mut self) {
        if !self.closed {
            let _ = self.socket.close(None).await;
        }
    }

    async fn send_text(&mut self, control: &ClientControl) -> Result<()> {
        self.ensure_open()?;
        let text = encode_control_frame(control)?;
        self.socket
            .send(Message::Text(text))
            .await
            .map_err(|e| BsError::Protocol(format!("控制帧发送失败: {}", e)))
    }

    fn ensure_open(&self) -> Result<()> {
        if self.closed {
            return Err(BsError::Protocol("连接已关闭".into()));
        }
        Ok(())
    }
}

/// 解析并校验票据里的 `websocketUrl`；若地址未自带 `ticket` 参数则补上票据值。
fn session_url(ticket: &TicketResponse) -> Result<Url> {
    if ticket.ticket.trim().is_empty() {
        return Err(BsError::Protocol("票据为空，无法建连".into()));
    }
    let mut url = Url::parse(&ticket.websocket_url)
        .map_err(|e| BsError::Protocol(format!("websocketUrl 非法: {}", e)))?;
    if !matches!(url.scheme(), "ws" | "wss") {
        return Err(BsError::Protocol(format!(
            "websocketUrl 必须是 ws/wss，实际 {}",
            url.scheme()
        )));
    }
    let has_ticket = url
        .query_pairs()
        .any(|(key, _)| key.eq_ignore_ascii_case("ticket"));
    if !has_ticket {
        url.query_pairs_mut()
            .append_pair("ticket", ticket.ticket.trim());
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticket(url: &str) -> TicketResponse {
        TicketResponse {
            websocket_url: url.to_string(),
            ticket: "t".into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn rejects_empty_ticket() {
        let t = TicketResponse {
            websocket_url: "wss://example.com/ws".into(),
            ..Default::default()
        };
        assert!(RealtimeSession::connect(t).await.is_err());
    }

    #[tokio::test]
    async fn rejects_non_ws_scheme() {
        let t = ticket("https://example.com/ws");
        assert!(RealtimeSession::connect(t).await.is_err());
    }

    #[tokio::test]
    async fn rejects_invalid_url() {
        let t = ticket("not a url");
        assert!(RealtimeSession::connect(t).await.is_err());
    }

    #[test]
    fn appends_ticket_query_when_missing() {
        let url = session_url(&ticket("wss://example.com/ws?lang=zh")).expect("url");
        let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        assert!(pairs.iter().any(|(k, v)| k == "lang" && v == "zh"));
        assert!(pairs.iter().any(|(k, v)| k == "ticket" && v == "t"));
    }

    #[test]
    fn keeps_existing_ticket_query() {
        let url = session_url(&ticket("wss://example.com/ws?ticket=already")).expect("url");
        let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        assert_eq!(pairs.iter().filter(|(k, _)| k == "ticket").count(), 1);
        assert!(pairs.iter().any(|(k, v)| k == "ticket" && v == "already"));
    }
}

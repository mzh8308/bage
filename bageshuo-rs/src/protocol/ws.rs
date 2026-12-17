//! `wss://dict-typeless.youdao.com/ws/v1/realtime` 帧编解码骨架（Assumed: JSON）。
//!
//! 阶段机（Observed 阶段名，来自蓝图 §5）：
//! `partial` → `final` → `utterance-end-sent` → `generation-completed`。
//! 本模块用 [`ServerEvent`] 表达这些阶段，用 [`ClientFrame`] 表达上行音频/控制。
//! 帧格式标注为 Assumed，拿到 16521 调试端口抓包后只需调整 serde 映射。

use crate::error::{BsError, Result};

/// 上行客户端帧：音频数据或控制消息（结构可随抓包调整）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientFrame {
    /// 建立会话，携带票据与配置
    Start {
        ticket: String,
        #[serde(default)]
        asr_lang: String,
    },
    /// PCM16 单声道 16kHz 音频帧（base64 编码，1280 字节/帧 @160ms）
    Audio {
        #[serde(default)]
        data: String,
    },
    /// 结束本轮说话
    EndUtterance,
}

/// 服务端下行事件。`event` 字段用 snake_case，覆盖实测阶段名。
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ServerEvent {
    /// 会话已就绪
    Started { #[serde(default)] session_id: String },
    /// 中间转写结果
    Partial { #[serde(default)] text: String },
    /// 最终转写结果
    Final { #[serde(default)] text: String },
    /// 一轮说话结束
    UtteranceEndSent,
    /// 生成完成（润色/翻译结果）
    GenerationCompleted { #[serde(default)] text: String },
    /// 错误
    Error { #[serde(default)] message: String },
    /// 未知事件：容错，不因新阶段导致解析失败
    #[serde(other)]
    Unknown,
}

/// 将文本帧解析为服务端事件。非法 JSON 返回错误，不 panic。
pub fn decode_server_frame(text: &str) -> Result<ServerEvent> {
    if text.trim().is_empty() {
        return Err(BsError::Protocol("空 WS 帧".into()));
    }
    serde_json::from_str(text).map_err(|e| BsError::Protocol(format!("WS 帧解析失败: {}", e)))
}

/// 将客户端帧编码为发送文本。
pub fn encode_client_frame(frame: &ClientFrame) -> Result<String> {
    serde_json::to_string(frame).map_err(|e| BsError::Protocol(format!("WS 帧编码失败: {}", e)))
}

/// 校验音频帧大小：16kHz 单声道 PCM16，160ms = 2560 样本 = 5120 字节。
/// 蓝图写"1280B/帧"疑为 8kHz/8bit 口径；此处以可配置常量呈现，便于抓包后修正。
pub const PCM_FRAME_BYTES_16K_16BIT_160MS: usize = 5120;

/// 把原始 PCM 字节按帧大小切分并 base64 编码；不足一帧的尾段可选择丢弃。
pub fn audio_chunks_to_frames(pcm: &[u8], frame_bytes: usize) -> Result<Vec<String>> {
    if frame_bytes == 0 {
        return Err(BsError::Protocol("帧大小必须 > 0".into()));
    }
    if pcm.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(pcm.len() / frame_bytes + 1);
    for chunk in pcm.chunks(frame_bytes) {
        if chunk.len() == frame_bytes {
            out.push(base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                chunk,
            ));
        }
        // 防御：不足一帧的尾段丢弃，避免发送半帧导致服务端解码错位
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_partial_and_final() {
        let p = decode_server_frame(r#"{"event":"partial","text":"你好"}"#).expect("decode");
        assert_eq!(p, ServerEvent::Partial { text: "你好".into() });
        let f = decode_server_frame(r#"{"event":"final","text":"你好世界"}"#).expect("decode");
        assert_eq!(f, ServerEvent::Final { text: "你好世界".into() });
    }

    #[test]
    fn decode_started_and_unknown() {
        let s = decode_server_frame(r#"{"event":"started","session_id":"s1"}"#).expect("decode");
        assert_eq!(s, ServerEvent::Started { session_id: "s1".into() });
        let u = decode_server_frame(r#"{"event":"brand_new_stage"}"#).expect("decode");
        assert_eq!(u, ServerEvent::Unknown);
    }

    #[test]
    fn decode_empty_and_invalid_error() {
        assert!(decode_server_frame("").is_err());
        assert!(decode_server_frame("not json").is_err());
    }

    #[test]
    fn encode_client_frames() {
        let start = ClientFrame::Start { ticket: "t1".into(), asr_lang: "zh-CN".into() };
        let s = encode_client_frame(&start).expect("encode");
        assert!(s.contains("\"type\":\"start\""));
        let back: ClientFrame = serde_json::from_str(&s).expect("roundtrip");
        assert_eq!(back, start);
    }

    #[test]
    fn audio_chunking_drops_partial_tail() {
        let pcm = vec![0u8; PCM_FRAME_BYTES_16K_16BIT_160MS * 2 + 100];
        let frames = audio_chunks_to_frames(&pcm, PCM_FRAME_BYTES_16K_16BIT_160MS).expect("chunks");
        assert_eq!(frames.len(), 2, "尾段不足一帧应丢弃");
        assert!(audio_chunks_to_frames(&pcm, 0).is_err());
        assert!(audio_chunks_to_frames(&[], 100).expect("empty").is_empty());
    }
}

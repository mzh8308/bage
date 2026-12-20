//! `wss://dict-typeless.youdao.com/ws/v1/realtime` 帧编解码（**Observed**）。
//!
//! 证据来源：`reference/original-app/frontend/assets_index-Cpn7q-wO.js`（1.3.2 产物）：
//!
//! - 协议版本常量 `At = 1`，控制帧带 `v` 字段。
//! - 控制帧形状：`{v, type, requestId, utteranceId, payload}`，
//!   `type` 取值 `utterance.start` / `utterance.end` / `utterance.cancel`。
//! - 音频：`socket.binaryType = "arraybuffer"`，PCM 帧以 **二进制** 消息发送；
//!   采样率 16000、单声道、PCM16；服务端票据 `audioPolicy.recommendedFrameDurationMs = 40`
//!   （1280 字节/帧），单帧上限 `maxAudioFrameBytes = 65536`。
//! - 心跳：应用层文本帧 `{v:1, type:"ping", requestId, payload:{}}`，
//!   间隔取自票据 `connectionPolicy.heartbeatIntervalMs`（默认 20s）。
//! - `utterance.end` 的 payload 为 `{audioBytesSent, audioDurationMs}`。
//! - 下行事件形状：`{type, payload, eventId, timestamp}`；
//!   事件类型见 [`ServerEvent`]，终态为 `transcript.final` / `generation.completed` /
//!   `audio.stored` / `utterance.completed`。
//! - 关闭码：4001 空闲超时、4002 被新连接替换、4003 连接租约丢失。

use serde_json::{json, Value};

use crate::error::{BsError, Result};

/// 协议版本（Observed：`At = 1`）。
pub const PROTOCOL_VERSION: u32 = 1;

/// 音频采样率（Observed：`Nc = 16000`）。
pub const SAMPLE_RATE_HZ: u32 = 16_000;

/// 声道数（Observed）。
pub const CHANNELS: u8 = 1;

/// 推荐帧时长（Observed：票据 `audioPolicy.recommendedFrameDurationMs = 40` 毫秒）。
pub const FRAME_DURATION_MS: u32 = 40;

/// 单帧字节数：16000 Hz × 2 字节 × 0.04 s = 1280。
pub const AUDIO_FRAME_BYTES: usize = 1_280;

/// 服务端允许的单帧最大字节数（Observed：票据 `audioPolicy.maxAudioFrameBytes = 65536`）。
pub const MAX_AUDIO_FRAME_BYTES: usize = 65_536;

/// 音频编码标识（Observed）。
pub const AUDIO_ENCODING: &str = "PCM_S16LE";

/// WS 关闭码（Observed）。
pub const CLOSE_IDLE_TIMEOUT: u16 = 4001;
pub const CLOSE_REPLACED_BY_NEW_CONNECTION: u16 = 4002;
pub const CLOSE_CONNECTION_LEASE_LOST: u16 = 4003;

/// 下发到服务端的操作类型（Observed：`this.operation = mode === "translate" ? "TRANSLATE" : "POLISH"`）。
///
/// 听写与划词提问都走 `POLISH`，只有翻译模式用 `TRANSLATE`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Operation {
    Polish,
    Translate,
}

/// `utterance.start` 的 payload（Observed：`buildStartPayload`）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartPayload {
    pub operation: Operation,
    #[serde(default = "default_source_language")]
    pub source_language: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub target_language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub selected_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub scene: Option<Scene>,
    pub audio: AudioFormat,
}

fn default_source_language() -> String {
    "AUTO".to_string()
}

/// 采集场景（Observed：`scene.appName/bundleId/windowType`）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scene {
    pub app_name: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub bundle_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub window_type: Option<String>,
}

/// 音频参数（Observed：`audio: {encoding, sampleRateHz, channels}`）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioFormat {
    pub encoding: String,
    pub sample_rate_hz: u32,
    pub channels: u8,
}

impl Default for AudioFormat {
    fn default() -> Self {
        Self {
            encoding: AUDIO_ENCODING.to_string(),
            sample_rate_hz: SAMPLE_RATE_HZ,
            channels: CHANNELS,
        }
    }
}

impl StartPayload {
    /// 构造一个使用默认音频参数的 payload。`target_language` 仅在翻译模式下必填。
    pub fn new(operation: Operation, target_language: Option<String>) -> Result<Self> {
        let target = target_language
            .as_ref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        match operation {
            Operation::Translate if target.is_none() => {
                return Err(BsError::Protocol("翻译模式必须指定目标语言".into()))
            }
            Operation::Translate if target.as_deref().unwrap_or_default().len() > 64 => {
                return Err(BsError::Protocol("目标语言长度超过 64".into()))
            }
            _ => {}
        }
        Ok(Self {
            operation,
            source_language: default_source_language(),
            target_language: if operation == Operation::Translate {
                target
            } else {
                None
            },
            selected_text: None,
            scene: None,
            audio: AudioFormat::default(),
        })
    }
}

/// `utterance.end` 的 payload（Observed：`{audioBytesSent, audioDurationMs}`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EndPayload {
    pub audio_bytes_sent: u64,
    pub audio_duration_ms: u64,
}

impl EndPayload {
    /// 由已发送的 PCM16 单声道 16kHz 字节数推算时长（每毫秒 32 字节）。
    pub fn from_bytes(audio_bytes_sent: u64) -> Self {
        Self {
            audio_bytes_sent,
            audio_duration_ms: audio_bytes_sent / 32,
        }
    }
}

/// 上行控制帧（Observed 形状）。
#[derive(Debug, Clone, PartialEq)]
pub enum ClientControl {
    /// `type = "utterance.start"`
    UtteranceStart {
        request_id: String,
        utterance_id: String,
        payload: StartPayload,
    },
    /// `type = "utterance.end"`，payload 为 [`EndPayload`]
    UtteranceEnd {
        request_id: String,
        utterance_id: String,
        payload: Value,
    },
    /// `type = "utterance.cancel"`
    UtteranceCancel {
        request_id: String,
        utterance_id: String,
    },
}

impl ClientControl {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::UtteranceStart { .. } => "utterance.start",
            Self::UtteranceEnd { .. } => "utterance.end",
            Self::UtteranceCancel { .. } => "utterance.cancel",
        }
    }

    fn ids(&self) -> (&str, &str) {
        match self {
            Self::UtteranceStart {
                request_id,
                utterance_id,
                ..
            }
            | Self::UtteranceEnd {
                request_id,
                utterance_id,
                ..
            }
            | Self::UtteranceCancel {
                request_id,
                utterance_id,
            } => (request_id, utterance_id),
        }
    }

    fn payload(&self) -> Result<Value> {
        match self {
            Self::UtteranceStart { payload, .. } => serde_json::to_value(payload)
                .map_err(|e| BsError::Protocol(format!("start payload 序列化失败: {}", e))),
            Self::UtteranceEnd { payload, .. } => Ok(payload.clone()),
            Self::UtteranceCancel { .. } => Ok(json!({})),
        }
    }
}

/// 编码控制帧为文本 JSON：`{v, type, requestId, utteranceId, payload}`。
pub fn encode_control_frame(control: &ClientControl) -> Result<String> {
    let (request_id, utterance_id) = control.ids();
    if request_id.trim().is_empty() || utterance_id.trim().is_empty() {
        return Err(BsError::Protocol("requestId/utteranceId 不能为空".into()));
    }
    let frame = json!({
        "v": PROTOCOL_VERSION,
        "type": control.kind(),
        "requestId": request_id,
        "utteranceId": utterance_id,
        "payload": control.payload()?,
    });
    serde_json::to_string(&frame).map_err(|e| BsError::Protocol(format!("控制帧序列化失败: {}", e)))
}

/// 编码应用层心跳帧：`{v:1, type:"ping", requestId, payload:{}}`（无 `utteranceId`）。
pub fn encode_ping_frame(request_id: &str) -> Result<String> {
    if request_id.trim().is_empty() {
        return Err(BsError::Protocol("requestId 不能为空".into()));
    }
    let frame = json!({
        "v": PROTOCOL_VERSION,
        "type": "ping",
        "requestId": request_id,
        "payload": {},
    });
    serde_json::to_string(&frame).map_err(|e| BsError::Protocol(format!("心跳帧序列化失败: {}", e)))
}

/// 校验单个音频帧长度：不为空，且不超过服务端允许的单帧上限。
pub fn validate_audio_frame(frame: &[u8]) -> Result<()> {
    if frame.is_empty() {
        return Err(BsError::Protocol("音频帧为空".into()));
    }
    if frame.len() > MAX_AUDIO_FRAME_BYTES {
        return Err(BsError::Protocol(format!(
            "音频帧超长：{} > {}",
            frame.len(),
            MAX_AUDIO_FRAME_BYTES
        )));
    }
    Ok(())
}

/// 按 1280 字节（40ms）切分 PCM16 单声道 16kHz 数据；尾帧允许短于整帧。
///
/// 音频帧直接以二进制消息发送，不做 base64 编码（Observed）。
pub fn split_audio_frames(pcm: &[u8]) -> Vec<&[u8]> {
    if pcm.is_empty() {
        return Vec::new();
    }
    pcm.chunks(AUDIO_FRAME_BYTES).collect()
}

/// 服务端推送的单条热词建议（`hot-word.suggestions`）。
#[derive(Debug, Clone, PartialEq)]
pub struct HotWordSuggestion {
    pub word: String,
    pub confidence: f64,
    pub reason_code: String,
}

/// 下行事件（Observed：`type` + `payload`）。
#[derive(Debug, Clone, PartialEq)]
pub enum ServerEvent {
    /// `utterance.created/ready/state/resumed/finalizing/...` 等会话类事件
    Utterance { kind: String, payload: Value },
    /// `transcript.partial`：`payload.revision` + `payload.fullText`
    TranscriptPartial {
        revision: i64,
        full_text: String,
        payload: Value,
    },
    /// `transcript.final`：`payload.fullText` 或 `payload.rawText`
    TranscriptFinal { text: String, payload: Value },
    /// `generation.started`
    GenerationStarted {
        operation: Option<String>,
        payload: Value,
    },
    /// `generation.completed`：`payload.resultText/generationId/operation/billedChars`
    GenerationCompleted {
        result_text: String,
        generation_id: String,
        operation: String,
        billed_chars: i64,
        payload: Value,
    },
    /// `generation.failed`：`payload.code/message/retryable/retryAfterMs`
    GenerationFailed {
        code: String,
        message: String,
        retryable: bool,
        payload: Value,
    },
    /// `audio.stored`
    AudioStored { payload: Value },
    /// `hot-word.suggestions`：服务端根据用户改字纠错推回的候选热词。
    HotWordSuggestions {
        event_id: String,
        correction_id: String,
        generation_id: String,
        suggestions: Vec<HotWordSuggestion>,
    },
    /// `error`
    Error {
        code: String,
        message: String,
        retryable: bool,
    },
    /// 未识别事件：保留原始类型名，不中断连接。
    Unknown { kind: String },
}

impl ServerEvent {
    /// 终态事件（Observed：`transcript.final` / `generation.completed` /
    /// `audio.stored` / `utterance.completed`）。
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::TranscriptFinal { .. }
                | Self::GenerationCompleted { .. }
                | Self::AudioStored { .. }
        ) || matches!(self, Self::Utterance { kind, .. } if kind.as_str() == "utterance.completed")
    }

    pub fn kind(&self) -> &str {
        match self {
            Self::Utterance { kind, .. } => kind,
            Self::TranscriptPartial { .. } => "transcript.partial",
            Self::TranscriptFinal { .. } => "transcript.final",
            Self::GenerationStarted { .. } => "generation.started",
            Self::GenerationCompleted { .. } => "generation.completed",
            Self::GenerationFailed { .. } => "generation.failed",
            Self::AudioStored { .. } => "audio.stored",
            Self::HotWordSuggestions { .. } => "hot-word.suggestions",
            Self::Error { .. } => "error",
            Self::Unknown { kind } => kind,
        }
    }
}

fn require_str(payload: &Value, key: &str) -> Option<String> {
    payload.get(key).and_then(Value::as_str).map(str::to_string)
}

/// 解析下行帧。空帧与非法 JSON 返回错误；未知 `type` 归入 [`ServerEvent::Unknown`]。
pub fn decode_server_frame(text: &str) -> Result<ServerEvent> {
    if text.trim().is_empty() {
        return Err(BsError::Protocol("空 WS 帧".into()));
    }
    let frame: Value = serde_json::from_str(text)
        .map_err(|e| BsError::Protocol(format!("WS 帧解析失败: {}", e)))?;
    let kind = frame
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| BsError::Protocol("WS 帧缺少 type".into()))?
        .to_string();
    let payload = frame.get("payload").cloned().unwrap_or(Value::Null);

    match kind.as_str() {
        "transcript.partial" => {
            let full_text = require_str(&payload, "fullText")
                .ok_or_else(|| BsError::Protocol("transcript.partial 缺少 fullText".into()))?;
            let revision = payload
                .get("revision")
                .and_then(Value::as_i64)
                .unwrap_or(-1);
            Ok(ServerEvent::TranscriptPartial {
                revision,
                full_text,
                payload,
            })
        }
        "transcript.final" => {
            let text = require_str(&payload, "fullText")
                .or_else(|| require_str(&payload, "rawText"))
                .ok_or_else(|| BsError::Protocol("transcript.final 缺少 rawText".into()))?;
            Ok(ServerEvent::TranscriptFinal { text, payload })
        }
        "generation.started" => Ok(ServerEvent::GenerationStarted {
            operation: require_str(&payload, "operation"),
            payload,
        }),
        "generation.completed" => {
            let result_text = require_str(&payload, "resultText")
                .ok_or_else(|| BsError::Protocol("generation.completed 缺少 resultText".into()))?;
            let generation_id = require_str(&payload, "generationId").ok_or_else(|| {
                BsError::Protocol("generation.completed 缺少 generationId".into())
            })?;
            let operation = require_str(&payload, "operation")
                .ok_or_else(|| BsError::Protocol("generation.completed 缺少 operation".into()))?;
            if operation != "POLISH" && operation != "TRANSLATE" {
                return Err(BsError::Protocol(format!(
                    "generation.completed operation 非法: {}",
                    operation
                )));
            }
            let billed_chars = payload
                .get("billedChars")
                .and_then(Value::as_i64)
                .filter(|n| *n >= 0)
                .ok_or_else(|| BsError::Protocol("generation.completed 缺少 billedChars".into()))?;
            Ok(ServerEvent::GenerationCompleted {
                result_text,
                generation_id,
                operation,
                billed_chars,
                payload,
            })
        }
        "generation.failed" => Ok(ServerEvent::GenerationFailed {
            code: require_str(&payload, "code").unwrap_or_default(),
            message: require_str(&payload, "message").unwrap_or_default(),
            retryable: payload
                .get("retryable")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            payload,
        }),
        "audio.stored" => Ok(ServerEvent::AudioStored { payload }),
        "hot-word.suggestions" => {
            let event_id = frame
                .get("eventId")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_string();
            let correction_id = require_str(&payload, "correctionId").unwrap_or_default();
            let generation_id = require_str(&payload, "generationId").unwrap_or_default();
            let suggestions = payload
                .get("suggestions")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            let word = item.get("word").and_then(Value::as_str)?.trim();
                            if word.is_empty() || word.chars().count() > 100 {
                                return None;
                            }
                            let confidence = item
                                .get("confidence")
                                .and_then(Value::as_f64)
                                .unwrap_or(1.0);
                            if !(0.0..=1.0).contains(&confidence) {
                                return None;
                            }
                            let reason_code = item
                                .get("reasonCode")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .unwrap_or_default()
                                .to_string();
                            Some(HotWordSuggestion {
                                word: word.to_string(),
                                confidence,
                                reason_code,
                            })
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            Ok(ServerEvent::HotWordSuggestions {
                event_id,
                correction_id,
                generation_id,
                suggestions,
            })
        }
        "error" => Ok(ServerEvent::Error {
            code: require_str(&payload, "code").unwrap_or_default(),
            message: require_str(&payload, "message").unwrap_or_default(),
            retryable: payload
                .get("retryable")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }),
        other if other.starts_with("utterance.") => Ok(ServerEvent::Utterance {
            kind: other.to_string(),
            payload,
        }),
        other => Ok(ServerEvent::Unknown {
            kind: other.to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_utterance_start_frame() {
        let payload = StartPayload::new(Operation::Polish, None).expect("payload");
        let control = ClientControl::UtteranceStart {
            request_id: "req-1".into(),
            utterance_id: "utt-1".into(),
            payload,
        };
        let text = encode_control_frame(&control).expect("encode");
        let value: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["v"], 1);
        assert_eq!(value["type"], "utterance.start");
        assert_eq!(value["requestId"], "req-1");
        assert_eq!(value["utteranceId"], "utt-1");
        assert_eq!(value["payload"]["operation"], "POLISH");
        assert_eq!(value["payload"]["sourceLanguage"], "AUTO");
        assert!(value["payload"].get("targetLanguage").is_none());
        assert_eq!(value["payload"]["audio"]["encoding"], "PCM_S16LE");
        assert_eq!(value["payload"]["audio"]["sampleRateHz"], 16000);
        assert_eq!(value["payload"]["audio"]["channels"], 1);
    }

    #[test]
    fn encode_utterance_end_and_cancel() {
        let end = ClientControl::UtteranceEnd {
            request_id: "req-2".into(),
            utterance_id: "utt-2".into(),
            payload: json!({}),
        };
        let value: Value =
            serde_json::from_str(&encode_control_frame(&end).expect("end")).expect("json");
        assert_eq!(value["type"], "utterance.end");
        assert_eq!(value["v"], 1);

        let cancel = ClientControl::UtteranceCancel {
            request_id: "req-3".into(),
            utterance_id: "utt-3".into(),
        };
        let value: Value =
            serde_json::from_str(&encode_control_frame(&cancel).expect("cancel")).expect("json");
        assert_eq!(value["type"], "utterance.cancel");
        assert_eq!(value["payload"], json!({}));
    }

    #[test]
    fn reject_empty_ids() {
        let control = ClientControl::UtteranceCancel {
            request_id: "".into(),
            utterance_id: "utt".into(),
        };
        assert!(encode_control_frame(&control).is_err());
    }

    #[test]
    fn translate_requires_target_language() {
        assert!(StartPayload::new(Operation::Translate, None).is_err());
        assert!(StartPayload::new(Operation::Translate, Some("  ".into())).is_err());
        assert!(StartPayload::new(Operation::Translate, Some("ja".into())).is_ok());
        assert!(StartPayload::new(Operation::Polish, Some("ja".into()))
            .expect("polish")
            .target_language
            .is_none());
    }

    #[test]
    fn split_audio_frames_covers_tail() {
        assert_eq!(AUDIO_FRAME_BYTES, 1_280);
        let pcm = vec![0u8; AUDIO_FRAME_BYTES * 2 + 100];
        let frames = split_audio_frames(&pcm);
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0].len(), AUDIO_FRAME_BYTES);
        assert_eq!(frames[2].len(), 100);
        assert!(split_audio_frames(&[]).is_empty());
    }

    #[test]
    fn validate_audio_frame_bounds() {
        assert!(validate_audio_frame(&vec![0u8; AUDIO_FRAME_BYTES]).is_ok());
        assert!(validate_audio_frame(&[0u8; 100]).is_ok());
        assert!(validate_audio_frame(&[]).is_err());
        assert!(validate_audio_frame(&vec![0u8; MAX_AUDIO_FRAME_BYTES]).is_ok());
        assert!(validate_audio_frame(&vec![0u8; MAX_AUDIO_FRAME_BYTES + 1]).is_err());
    }

    #[test]
    fn encode_ping_and_end_payload() {
        let ping = encode_ping_frame("req-ping").expect("ping");
        let value: Value = serde_json::from_str(&ping).expect("json");
        assert_eq!(value["v"], 1);
        assert_eq!(value["type"], "ping");
        assert_eq!(value["requestId"], "req-ping");
        assert_eq!(value["payload"], json!({}));
        assert!(value.get("utteranceId").is_none());

        let end = EndPayload::from_bytes(123_648);
        assert_eq!(end.audio_bytes_sent, 123_648);
        assert_eq!(end.audio_duration_ms, 3_864);
        let value = serde_json::to_value(end).expect("end");
        assert_eq!(value["audioBytesSent"], 123_648);
        assert_eq!(value["audioDurationMs"], 3_864);
    }

    #[test]
    fn decode_generation_failed_carries_message() {
        let raw = r#"{"v":1,"type":"generation.failed","eventId":"e1","timestamp":"2026-12-18T00:00:00Z","payload":{"generationId":"g1","operation":"POLISH","code":"ASR_EMPTY_RESULT","message":"这次没有得到可用的文字，请确认录音内容后再试。","retryable":false,"retryAfterMs":0}}"#;
        match decode_server_frame(raw).expect("failed") {
            ServerEvent::GenerationFailed {
                code,
                message,
                retryable,
                ..
            } => {
                assert_eq!(code, "ASR_EMPTY_RESULT");
                assert!(message.contains("没有得到可用的文字"));
                assert!(!retryable);
            }
            other => panic!("unexpected: {:?}", other),
        }
    }

    #[test]
    fn decode_transcript_partial_and_final() {
        let p = decode_server_frame(
            r#"{"type":"transcript.partial","payload":{"revision":3,"fullText":"你好"},"eventId":"e1","timestamp":"2026-12-17T00:00:00Z"}"#,
        )
        .expect("partial");
        match p {
            ServerEvent::TranscriptPartial {
                revision,
                full_text,
                ..
            } => {
                assert_eq!(revision, 3);
                assert_eq!(full_text, "你好");
            }
            other => panic!("unexpected: {:?}", other),
        }

        let f =
            decode_server_frame(r#"{"type":"transcript.final","payload":{"rawText":"你好世界"}}"#)
                .expect("final");
        assert_eq!(
            f,
            ServerEvent::TranscriptFinal {
                text: "你好世界".into(),
                payload: json!({"rawText": "你好世界"})
            }
        );
    }

    #[test]
    fn decode_generation_completed() {
        let e = decode_server_frame(
            r#"{"type":"generation.completed","payload":{"resultText":"润色后","generationId":"g1","operation":"POLISH","billedChars":12}}"#,
        )
        .expect("completed");
        match e {
            ServerEvent::GenerationCompleted {
                result_text,
                generation_id,
                operation,
                billed_chars,
                ..
            } => {
                assert_eq!(result_text, "润色后");
                assert_eq!(generation_id, "g1");
                assert_eq!(operation, "POLISH");
                assert_eq!(billed_chars, 12);
            }
            other => panic!("unexpected: {:?}", other),
        }
    }

    #[test]
    fn decode_generation_completed_rejects_bad_operation() {
        let raw = r#"{"type":"generation.completed","payload":{"resultText":"x","generationId":"g","operation":"DICTATE","billedChars":1}}"#;
        assert!(decode_server_frame(raw).is_err());
    }

    #[test]
    fn decode_error_and_unknown() {
        let e = decode_server_frame(
            r#"{"type":"error","payload":{"code":"TICKET_SIGNATURE_INVALID","message":"bad","retryable":true}}"#,
        )
        .expect("error");
        assert_eq!(
            e,
            ServerEvent::Error {
                code: "TICKET_SIGNATURE_INVALID".into(),
                message: "bad".into(),
                retryable: true
            }
        );
        assert_eq!(
            decode_server_frame(r#"{"type":"brand.new","payload":{}}"#).expect("unknown"),
            ServerEvent::Unknown {
                kind: "brand.new".into()
            }
        );
    }

    #[test]
    fn decode_rejects_bad_input() {
        assert!(decode_server_frame("").is_err());
        assert!(decode_server_frame("not json").is_err());
        assert!(decode_server_frame(r#"{"payload":{}}"#).is_err());
        assert!(decode_server_frame(r#"{"type":"transcript.final","payload":{}}"#).is_err());
    }

    #[test]
    fn terminal_event_detection() {
        let final_ev =
            decode_server_frame(r#"{"type":"transcript.final","payload":{"rawText":"x"}}"#)
                .expect("final");
        assert!(final_ev.is_terminal());
        let partial =
            decode_server_frame(r#"{"type":"transcript.partial","payload":{"fullText":"x"}}"#)
                .expect("partial");
        assert!(!partial.is_terminal());
        let done = decode_server_frame(r#"{"type":"utterance.completed","payload":{}}"#)
            .expect("completed");
        assert!(done.is_terminal());
        let ready =
            decode_server_frame(r#"{"type":"utterance.ready","payload":{}}"#).expect("ready");
        assert!(!ready.is_terminal());
        assert_eq!(ready.kind(), "utterance.ready");
    }

    #[test]
    fn decode_hot_word_suggestions_event() {
        let raw = r#"{"v":1,"type":"hot-word.suggestions","eventId":"ev1","sessionId":"s1","payload":{"correctionId":"c1","generationId":"g1","suggestions":[{"word":"叭哥说","confidence":0.92,"reasonCode":"USER_EDIT"},{"word":"","confidence":0.5,"reasonCode":"EMPTY"}]}}"#;
        let ev = decode_server_frame(raw).unwrap();
        match ev {
            ServerEvent::HotWordSuggestions {
                event_id,
                correction_id,
                generation_id,
                suggestions,
            } => {
                assert_eq!(event_id, "ev1");
                assert_eq!(correction_id, "c1");
                assert_eq!(generation_id, "g1");
                assert_eq!(suggestions.len(), 1);
                assert_eq!(suggestions[0].word, "叭哥说");
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}

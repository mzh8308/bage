//! 听写主链路（P2）：取票 → 建连 → 采集推流 → 收事件 → 结束 → 落历史 → 自动粘贴。
//!
//! 平台无关；采集由 [`crate::audio::capture`] 提供，粘贴由 [`crate::clipboard`] 提供。
//! 上层（GPUI/托盘）只负责触发与展示，不重复实现协议时序。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::api::client::ApiClient;
use crate::audio::capture::{self, CaptureMessage, CaptureOptions};
use crate::error::{BsError, Result};
use crate::protocol::ticket::{RequestMeta, SignContext};
use crate::protocol::ws::{Operation, ServerEvent, StartPayload};
use crate::realtime::RealtimeSession;
use crate::store::{HistoryRow, HistoryStore};

/// 一次听写的运行参数。
#[derive(Debug, Clone)]
pub struct PipelineConfig {
    pub operation: Operation,
    pub target_language: Option<String>,
    pub auto_paste: bool,
    pub keep_history: bool,
    /// 听写模式下去掉结尾句号（对应设置 `removeTrailingPeriod`）。
    pub remove_trailing_period: bool,
    /// 口述时使用大模型润色结果（对应设置 `smartPolish`）；关闭时保留原始转写。
    pub smart_polish: bool,
    /// 耳语模式：降低采集增益（对应设置 `whisperMode`）。
    pub whisper_mode: bool,
    /// 划词内容（问答模式作为上下文随起播消息上报）。
    pub selected_text: Option<String>,
    /// 历史库归属账号（`legacy:<id>` 或云端账号 id）。
    pub account: String,
    /// 历史记录的 mode 字段（原版 `dictate` / `translate` / `ask`）。
    pub mode_label: String,
    /// 单次录音上限，超时自动结束。
    pub max_duration: Duration,
    /// `utterance.end` 之后等待终态的上限。
    pub finalize_timeout: Duration,
    /// 指定输入设备名子串；`None` 用系统默认。
    pub device_name: Option<String>,
    /// 按下热键瞬间记录的外部前台窗口句柄（Windows HWND），用于防止本进程误抢焦点导致粘贴落空。
    pub target_window: Option<isize>,
    /// 自测用：用 PCM 文件代替麦克风输入。
    pub pcm_file: Option<std::path::PathBuf>,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            operation: Operation::Polish,
            target_language: None,
            auto_paste: true,
            keep_history: true,
            remove_trailing_period: false,
            smart_polish: true,
            whisper_mode: false,
            selected_text: None,
            account: "legacy:local".into(),
            mode_label: "dictate".into(),
            max_duration: Duration::from_secs(120),
            finalize_timeout: Duration::from_secs(8),
            device_name: None,
            target_window: None,
            pcm_file: None,
        }
    }
}

/// 链路进度回调事件（供 UI 渲染浮层/实时字幕）。
#[derive(Debug, Clone)]
pub enum PipelineUpdate {
    Capturing {
        device: String,
        sample_rate: u32,
        channels: u16,
    },
    /// 实时音频电平（归一化 RMS，范围 0.0–1.0），用于驱动浮层波形与低音量提示。
    AudioLevel {
        rms: f32,
    },
    Connected,
    Started {
        request_id: String,
    },
    Partial {
        text: String,
    },
    Final {
        text: String,
    },
    /// 服务端给出的润色/翻译结果。
    Generated {
        text: String,
    },
    Finalizing,
    Pasted,
    HistorySaved {
        id: String,
    },
}

/// 一次听写的结果。
#[derive(Debug, Clone, Default)]
pub struct DictationOutcome {
    /// 原始转写（`transcript.final`）。
    pub transcript: String,
    /// 润色/翻译结果（`generation.completed`，若有）。
    pub generated: Option<String>,
    /// 最终写回剪贴板/输入框的文本。
    pub output: String,
    pub history_id: Option<String>,
    pub utterances: usize,
    pub duration_ms: i64,
}

/// 执行一次完整听写（不复用外部连接）。
///
/// - `stop` 置位表示「松开热键/结束说话」：停止采集并让服务端立即收尾，仍等待最终结果；
/// - `cancelled` 置位表示硬取消：直接取消会话并返回错误。
#[allow(clippy::too_many_arguments)]
pub async fn run_dictation<F>(
    client: &ApiClient,
    ctx: &SignContext,
    meta: &RequestMeta,
    config: &PipelineConfig,
    history: Option<&HistoryStore>,
    stop: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    on_update: F,
) -> Result<DictationOutcome>
where
    F: FnMut(PipelineUpdate),
{
    let mut ephemeral = None;
    run_dictation_with_session(
        client,
        ctx,
        meta,
        config,
        history,
        &mut ephemeral,
        stop,
        cancelled,
        on_update,
    )
    .await
}

/// 执行一次完整听写，并优先复用 `session_slot` 中已预热的 WebSocket 长连接。
///
/// 复用连接可省去每次按下热键时的取票 HTTP RTT 与 TCP/TLS/WS 握手（约 300–700ms）；
/// 若旧连接已断开或服务端空闲超时，则自动重新取票建连。
#[allow(clippy::too_many_arguments)]
pub async fn run_dictation_with_session<F>(
    client: &ApiClient,
    ctx: &SignContext,
    meta: &RequestMeta,
    config: &PipelineConfig,
    history: Option<&HistoryStore>,
    session_slot: &mut Option<RealtimeSession>,
    stop: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    mut on_update: F,
) -> Result<DictationOutcome>
where
    F: FnMut(PipelineUpdate),
{
    let started_at = std::time::Instant::now();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut controller = capture::spawn(
        CaptureOptions {
            device_name: config.device_name.clone(),
            target_rate: crate::protocol::ws::SAMPLE_RATE_HZ,
            gain: if config.whisper_mode { 0.5 } else { 1.0 },
            pcm_file: config.pcm_file.clone(),
        },
        tx,
    )?;

    let result = run_session(
        client,
        ctx,
        meta,
        config,
        session_slot,
        &mut controller,
        &mut rx,
        &stop,
        &cancelled,
        &mut on_update,
    )
    .await;

    controller.stop();

    let mut outcome = result?;
    outcome.duration_ms = started_at.elapsed().as_millis() as i64;

    if outcome.output.is_empty() {
        return Err(BsError::Protocol("未收到任何转写文本".into()));
    }

    let mut paste_error = None;
    if config.auto_paste {
        // 先粘贴再写库：写库失败也不影响已经识别出的文本输出。
        match crate::clipboard::paste_text_to(&outcome.output, config.target_window).await {
            Ok(_) => on_update(PipelineUpdate::Pasted),
            Err(err) => paste_error = Some(err),
        }
    }

    if config.keep_history {
        if let Some(store) = history {
            let row = build_history_row(&outcome, config);
            store.upsert_history(&row)?;
            on_update(PipelineUpdate::HistorySaved { id: row.id.clone() });
            outcome.history_id = Some(row.id);
        }
    }

    if let Some(err) = paste_error {
        return Err(err);
    }

    Ok(outcome)
}

#[allow(clippy::too_many_arguments)]
async fn run_session<F>(
    client: &ApiClient,
    ctx: &SignContext,
    meta: &RequestMeta,
    config: &PipelineConfig,
    session_slot: &mut Option<RealtimeSession>,
    controller: &mut capture::CaptureController,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<CaptureMessage>,
    stop: &Arc<AtomicBool>,
    cancelled: &Arc<AtomicBool>,
    on_update: &mut F,
) -> Result<DictationOutcome>
where
    F: FnMut(PipelineUpdate),
{
    let mut payload = StartPayload::new(config.operation, config.target_language.clone())?;
    payload.selected_text = config
        .selected_text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(4_000).collect());

    // 优先复用预热的 WS 连接；若连接已失效则透明重建。
    let (mut session, request_id, mut reused_warm) = match session_slot.take() {
        Some(mut warm) if !warm.is_closed() => {
            warm.reset_utterance();
            match warm.start_utterance(payload.clone()).await {
                Ok(request_id) => {
                    on_update(PipelineUpdate::Connected);
                    (warm, request_id, true)
                }
                Err(_) => {
                    let _ = warm.close().await;
                    let (s, req) =
                        connect_and_start(client, ctx, meta, payload.clone(), on_update).await?;
                    (s, req, false)
                }
            }
        }
        Some(warm) => {
            let _ = warm.close().await;
            let (s, req) = connect_and_start(client, ctx, meta, payload.clone(), on_update).await?;
            (s, req, false)
        }
        None => {
            let (s, req) = connect_and_start(client, ctx, meta, payload.clone(), on_update).await?;
            (s, req, false)
        }
    };
    on_update(PipelineUpdate::Started { request_id });

    let mut outcome = DictationOutcome::default();
    let mut audio_ended = false;
    // 服务端 ASR 建连完成前不能发音频（Observed：否则返回 AUDIO_BEFORE_READY）。
    let mut ready = false;
    let mut end_requested = false;
    let mut end_sent = false;
    let mut pending_audio: Vec<Vec<u8>> = Vec::new();
    let mut finalize_deadline: Option<tokio::time::Instant> = None;
    let ready_deadline = tokio::time::Instant::now() + Duration::from_secs(12);
    let max_deadline = tokio::time::Instant::now() + config.max_duration;
    let heartbeat_period = session.heartbeat_interval();
    let mut heartbeat = tokio::time::interval_at(
        tokio::time::Instant::now() + heartbeat_period,
        heartbeat_period,
    );
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut keep_alive = false;

    loop {
        if cancelled.load(Ordering::SeqCst) {
            let _ = session.cancel_utterance().await;
            let _ = session.close().await;
            return Err(BsError::Protocol("听写已取消".into()));
        }
        if !ready && tokio::time::Instant::now() >= ready_deadline {
            let _ = session.cancel_utterance().await;
            let _ = session.close().await;
            return Err(BsError::Protocol(
                "语音服务连接超时，请检查网络后重试".into(),
            ));
        }
        if !audio_ended
            && (stop.load(Ordering::SeqCst) || tokio::time::Instant::now() >= max_deadline)
        {
            // 先停采集并排空尾部帧（AudioFramer::flush 的不足一帧残音），再通知服务端结束。
            controller.stop();
            while let Ok(message) = rx.try_recv() {
                match message {
                    CaptureMessage::Frame(frame) => {
                        if ready {
                            session.send_audio(&frame).await?;
                        } else {
                            pending_audio.push(frame);
                        }
                    }
                    CaptureMessage::Error(err) => return Err(BsError::Audio(err)),
                    _ => {}
                }
            }
            audio_ended = true;
            end_requested = true;
            finalize_deadline = Some(tokio::time::Instant::now() + config.finalize_timeout);
            on_update(PipelineUpdate::Finalizing);
        }
        if end_requested && !end_sent && ready {
            if !pending_audio.is_empty() {
                session.send_audio_batch(&pending_audio).await?;
                pending_audio.clear();
            }
            session.end_utterance().await?;
            end_sent = true;
        }

        tokio::select! {
            biased;
            message = rx.recv(), if !audio_ended => {
                match message {
                    Some(CaptureMessage::Started { device, sample_rate, channels }) => {
                        on_update(PipelineUpdate::Capturing { device, sample_rate, channels });
                    }
                    Some(CaptureMessage::Frame(frame)) => {
                        on_update(PipelineUpdate::AudioLevel { rms: pcm16le_rms(&frame) });
                        if ready {
                            session.send_audio(&frame).await?;
                        } else {
                            // 等服务端 utterance.ready 期间先缓存，避免 AUDIO_BEFORE_READY。
                            pending_audio.push(frame);
                        }
                    }
                    Some(CaptureMessage::Error(err)) => {
                        return Err(BsError::Audio(err));
                    }
                    None => {
                        // 采集线程结束：主动收尾
                        if !audio_ended {
                            audio_ended = true;
                            end_requested = true;
                            finalize_deadline = Some(tokio::time::Instant::now() + config.finalize_timeout);
                            on_update(PipelineUpdate::Finalizing);
                        }
                    }
                }
            }
            event = session.next_event() => {
                // 复用预热连接时，若在 utterance.ready 之前遇到旧连接关闭/报错（如 4001 空闲断开
                // 或 UTTERANCE_ALREADY_ACTIVE），透明重建新连接并继续发送 pending_audio，对用户无感。
                let needs_reconnect = reused_warm
                    && !ready
                    && matches!(
                        &event,
                        Err(_) | Ok(None) | Ok(Some(ServerEvent::Error { .. }))
                    );
                if needs_reconnect {
                    let _ = session.close().await;
                    let (fresh, req) =
                        connect_and_start(client, ctx, meta, payload.clone(), on_update).await?;
                    session = fresh;
                    reused_warm = false;
                    on_update(PipelineUpdate::Started { request_id: req });
                    continue;
                }
                match event? {
                    Some(ServerEvent::Utterance { kind, .. }) if kind == "utterance.ready" => {
                        ready = true;
                        reused_warm = false;
                        if !pending_audio.is_empty() {
                            session.send_audio_batch(&pending_audio).await?;
                            pending_audio.clear();
                        }
                    }
                    Some(ServerEvent::TranscriptPartial { full_text, .. }) => {
                        on_update(PipelineUpdate::Partial { text: full_text });
                    }
                    Some(ServerEvent::TranscriptFinal { text, .. }) => {
                        outcome.utterances += 1;
                        append_transcript(&mut outcome.transcript, &text);
                        on_update(PipelineUpdate::Final {
                            text: outcome.transcript.clone(),
                        });
                        // 口述且关闭「智能润色」且已请求结束时，拿到终态转写即可直接完成，无需等大模型。
                        if end_sent
                            && config.mode_label == "dictate"
                            && !config.smart_polish
                            && !outcome.transcript.trim().is_empty()
                        {
                            keep_alive = true;
                            break;
                        }
                    }
                    Some(ServerEvent::GenerationCompleted { result_text, .. }) => {
                        outcome.generated = Some(result_text.clone());
                        on_update(PipelineUpdate::Generated { text: result_text });
                        keep_alive = true;
                        break;
                    }
                    Some(ServerEvent::GenerationFailed {
                        code, message, ..
                    }) => {
                        if code == "ASR_EMPTY_RESULT" {
                            let detail = if message.trim().is_empty() {
                                "这次没有得到可用的文字，请确认录音内容后再试。".to_string()
                            } else {
                                message
                            };
                            return Err(BsError::Protocol(detail));
                        }
                        let detail = if message.trim().is_empty() {
                            code
                        } else {
                            format!("{message} ({code})")
                        };
                        return Err(BsError::Protocol(format!("润色/翻译失败: {}", detail)));
                    }
                    Some(ServerEvent::Error { code, message, .. }) => {
                        return Err(BsError::Protocol(format!("服务端错误 {}: {}", code, message)));
                    }
                    Some(_) => {}
                    None => {
                        // 连接关闭：有转写内容就按当前结果返回
                        break;
                    }
                }
            }
            _ = heartbeat.tick() => {
                // 应用层心跳（Observed：票据 connectionPolicy.heartbeatIntervalMs）
                let _ = session.ping().await;
            }
            _ = async {
                match finalize_deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                break;
            }
            // 定期回到循环顶部检查 stop / cancelled / max_duration（10ms 保证松手即响应）。
            _ = tokio::time::sleep(Duration::from_millis(10)) => {}
        }
    }

    if keep_alive && !session.is_closed() {
        *session_slot = Some(session);
    } else {
        let _ = session.close().await;
    }
    outcome.output = select_output(
        &outcome.transcript,
        outcome.generated.as_deref(),
        &config.mode_label,
        config.smart_polish,
    );
    outcome.output = post_process(
        &outcome.output,
        &config.mode_label,
        config.remove_trailing_period,
    );
    Ok(outcome)
}

async fn connect_and_start<F>(
    client: &ApiClient,
    ctx: &SignContext,
    meta: &RequestMeta,
    payload: StartPayload,
    on_update: &mut F,
) -> Result<(RealtimeSession, String)>
where
    F: FnMut(PipelineUpdate),
{
    let now_ms = chrono::Utc::now().timestamp_millis();
    let ticket = client.fetch_ticket(ctx, meta, now_ms).await?;
    let mut session = RealtimeSession::connect(ticket).await?;
    on_update(PipelineUpdate::Connected);
    let request_id = session.start_utterance(payload).await?;
    Ok((session, request_id))
}

/// 计算 PCM16LE 音频帧的归一化 RMS 电平（0.0–1.0）。
pub fn pcm16le_rms(frame: &[u8]) -> f32 {
    let samples = frame.len() / 2;
    if samples == 0 {
        return 0.0;
    }
    let mut sum_sq = 0.0f64;
    for chunk in frame.chunks_exact(2) {
        let s = i16::from_le_bytes([chunk[0], chunk[1]]) as f64 / i16::MAX as f64;
        sum_sq += s * s;
    }
    (sum_sq / samples as f64).sqrt().clamp(0.0, 1.0) as f32
}

/// 选择最终输出文本：
/// - 口述且关闭「智能润色」时用原始转写（无转写则仍用生成结果兜底）；
/// - 其余情况优先润色/翻译结果，无结果时回退转写。
fn select_output(
    transcript: &str,
    generated: Option<&str>,
    mode_label: &str,
    smart_polish: bool,
) -> String {
    let generated = generated.map(str::trim).filter(|s| !s.is_empty());
    if mode_label == "dictate" && !smart_polish && !transcript.trim().is_empty() {
        return transcript.to_string();
    }
    generated
        .map(str::to_string)
        .unwrap_or_else(|| transcript.to_string())
}

/// 后处理：去首尾空白；听写模式且开启设置时去掉结尾句号。
fn post_process(text: &str, mode_label: &str, remove_trailing_period: bool) -> String {
    let trimmed = text.trim();
    if mode_label == "dictate" && remove_trailing_period {
        return trimmed.trim_end_matches(['.', '。']).trim_end().to_string();
    }
    trimmed.to_string()
}

/// 把一段转写拼接到整段文本：空白忽略；中英/数字相邻时不加空格，英文/数字相邻补一个空格。
fn append_transcript(acc: &mut String, piece: &str) {
    let piece = piece.trim();
    if piece.is_empty() {
        return;
    }
    if !acc.is_empty() {
        let prev = acc.chars().last();
        let next = piece.chars().next();
        if prev.is_some_and(|c| c.is_ascii_alphanumeric())
            && next.is_some_and(|c| c.is_ascii_alphanumeric())
        {
            acc.push(' ');
        }
    }
    acc.push_str(piece);
}

fn build_history_row(outcome: &DictationOutcome, config: &PipelineConfig) -> HistoryRow {
    let id = uuid::Uuid::new_v4().to_string();
    let item = serde_json::json!({
        "id": id,
        "mode": config.mode_label,
        "text": outcome.output,
        "rawAsrText": outcome.transcript,
        "resultText": outcome.generated,
    });
    HistoryRow {
        account: config.account.clone(),
        id,
        // 对齐原版 SQLite history.sort_time 的微秒时间戳（16 位），保证与原版记录排序一致。
        sort_time: chrono::Utc::now().timestamp_micros(),
        mode: config.mode_label.clone(),
        characters: outcome.output.chars().count() as i64,
        duration_ms: Some(outcome.duration_ms),
        utterance_id: None,
        audio_file: None,
        item: item.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_sane() {
        let c = PipelineConfig::default();
        assert_eq!(c.max_duration, Duration::from_secs(120));
        assert!(c.auto_paste && c.keep_history);
        assert_eq!(c.mode_label, "dictate");
    }

    #[test]
    fn post_process_respects_trailing_period_setting() {
        assert_eq!(post_process("你好。", "dictate", true), "你好");
        assert_eq!(post_process(" 你好. ", "dictate", true), "你好");
        assert_eq!(post_process("你好。", "dictate", false), "你好。");
        assert_eq!(post_process(" 你好. ", "dictate", false), "你好.");
        assert_eq!(post_process("你好。", "translate", true), "你好。");
    }

    #[test]
    fn history_row_uses_output_and_counts_chars() {
        let outcome = DictationOutcome {
            transcript: "原始".into(),
            generated: Some("润色后".into()),
            output: "润色后".into(),
            duration_ms: 1234,
            ..Default::default()
        };
        let config = PipelineConfig {
            account: "legacy:test".into(),
            ..Default::default()
        };
        let row = build_history_row(&outcome, &config);
        assert_eq!(row.characters, 3);
        assert_eq!(row.mode, "dictate");
        assert_eq!(row.duration_ms, Some(1234));
        assert!(row.item.contains("润色后"));
        assert!(row.item.contains("原始"));
    }

    #[test]
    fn history_row_stores_text_even_without_generation() {
        let outcome = DictationOutcome {
            transcript: "只有转写".into(),
            output: "只有转写".into(),
            ..Default::default()
        };
        let row = build_history_row(&outcome, &PipelineConfig::default());
        assert_eq!(row.characters, 4);
        assert!(row.item.contains("只有转写"));
    }

    #[test]
    fn select_output_respects_smart_polish() {
        assert_eq!(
            select_output("原始转写", Some("润色结果"), "dictate", true),
            "润色结果"
        );
        assert_eq!(
            select_output("原始转写", Some("润色结果"), "dictate", false),
            "原始转写"
        );
        assert_eq!(select_output("原始转写", None, "dictate", true), "原始转写");
        assert_eq!(
            select_output("原始", Some("译文"), "translate", false),
            "译文"
        );
        assert_eq!(select_output("", Some("结果"), "dictate", false), "结果");
    }

    #[test]
    fn append_transcript_joins_multi_sentence() {
        let mut acc = String::new();
        append_transcript(&mut acc, "你好。");
        append_transcript(&mut acc, " 世界 ");
        assert_eq!(acc, "你好。世界");
        append_transcript(&mut acc, "");
        assert_eq!(acc, "你好。世界");

        let mut en = String::new();
        append_transcript(&mut en, "hello");
        append_transcript(&mut en, "world");
        assert_eq!(en, "hello world");

        let mut mixed = String::new();
        append_transcript(&mut mixed, "hello");
        append_transcript(&mut mixed, "世界");
        assert_eq!(mixed, "hello世界");
    }

    #[test]
    fn pcm16le_rms_measures_silence_and_signal() {
        assert_eq!(pcm16le_rms(&[]), 0.0);
        assert_eq!(pcm16le_rms(&[0u8; 64]), 0.0);
        let mut loud = Vec::new();
        for _ in 0..32 {
            loud.extend_from_slice(&(i16::MAX / 2).to_le_bytes());
        }
        let rms = pcm16le_rms(&loud);
        assert!((rms - 0.5).abs() < 0.02, "expected ~0.5, got {rms}");
    }
}

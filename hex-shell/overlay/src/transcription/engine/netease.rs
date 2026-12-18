//! 网易实时语音内核：不跑本地模型，把 16 kHz 单声道音频推给网易的 WebSocket
//! 实时接口，收回 partial / final 文字。取票、签名与帧格式都在 `bageshuo_rs`。
//!
//! 引擎线程是同步的，`bageshuo_rs` 是 tokio 异步的：这里起一条常驻线程跑
//! current_thread 运行时，两边用通道通信。引擎线程上只有等终态会阻塞。

use std::time::Duration;

use super::Partial;

/// 等服务端 `utterance.ready` 的上限。
const READY_TIMEOUT: Duration = Duration::from_secs(15);
/// `utterance.end` 之后等终态的上限：识别之后润色还要走一次大模型。
const FINALIZE_TIMEOUT: Duration = Duration::from_secs(20);
/// 整段补传时音频最多领先实时多久。票据的 `maxAudioLeadMs` 报 0 就取这个值；
/// 一次抓包样本是 3000。
const MAX_LEAD: Duration = Duration::from_millis(3_000);
/// 一帧 1280 字节是 40 ms 音频。
const FRAME_MS: u64 = 40;

pub(crate) use service::{NeteaseStream, enabled, transcribe_whole};

#[cfg(target_os = "windows")]
mod service {
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use bageshuo_rs::api::client::ApiClient;
    use bageshuo_rs::config::SettingsStore;
    use bageshuo_rs::protocol::ticket::{RequestMeta, SignContext};
    use bageshuo_rs::protocol::ws::{AUDIO_FRAME_BYTES, Operation, ServerEvent, StartPayload};
    use bageshuo_rs::realtime::RealtimeSession;
    use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

    use super::super::streaming::StreamFeed;
    use super::{FINALIZE_TIMEOUT, FRAME_MS, MAX_LEAD, READY_TIMEOUT};
    use crate::transcription::Heard;

    use super::Partial;

    type Outcome<T> = std::result::Result<T, String>;

    /// 网易内核是否启用：这个构建默认启用，`HEX_ENGINE=local` 切回本地模型。
    pub(crate) fn enabled() -> bool {
        static ENABLED: OnceLock<bool> = OnceLock::new();
        *ENABLED.get_or_init(|| {
            std::env::var_os("HEX_ENGINE").map_or(true, |value| value != "local")
        })
    }

    /// 引擎线程 → 服务线程的音频。
    enum Feed {
        Samples(Vec<f32>),
        Finish,
    }

    /// 一次请求。`Stream` 是边录边传的实时流，`Whole` 是实时流失败后的整段补传。
    enum Job {
        Stream {
            audio: UnboundedReceiver<Feed>,
            shared: Arc<Shared>,
            reply: mpsc::Sender<Outcome<String>>,
        },
        Whole {
            clip: Vec<f32>,
            reply: mpsc::Sender<Outcome<Heard>>,
        },
    }

    /// 实时流期间两个线程共享的状态。
    #[derive(Default)]
    struct Shared {
        /// 最新一句 `transcript.partial` 的 `fullText`。
        partial: Mutex<String>,
        /// 第一个错误：之后的 `feed` 直接失败，不再上传。
        failure: Mutex<Option<String>>,
    }

    impl Shared {
        fn set_partial(&self, text: String) {
            *self.partial.lock().unwrap_or_else(|error| error.into_inner()) = text;
        }

        fn partial(&self) -> String {
            self.partial
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone()
        }

        fn fail(&self, message: &str) {
            let mut failure = self.failure.lock().unwrap_or_else(|error| error.into_inner());
            if failure.is_none() {
                *failure = Some(message.to_string());
            }
        }

        fn failure(&self) -> Option<String> {
            self.failure
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone()
        }
    }

    /// `utterance.ready` 的等待结果。
    enum Ready {
        Yes,
        /// 这条连接没等到 ready：被关掉，或服务端报错（后者带错误原文）。
        No(Option<String>),
    }

    /// f32 采样转 PCM16LE，按 1280 字节（40 ms）一帧切；尾帧补零。
    #[derive(Default)]
    struct PcmFrames {
        pending: Vec<u8>,
    }

    impl PcmFrames {
        fn extend(&mut self, samples: &[f32]) {
            self.pending.reserve(samples.len() * 2);
            for sample in samples {
                let value = (sample.clamp(-1.0, 1.0) * 32_767.0).round() as i16;
                self.pending.extend_from_slice(&value.to_le_bytes());
            }
        }

        fn take_frames(&mut self) -> Vec<Vec<u8>> {
            let whole = self.pending.len() / AUDIO_FRAME_BYTES * AUDIO_FRAME_BYTES;
            let rest = self.pending.split_off(whole);
            let bytes = std::mem::replace(&mut self.pending, rest);
            bytes
                .chunks_exact(AUDIO_FRAME_BYTES)
                .map(|chunk| chunk.to_vec())
                .collect()
        }

        fn finish(&mut self) -> Option<Vec<u8>> {
            if self.pending.is_empty() {
                return None;
            }
            let mut frame = std::mem::take(&mut self.pending);
            frame.resize(AUDIO_FRAME_BYTES, 0);
            Some(frame)
        }
    }

    struct Credentials {
        client: ApiClient,
        context: SignContext,
        meta: RequestMeta,
    }

    /// 登录态：环境变量优先；没有就读本机已有的叭哥说登录态（与原版、GPUI 版共用
    /// `%APPDATA%\com.bageshuo` 里的配置）。
    fn credentials() -> Outcome<Credentials> {
        let client =
            ApiClient::from_env().map_err(|error| format!("语音服务配置不可用: {error}"))?;
        let saved = SettingsStore::with_default_dir()
            .ok()
            .map(|store| store.load_raw_json());
        let text = |path: &[&str]| {
            saved.as_ref().and_then(|root| {
                let mut value = root;
                for key in path {
                    value = value.get(*key)?;
                }
                value.as_str()
            })
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
        };
        let cookie = (!client.has_cookie())
            .then(|| text(&["login", "cookies"]))
            .flatten();
        let token = (!client.has_token())
            .then(|| text(&["accountSessionToken"]))
            .flatten();
        let client = if cookie.is_some() || token.is_some() {
            ApiClient::with_auth(client.base_url(), token, cookie)
                .map_err(|error| format!("语音服务配置不可用: {error}"))?
        } else {
            client
        };
        Ok(Credentials {
            client,
            context: SignContext::from_env().map_err(|error| error.to_string())?,
            meta: RequestMeta::windows_default(),
        })
    }

    fn now_ms() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |passed| passed.as_millis() as i64)
    }

    /// 服务线程的入口：一条常驻的 current_thread 运行时，按顺序处理每次请求。
    fn jobs() -> &'static UnboundedSender<Job> {
        static JOBS: OnceLock<UnboundedSender<Job>> = OnceLock::new();
        JOBS.get_or_init(|| {
            let (sender, receiver) = unbounded_channel::<Job>();
            // 线程没起来时 `receiver` 随之丢弃，发送端会得到错误。
            let _ = std::thread::Builder::new()
                .name("netease-engine".into())
                .spawn(move || {
                    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    else {
                        return;
                    };
                    runtime.block_on(serve(receiver));
                });
            sender
        })
    }

    async fn serve(mut receiver: UnboundedReceiver<Job>) {
        // 一条长连接复用于多次听写，省掉每次取票与握手的往返。
        let mut warm: Option<RealtimeSession> = None;
        while let Some(job) = receiver.recv().await {
            let credentials = credentials();
            match job {
                Job::Stream { audio, shared, reply } => {
                    let outcome = match credentials {
                        Ok(credentials) => {
                            let outcome = live(audio, &shared, &mut warm, &credentials).await;
                            if let Err(error) = &outcome {
                                shared.fail(error);
                            }
                            outcome
                        }
                        Err(error) => Err(error),
                    };
                    let _ = reply.send(outcome);
                }
                Job::Whole { clip, reply } => {
                    let outcome = match credentials {
                        Ok(credentials) => whole(clip, &credentials).await,
                        Err(error) => Err(error),
                    };
                    let _ = reply.send(outcome);
                }
            }
        }
    }

    /// 发 `utterance.start`。口述模式：服务端先回识别结果，再回润色后的文字。
    async fn start(session: &mut RealtimeSession) -> Outcome<()> {
        let payload =
            StartPayload::new(Operation::Polish, None).map_err(|error| error.to_string())?;
        session
            .start_utterance(payload)
            .await
            .map_err(|error| format!("语音服务启动失败: {error}"))?;
        Ok(())
    }

    /// 在长连接上开一句新的，连接不可用就关掉重连。第二个值表示是否复用。
    async fn begin(
        credentials: &Credentials,
        warm: &mut Option<RealtimeSession>,
    ) -> Outcome<(RealtimeSession, bool)> {
        if let Some(mut session) = warm.take() {
            if !session.is_closed() {
                session.reset_utterance();
                if start(&mut session).await.is_ok() {
                    return Ok((session, true));
                }
            }
            session.close().await;
        }
        let ticket = credentials
            .client
            .fetch_ticket(&credentials.context, &credentials.meta, now_ms())
            .await
            .map_err(|error| format!("取票失败: {error}"))?;
        let mut session = RealtimeSession::connect(ticket)
            .await
            .map_err(|error| format!("语音服务连接失败: {error}"))?;
        start(&mut session).await?;
        Ok((session, false))
    }

    /// 等 `utterance.ready`：这之前不能发音频，先到的攒在 `buffered` 里。
    async fn await_ready(
        session: &mut RealtimeSession,
        audio: &mut UnboundedReceiver<Feed>,
        buffered: &mut Vec<Vec<f32>>,
    ) -> Outcome<Ready> {
        let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
        loop {
            tokio::select! {
                biased;
                message = audio.recv() => match message {
                    Some(Feed::Samples(samples)) => buffered.push(samples),
                    // 还没连上就松手：当作已就绪，让调用方走正常的收尾。
                    Some(Feed::Finish) => return Ok(Ready::Yes),
                    None => return Err("听写已取消".into()),
                },
                event = tokio::time::timeout_at(deadline, session.next_event()) => {
                    let event = match event {
                        Ok(Ok(event)) => event,
                        Ok(Err(error)) => return Err(error.to_string()),
                        Err(_) => return Err("语音服务连接超时，请检查网络后重试".into()),
                    };
                    match event {
                        Some(ServerEvent::Utterance { kind, .. }) if kind == "utterance.ready" => {
                            return Ok(Ready::Yes);
                        }
                        Some(ServerEvent::Error { message, .. }) => {
                            return Ok(Ready::No(Some(message)));
                        }
                        Some(_) => {}
                        None => return Ok(Ready::No(None)),
                    }
                }
            }
        }
    }

    /// 到 `deadline` 为止什么也不做；没有截止时间就一直等。
    async fn expire(deadline: Option<tokio::time::Instant>) {
        match deadline {
            Some(deadline) => tokio::time::sleep_until(deadline).await,
            None => std::future::pending::<()>().await,
        }
    }

    /// 一次实时听写：边收音频边上传，松手后等服务端终态。
    async fn live(
        mut audio: UnboundedReceiver<Feed>,
        shared: &Shared,
        warm: &mut Option<RealtimeSession>,
        credentials: &Credentials,
    ) -> Outcome<String> {
        let mut buffered: Vec<Vec<f32>> = Vec::new();
        let (mut session, reused) = begin(credentials, warm).await?;
        let mut ready = await_ready(&mut session, &mut audio, &mut buffered).await;
        if matches!(ready, Ok(Ready::No(_))) && reused {
            // 复用的连接在 ready 之前被服务端收掉（空闲超时、上一句还没收尾）：
            // 换一条新连接，攒下的音频照发。
            session.close().await;
            let (fresh, _) = begin(credentials, warm).await?;
            session = fresh;
            ready = await_ready(&mut session, &mut audio, &mut buffered).await;
        }
        match ready {
            Ok(Ready::Yes) => {}
            Ok(Ready::No(message)) => {
                return Err(message.map_or_else(
                    || "语音服务连接中断，请重试".into(),
                    |message| format!("语音服务错误: {message}"),
                ));
            }
            Err(error) => return Err(error),
        }

        let mut pcm = PcmFrames::default();
        for samples in buffered.drain(..) {
            pcm.extend(&samples);
        }
        let frames = pcm.take_frames();
        if !frames.is_empty() {
            session
                .send_audio_batch(&frames)
                .await
                .map_err(|error| error.to_string())?;
        }

        let period = session.heartbeat_interval();
        let mut heartbeat =
            tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut transcript = String::new();
        let mut deadline: Option<tokio::time::Instant> = None;
        let mut cancelled = false;
        let outcome = loop {
            tokio::select! {
                biased;
                message = audio.recv(), if deadline.is_none() => match message {
                    Some(Feed::Samples(samples)) => {
                        pcm.extend(&samples);
                        let frames = pcm.take_frames();
                        if !frames.is_empty()
                            && let Err(error) = session.send_audio_batch(&frames).await
                        {
                            break Err(error.to_string());
                        }
                    }
                    Some(Feed::Finish) => {
                        if let Some(tail) = pcm.finish()
                            && let Err(error) = session.send_audio(&tail).await
                        {
                            break Err(error.to_string());
                        }
                        if let Err(error) = session.end_utterance().await {
                            break Err(error.to_string());
                        }
                        deadline = Some(tokio::time::Instant::now() + FINALIZE_TIMEOUT);
                    }
                    None => {
                        cancelled = true;
                        break Err("听写已取消".into());
                    }
                },
                event = session.next_event() => {
                    let event = match event {
                        Ok(event) => event,
                        Err(error) => break Err(error.to_string()),
                    };
                    match event {
                        Some(ServerEvent::TranscriptPartial { full_text, .. }) => {
                            shared.set_partial(full_text);
                        }
                        Some(ServerEvent::TranscriptFinal { text, .. }) => transcript = text,
                        Some(ServerEvent::GenerationCompleted { result_text, .. }) => {
                            // 润色结果就是要贴出去的文字；没有就用原始识别。
                            break Ok(if result_text.trim().is_empty() {
                                transcript.clone()
                            } else {
                                result_text
                            });
                        }
                        Some(ServerEvent::GenerationFailed { code, .. }) if code == "ASR_EMPTY_RESULT" => {
                            break Ok(String::new());
                        }
                        Some(ServerEvent::GenerationFailed { code, message, .. }) => {
                            break Err(format!("润色失败: {message} ({code})"));
                        }
                        Some(ServerEvent::Error { code, message, .. }) => {
                            break Err(format!("语音服务错误 {code}: {message}"));
                        }
                        Some(_) => {}
                        None => break Err("语音服务连接中断，请重试".into()),
                    }
                }
                _ = heartbeat.tick() => {
                    if session.ping().await.is_err() {
                        break Err("语音服务连接中断，请重试".into());
                    }
                }
                _ = expire(deadline) => {
                    break if transcript.trim().is_empty() {
                        Err("语音服务没有及时返回结果，请重试".into())
                    } else {
                        Ok(transcript.clone())
                    };
                }
            }
        };
        if cancelled {
            let _ = session.cancel_utterance().await;
        }
        // 说完的连接留着下一句复用；出了错的关掉，下次重新取票。
        if outcome.is_ok() && !session.is_closed() {
            *warm = Some(session);
        } else {
            session.close().await;
        }
        outcome
    }

    /// 实时流没建成或中途断了时的兜底：新开一条连接，把整段录音补传。
    async fn whole(clip: Vec<f32>, credentials: &Credentials) -> Outcome<Heard> {
        let ticket = credentials
            .client
            .fetch_ticket(&credentials.context, &credentials.meta, now_ms())
            .await
            .map_err(|error| format!("取票失败: {error}"))?;
        let mut session = RealtimeSession::connect(ticket)
            .await
            .map_err(|error| format!("语音服务连接失败: {error}"))?;
        start(&mut session).await?;
        // 没有实时音频可收：发端握在手里，等 ready 的循环就不会当成取消。
        let (_keep, mut idle) = unbounded_channel::<Feed>();
        let mut none = Vec::new();
        match await_ready(&mut session, &mut idle, &mut none).await? {
            Ready::Yes => {}
            Ready::No(message) => {
                return Err(message.map_or_else(
                    || "语音服务连接中断，请重试".into(),
                    |message| format!("语音服务错误: {message}"),
                ));
            }
        }

        let mut pcm = PcmFrames::default();
        pcm.extend(&clip);
        let mut frames = pcm.take_frames();
        if let Some(tail) = pcm.finish() {
            frames.push(tail);
        }
        // 票据限制音频领先实时的量：先领先一段，其余按实时发。很长的录音
        // 不至于让引擎线程等上整段时长，最多按 20 秒传完。
        let reported = u64::from(session.ticket().audio_policy.max_audio_lead_ms);
        let audio_ms = frames.len() as u64 * FRAME_MS;
        let lead = if reported == 0 {
            MAX_LEAD
        } else {
            Duration::from_millis(reported).min(MAX_LEAD)
        }
        .max(Duration::from_millis(audio_ms.saturating_sub(20_000)));
        let begun = tokio::time::Instant::now();
        for (index, frame) in frames.iter().enumerate() {
            let due = begun + Duration::from_millis(FRAME_MS * index as u64).saturating_sub(lead);
            tokio::time::sleep_until(due).await;
            session
                .send_audio(frame)
                .await
                .map_err(|error| error.to_string())?;
        }
        session
            .end_utterance()
            .await
            .map_err(|error| error.to_string())?;

        let deadline = tokio::time::Instant::now() + FINALIZE_TIMEOUT;
        let mut transcript = String::new();
        let text = loop {
            match tokio::time::timeout_at(deadline, session.next_event()).await {
                Ok(Ok(Some(ServerEvent::TranscriptFinal { text, .. }))) => transcript = text,
                Ok(Ok(Some(ServerEvent::GenerationCompleted { result_text, .. }))) => {
                    break Some(result_text);
                }
                Ok(Ok(Some(ServerEvent::GenerationFailed { code, .. }))) if code == "ASR_EMPTY_RESULT" => {
                    break None;
                }
                Ok(Ok(Some(ServerEvent::GenerationFailed { code, message, .. }))) => {
                    return Err(format!("润色失败: {message} ({code})"));
                }
                Ok(Ok(Some(ServerEvent::Error { code, message, .. }))) => {
                    return Err(format!("语音服务错误 {code}: {message}"));
                }
                Ok(Ok(Some(_))) => {}
                Ok(Ok(None)) | Err(_) => break None,
                Ok(Err(error)) => return Err(error.to_string()),
            }
        };
        session.close().await;
        let text = text.filter(|text| !text.trim().is_empty()).unwrap_or(transcript);
        Ok(Heard::new(text, None))
    }

    /// 引擎线程持有的实时流，实现引擎的 `StreamFeed`：`feed` 只入队，
    /// `finalize` 发结束指令并等服务端终态。
    pub(crate) struct NeteaseStream {
        audio: UnboundedSender<Feed>,
        shared: Arc<Shared>,
        reply: mpsc::Receiver<Outcome<String>>,
    }

    impl NeteaseStream {
        pub(crate) fn open() -> Outcome<Self> {
            let (audio, receiver) = unbounded_channel();
            let (reply, replies) = mpsc::channel();
            let shared = Arc::new(Shared::default());
            jobs()
                .send(Job::Stream {
                    audio: receiver,
                    shared: shared.clone(),
                    reply,
                })
                .map_err(|_| "语音服务没有启动".to_string())?;
            Ok(Self {
                audio,
                shared,
                reply: replies,
            })
        }
    }

    impl StreamFeed for NeteaseStream {
        fn feed(&mut self, samples: &[f32]) -> Outcome<()> {
            if let Some(failure) = self.shared.failure() {
                return Err(failure);
            }
            self.audio
                .send(Feed::Samples(samples.to_vec()))
                .map_err(|_| "语音服务已停止".to_string())
        }

        fn finalize(&mut self) -> Outcome<String> {
            self.audio
                .send(Feed::Finish)
                .map_err(|_| "语音服务已停止".to_string())?;
            // 服务线程自己有 20 秒的终态上限，这里多留一点余量收结果。
            let deadline = Instant::now() + FINALIZE_TIMEOUT + Duration::from_secs(5);
            loop {
                match self.reply.recv_timeout(Duration::from_millis(100)) {
                    Ok(outcome) => return outcome,
                    Err(RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
                    Err(RecvTimeoutError::Timeout) => {
                        return Err("语音服务没有及时返回结果，请重试".into());
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err("语音服务已停止".into());
                    }
                }
            }
        }

        fn partial(&self) -> Partial {
            Partial {
                stable: self.shared.partial(),
                tentative: String::new(),
            }
        }
    }

    /// 实时流没建成或中途断了时的兜底：把整段录音补传给网易。在引擎线程上阻塞。
    pub(crate) fn transcribe_whole(
        clip: &[f32],
        cancel: &transcribe_cpp::CancelToken,
    ) -> Outcome<Heard> {
        if clip.is_empty() {
            return Ok(Heard::from(String::new()));
        }
        let (reply, replies) = mpsc::channel();
        jobs()
            .send(Job::Whole {
                clip: clip.to_vec(),
                reply,
            })
            .map_err(|_| "语音服务没有启动".to_string())?;
        // 上传最多 20 秒，再留出等终态的时间。
        let deadline = Instant::now() + FINALIZE_TIMEOUT + Duration::from_secs(50);
        loop {
            if cancel.is_cancelled() {
                return Err("transcription was abandoned".into());
            }
            match replies.recv_timeout(Duration::from_millis(100)) {
                Ok(outcome) => return outcome,
                Err(RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
                Err(RecvTimeoutError::Timeout) => {
                    return Err("语音服务没有及时返回结果，请重试".into());
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("语音服务已停止".into());
                }
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod service {
    use super::super::streaming::StreamFeed;
    use super::Partial;
    use crate::transcription::Heard;

    type Outcome<T> = std::result::Result<T, String>;

    pub(crate) fn enabled() -> bool {
        false
    }

    pub(crate) struct NeteaseStream;

    impl NeteaseStream {
        pub(crate) fn open() -> Outcome<Self> {
            Err("the speech service is only built for Windows".into())
        }
    }

    impl StreamFeed for NeteaseStream {
        fn feed(&mut self, _samples: &[f32]) -> Outcome<()> {
            Err("the speech service is unavailable".into())
        }

        fn finalize(&mut self) -> Outcome<String> {
            Err("the speech service is unavailable".into())
        }

        fn partial(&self) -> Partial {
            Partial::default()
        }
    }

    pub(crate) fn transcribe_whole(
        _clip: &[f32],
        _cancel: &transcribe_cpp::CancelToken,
    ) -> Outcome<Heard> {
        Err("the speech service is unavailable".into())
    }
}

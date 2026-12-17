//! 应用状态机：Mode（Ask / Dictation / Translate）与录音会话阶段。

use serde::{Deserialize, Serialize};

/// 交互模式（对应原窗口 label 模式）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum Mode {
    #[default]
    Dictation,
    Ask,
    Translate,
}

impl Mode {
    pub fn as_label(self) -> &'static str {
        match self {
            Mode::Dictation => "Dictation",
            Mode::Ask => "Ask",
            Mode::Translate => "Translate",
        }
    }
}

/// 一次实时转写的阶段（对齐蓝图 §5 阶段机）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DictationPhase {
    #[default]
    Idle,
    PreparingCapture,
    Capturing,
    AwaitingTicket,
    Connected,
    Streaming,
    Finalizing,
    Pasting,
    Done,
    Failed,
}

/// 状态机：仅在合法路径上迁移，非法迁移返回 false（防御性）。
#[derive(Debug, Clone)]
pub struct AppState {
    pub mode: Mode,
    pub phase: DictationPhase,
    pub partial_text: String,
    pub final_text: String,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            mode: Mode::default(),
            phase: DictationPhase::Idle,
            partial_text: String::new(),
            final_text: String::new(),
        }
    }
}

impl AppState {
    pub fn new() -> Self {
        Self::default()
    }

    /// 开始一轮听写：仅 Idle/Done/Failed 可进入准备阶段。
    pub fn begin(&mut self, mode: Mode) -> bool {
        if !matches!(
            self.phase,
            DictationPhase::Idle | DictationPhase::Done | DictationPhase::Failed
        ) {
            return false;
        }
        self.mode = mode;
        self.phase = DictationPhase::PreparingCapture;
        self.partial_text.clear();
        self.final_text.clear();
        true
    }

    /// 按阶段推进；返回是否发生了合法迁移。
    pub fn advance(&mut self, to: DictationPhase) -> bool {
        let legal = matches!(
            (self.phase, to),
            (DictationPhase::PreparingCapture, DictationPhase::Capturing)
                | (DictationPhase::Capturing, DictationPhase::AwaitingTicket)
                | (DictationPhase::AwaitingTicket, DictationPhase::Connected)
                | (DictationPhase::Connected, DictationPhase::Streaming)
                | (DictationPhase::Streaming, DictationPhase::Finalizing)
                | (DictationPhase::Finalizing, DictationPhase::Pasting)
                | (DictationPhase::Pasting, DictationPhase::Done)
        );
        if legal {
            self.phase = to;
        }
        legal
    }

    /// 任意阶段允许失败（防御：网络/设备错误随时可中止）。
    pub fn fail(&mut self) {
        self.phase = DictationPhase::Failed;
    }

    pub fn reset(&mut self) {
        self.phase = DictationPhase::Idle;
        self.partial_text.clear();
        self.final_text.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn happy_path_transitions() {
        let mut s = AppState::new();
        assert!(s.begin(Mode::Ask));
        assert!(s.advance(DictationPhase::Capturing));
        assert!(s.advance(DictationPhase::AwaitingTicket));
        assert!(s.advance(DictationPhase::Connected));
        assert!(s.advance(DictationPhase::Streaming));
        assert!(s.advance(DictationPhase::Finalizing));
        assert!(s.advance(DictationPhase::Pasting));
        assert!(s.advance(DictationPhase::Done));
        assert_eq!(s.phase, DictationPhase::Done);
    }

    #[test]
    fn illegal_transition_rejected() {
        let mut s = AppState::new();
        assert!(!s.advance(DictationPhase::Done)); // Idle 不能直接 Done
        assert!(s.begin(Mode::Dictation));
        assert!(!s.advance(DictationPhase::Streaming)); // 跳过中间态
    }

    #[test]
    fn cannot_reenter_while_running() {
        let mut s = AppState::new();
        assert!(s.begin(Mode::Dictation));
        assert!(!s.begin(Mode::Ask), "运行中不能重复开始");
    }

    #[test]
    fn fail_from_any_phase() {
        let mut s = AppState::new();
        s.begin(Mode::Translate);
        s.fail();
        assert_eq!(s.phase, DictationPhase::Failed);
        assert!(s.begin(Mode::Dictation), "失败后可重新开始");
    }

    #[test]
    fn mode_labels() {
        assert_eq!(Mode::Ask.as_label(), "Ask");
        assert_eq!(Mode::Dictation.as_label(), "Dictation");
    }
}

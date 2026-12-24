//! 思考档位：/status 的当前档行、/model 浮层里的待生效档预览与共用的词表。
//!
//! 生效档、来源、能选的档只从名册行读（内核合流并按支持集夹取后的结果，设档
//! 与换模型都会推一次）。浮层要在提交前让用户看见「按 Enter 会得到什么」，
//! 那里另有一份按清单条目算出来的预览行。

use wem_protocol::settings::ThinkingLevelConfig;
use wem_protocol::wire::agent::config::ThinkingSourceView;
use wem_protocol::wire::agent::session::RosterEntryView;

use crate::app::App;

/// 档位由低到高（夹取时从要的那一档往上找）
const ASCENDING: [ThinkingLevelConfig; 4] = [
    ThinkingLevelConfig::Off,
    ThinkingLevelConfig::Low,
    ThinkingLevelConfig::Medium,
    ThinkingLevelConfig::High,
];

/// 「生效档（来源）」——/status 的当前档行。被夹取时点明模型只支持哪些档、按
/// 哪一档生效：夹过的事实不能静默
pub(crate) fn describe(row: &RosterEntryView) -> String {
    if row.thinking_source != ThinkingSourceView::Clamped {
        return level_with_source(row.thinking, row.thinking_source);
    }
    let supported: Vec<&str> = row
        .thinking_levels
        .iter()
        .map(|level| level_word(*level))
        .collect();
    format!(
        "{}（{}：模型只支持 [{}]，按 {} 生效）",
        level_word(row.thinking),
        source_word(ThinkingSourceView::Clamped),
        supported.join(", "),
        level_word(row.thinking),
    )
}

/// 要的档模型不支持时往上夹到最近的可用档，往上没有就退成 off——只向上不向
/// 下：要 high 而模型只有 low，悄悄换成 low 等于替用户改了主意。与内核的
/// resolve_thinking 同一条规则，浮层要在提交前把结果算给用户看
pub(crate) fn clamp_level(
    requested: ThinkingLevelConfig,
    levels: &[ThinkingLevelConfig],
) -> ThinkingLevelConfig {
    if requested == ThinkingLevelConfig::Off {
        return ThinkingLevelConfig::Off;
    }
    ASCENDING
        .iter()
        .copied()
        .skip_while(|level| *level != requested)
        .find(|level| levels.contains(level))
        .unwrap_or(ThinkingLevelConfig::Off)
}

/// 模型浮层里高亮那一行的思考档。来源为 None = 清单里查不到层（换到别的模型
/// 时，这一档来自模型默认、端点默认还是全局默认只有 daemon 知道），界面不编
pub(crate) struct PickerThinking {
    pub levels: Vec<ThinkingLevelConfig>,
    pub level: ThinkingLevelConfig,
    pub source: Option<ThinkingSourceView>,
}

impl App {
    /// 子 agent 视图的 /model 只切模型：思考档位是会话级的，sessions.set_model
    /// 不接受 agent_id 与 thinking 同现，所以那一视图不显示思考行、←/→ 也不动
    pub(crate) fn picker_thinking_editable(&self) -> bool {
        !matches!(self.units.observe, crate::app::ObserveTarget::Sub(_))
    }

    /// 会话层设的档：名册主 agent 行说来源是「会话」就是它设的那一档（没被夹，
    /// 行上写的就是它）。来源是夹取时不知道会话原本要的是哪一档（行上已经是
    /// 夹取后的结果），不当成它设过
    fn session_thinking_level(&self) -> Option<ThinkingLevelConfig> {
        let row = &self.units.roster.as_ref()?.main_agent;
        (row.thinking_source == ThinkingSourceView::Session).then_some(row.thinking)
    }

    /// 模型浮层高亮那一行的思考档（界面此刻显示的那一档）：
    ///
    /// - 用户按过 ←/→：待生效档就是它，来源是会话；
    /// - 会话设了档：按这一条的支持集夹取（来源 = 会话 / 夹取）；
    /// - 高亮的就是当前生效的模型：取名册行——唯一知道这一档来自模型默认、端
    ///   点默认还是全局默认的地方，夹取也照它；
    /// - 其余：这一条自己的跟随下层档；来源清单里没有，不给来源词
    pub(crate) fn picker_thinking(&self) -> Option<PickerThinking> {
        let entry = self.agent.models.get(self.picker.selected)?;
        let levels = entry.thinking_levels.clone();
        let (level, source) = if let Some(pending) = self.picker.pending_thinking {
            (pending, Some(ThinkingSourceView::Session))
        } else if let Some(set) = self.session_thinking_level() {
            let applied = clamp_level(set, &levels);
            let source = if applied == set {
                ThinkingSourceView::Session
            } else {
                ThinkingSourceView::Clamped
            };
            (applied, Some(source))
        } else if self.current_model_index() == Some(self.picker.selected)
            && let Some(row) = self.units.roster.as_ref().map(|roster| &roster.main_agent)
        {
            (row.thinking, Some(row.thinking_source))
        } else {
            // 高亮的是别的模型：这一条按「会话跟随下层」的生效档 daemon 已经算好
            (entry.thinking, None)
        };
        Some(PickerThinking {
            levels,
            level,
            source,
        })
    }

    /// 模型浮层里 ←/→：在高亮模型能选的档里循环待生效档（会话层）。从界面此刻
    /// 显示的那一档起走——用户按之前看见的就是它。支持集只有 off（模型不思考）
    /// 时没有下一档，←/→ 不动
    pub(crate) fn cycle_picker_thinking(&mut self, delta: isize) {
        if !self.picker_thinking_editable() {
            return;
        }
        let Some(row) = self.picker_thinking() else {
            return;
        };
        if row
            .levels
            .iter()
            .all(|level| *level == ThinkingLevelConfig::Off)
        {
            return;
        }
        let current = self.picker.pending_thinking.unwrap_or(row.level);
        let index = row
            .levels
            .iter()
            .position(|level| *level == current)
            .unwrap_or(0);
        let next =
            row.levels[(index as isize + delta).rem_euclid(row.levels.len() as isize) as usize];
        self.picker.pending_thinking = Some(next);
        self.needs_redraw = true;
    }
}

/// 「档位（来源词）」：/status 的当前档与切模型回执同一形状
pub(crate) fn level_with_source(level: ThinkingLevelConfig, source: ThinkingSourceView) -> String {
    format!("{}（{}）", level_word(level), source_word(source))
}

/// 档位词：浮层那一行、/status 与切模型回执都用它（线上小写名）
pub(crate) fn level_word(level: ThinkingLevelConfig) -> &'static str {
    match level {
        ThinkingLevelConfig::Off => "off",
        ThinkingLevelConfig::Low => "low",
        ThinkingLevelConfig::Medium => "medium",
        ThinkingLevelConfig::High => "high",
    }
}

/// 来源词：生效档是从哪一层来的
pub(crate) fn source_word(source: ThinkingSourceView) -> &'static str {
    match source {
        ThinkingSourceView::Session => "会话",
        ThinkingSourceView::Model => "模型默认",
        ThinkingSourceView::Endpoint => "端点默认",
        ThinkingSourceView::Global => "全局默认",
        ThinkingSourceView::Clamped => "夹取",
    }
}

#[cfg(test)]
mod tests {
    use super::{ThinkingLevelConfig, ThinkingSourceView, clamp_level, level_word};
    use crate::tests::roster_entry;
    use wem_protocol::wire::agent::session::RosterStatus;

    fn describe_row(
        level: ThinkingLevelConfig,
        source: ThinkingSourceView,
        levels: Vec<ThinkingLevelConfig>,
    ) -> String {
        let mut row = roster_entry("main", RosterStatus::Idle);
        row.thinking = level;
        row.thinking_source = source;
        row.thinking_levels = levels;
        super::describe(&row)
    }

    /// 名册行是三件事实的入口：生效档、来源、当前模型能选的档一起读出来
    #[test]
    fn a_roster_row_carries_the_three_thinking_facts() {
        let current = describe_row(
            ThinkingLevelConfig::Low,
            ThinkingSourceView::Endpoint,
            vec![ThinkingLevelConfig::Off, ThinkingLevelConfig::Low],
        );
        assert_eq!(current, "low（端点默认）");
        assert_eq!(level_word(ThinkingLevelConfig::Low), "low");
        assert_eq!(level_word(ThinkingLevelConfig::Off), "off");
        assert_eq!(level_word(ThinkingLevelConfig::Medium), "medium");
        assert_eq!(level_word(ThinkingLevelConfig::High), "high");
    }

    /// 五种来源各说各的话；被夹取时点明模型只支持哪些档、按哪一档生效
    #[test]
    fn describe_words_every_source_and_spells_out_clamping() {
        let with_source = |source| {
            describe_row(
                ThinkingLevelConfig::Medium,
                source,
                vec![ThinkingLevelConfig::Off, ThinkingLevelConfig::Medium],
            )
        };
        assert_eq!(with_source(ThinkingSourceView::Session), "medium（会话）");
        assert_eq!(with_source(ThinkingSourceView::Model), "medium（模型默认）");
        assert_eq!(
            with_source(ThinkingSourceView::Endpoint),
            "medium（端点默认）"
        );
        assert_eq!(
            with_source(ThinkingSourceView::Global),
            "medium（全局默认）"
        );
        assert_eq!(
            with_source(ThinkingSourceView::Clamped),
            "medium（夹取：模型只支持 [off, medium]，按 medium 生效）"
        );
    }

    /// 夹取只向上：要的那一档不在支持集里就找更高的最近一档，往上没有退回 off
    #[test]
    fn clamping_moves_up_to_the_nearest_supported_level_or_off() {
        use ThinkingLevelConfig::{High, Low, Medium, Off};
        let all = [Off, Low, Medium, High];
        assert_eq!(clamp_level(Low, &all), Low, "支持集里有就直接用");
        let partial = [Off, Medium, High];
        assert_eq!(
            clamp_level(Low, &partial),
            Medium,
            "low 不在：往上到 medium"
        );
        assert_eq!(clamp_level(High, &partial), High);
        assert_eq!(clamp_level(High, &[Off]), Off, "往上没有可用的退成 off");
        assert_eq!(clamp_level(Off, &partial), Off, "关闭恒在");
    }

    // ─── 模型浮层里的待生效档预览（按 Enter 前就要看得见会得到什么）──────

    /// 会话设了档：高亮当前模型就是它设的那一档，换到不支持的模型时按那一条
    /// 的支持集夹取（来源标夹取）
    #[tokio::test]
    async fn picker_thinking_clamps_a_session_level_for_another_model() {
        use crate::tests::{model_entry, roster_entry, test_app};
        use wem_protocol::wire::agent::session::{RosterStatus, SessionRosterView};

        let mut app = test_app().await;
        app.agent.models = vec![
            model_entry(
                "a/a-model",
                ThinkingLevelConfig::Medium,
                &[
                    ThinkingLevelConfig::Off,
                    ThinkingLevelConfig::Low,
                    ThinkingLevelConfig::High,
                ],
            ),
            model_entry(
                "b/b-model",
                ThinkingLevelConfig::High,
                &[
                    ThinkingLevelConfig::Off,
                    ThinkingLevelConfig::Medium,
                    ThinkingLevelConfig::High,
                ],
            ),
        ];
        app.env.model = Some("a-model".into());
        let mut main = roster_entry("main", RosterStatus::Idle);
        main.model = "a-model".into();
        main.thinking = ThinkingLevelConfig::Low;
        main.thinking_source = ThinkingSourceView::Session;
        main.thinking_levels = vec![
            ThinkingLevelConfig::Off,
            ThinkingLevelConfig::Low,
            ThinkingLevelConfig::High,
        ];
        app.units.apply_roster(SessionRosterView {
            main_agent: main,
            sub_agents: Vec::new(),
            tasks: Vec::new(),
        });

        app.picker.selected = 0;
        let row = app.picker_thinking().expect("高亮的是第一条");
        assert_eq!(
            (row.level, row.source),
            (ThinkingLevelConfig::Low, Some(ThinkingSourceView::Session)),
            "当前模型支持会话设的 low"
        );

        // 换到 b：会话要的 low 它不支持，往上夹到 medium
        app.picker.selected = 1;
        let row = app.picker_thinking().expect("高亮的是第二条");
        assert_eq!(
            (row.level, row.source),
            (
                ThinkingLevelConfig::Medium,
                Some(ThinkingSourceView::Clamped)
            ),
            "夹过了要标夹取"
        );
    }

    /// 会话没设档：高亮的就是当前模型时取名册行的来源（模型默认 / 端点默认 /
    /// 全局默认 / 夹取都能说清），换到别的模型只有那一条自己的跟随下层档——
    /// 来源清单里没有，不给来源词
    #[tokio::test]
    async fn picker_thinking_names_the_roster_source_only_for_the_current_model() {
        use crate::tests::{model_entry, roster_entry, test_app};
        use wem_protocol::wire::agent::session::{RosterStatus, SessionRosterView};

        let mut app = test_app().await;
        app.agent.models = vec![
            model_entry(
                "a/a-model",
                ThinkingLevelConfig::Medium,
                &[
                    ThinkingLevelConfig::Off,
                    ThinkingLevelConfig::Medium,
                    ThinkingLevelConfig::High,
                ],
            ),
            model_entry(
                "b/b-model",
                ThinkingLevelConfig::High,
                &[
                    ThinkingLevelConfig::Off,
                    ThinkingLevelConfig::Medium,
                    ThinkingLevelConfig::High,
                ],
            ),
        ];
        app.env.model = Some("a-model".into());
        let mut main = roster_entry("main", RosterStatus::Idle);
        main.model = "a-model".into();
        main.thinking = ThinkingLevelConfig::Medium;
        main.thinking_source = ThinkingSourceView::Endpoint;
        main.thinking_levels = vec![
            ThinkingLevelConfig::Off,
            ThinkingLevelConfig::Medium,
            ThinkingLevelConfig::High,
        ];
        app.units.apply_roster(SessionRosterView {
            main_agent: main,
            sub_agents: Vec::new(),
            tasks: Vec::new(),
        });

        app.picker.selected = 0;
        let row = app.picker_thinking().expect("高亮的是第一条");
        assert_eq!(
            (row.level, row.source),
            (
                ThinkingLevelConfig::Medium,
                Some(ThinkingSourceView::Endpoint)
            ),
            "当前模型：来源照名册行"
        );

        app.picker.selected = 1;
        let row = app.picker_thinking().expect("高亮的是第二条");
        assert_eq!(
            (row.level, row.source),
            (ThinkingLevelConfig::High, None),
            "别的模型：它自己的跟随下层档，来源不编"
        );
    }
}

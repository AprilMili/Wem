//! 执行单元条 — 常驻输入框上方，固定两行
//!
//! 第一行 agent（Main + 子 agent），第二行后台任务；没有任务时第二行留空
//!（高度固定——随内容长高变矮会把输入框上下推挤，打字时画面抖动）。每段：
//! 类型标记 + 摘要截断 + 状态点；当前观察段高亮。宽度够就全显示，装不下
//! 收尾 +N；选中段始终保证可见（必要时窗口滑到它）。段位（含行）回写 App。

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use unicode_width::UnicodeWidthStr;

use wem_protocol::wire::agent::session::{ReadinessFindingView, ReadinessLevelView, RosterStatus};

use crate::app::{App, AppPhase, ObserveTarget};
use crate::ui::base::text::{spinner_char, truncate_width};
use crate::ui::base::theme;

/// 渲染执行单元条（常驻；渲染时回写段位供鼠标点击命中）
pub fn render(f: &mut Frame, area: Rect, app: &mut App) {
    if area.width < 12 || area.height == 0 {
        return;
    }

    // ── 段生成：第一行 agent、第二行任务 ──
    // 元组：目标 / 展示文本 / 语义色。色是状态自己的色（status_glyph 给：
    // 运行中 accent、成功 success、失败 error…静默态才 inactive）——非选中
    // 段一律用它，不只给「运行中」上色——否则终态 ✓/✗ 全褪成灰，条上分不出
    // 谁炸了，与「终态一眼可辨」的设计相违
    let frame = app.tick_frame;
    let mut agents: Vec<(ObserveTarget, String, Color)> = Vec::new();
    let (main_text, main_color) = main_label(app);
    agents.push((ObserveTarget::Main, main_text, main_color));
    let mut tasks: Vec<(ObserveTarget, String, Color)> = Vec::new();
    if let Some(roster) = &app.units.roster {
        for e in &roster.sub_agents {
            // 沉睡（hibernated）的成员不占视觉位——它们不在内存里，
            // 显示出来只会堆积噪音；唤醒（send_to_sub_agent）后自动回来。
            // 可见性判据与环序（UnitsState::ring）共用 unit_shown 一份
            if !crate::app::units::unit_shown(e.status) {
                continue;
            }
            let (mark, color) = status_glyph(e.status, frame);
            // 有名用名字，无名回退任务摘要——名字是稳定身份，摘要随产出变
            let label = if e.name.is_empty() {
                &e.summary
            } else {
                &e.name
            };
            // 装配自检有发现就挂在状态位后面：这一格是名册行的状态位，扫一眼
            // 就知道哪个单元装配不对（没发现不挂任何标记）
            let warn = readiness_mark(&e.readiness)
                .map(|(glyph, _)| format!(" {glyph}"))
                .unwrap_or_default();
            agents.push((
                ObserveTarget::Sub(e.id.clone()),
                format!("🧩 {} {mark}{warn}", truncate_width(label, 14)),
                color,
            ));
        }
        // 第二行只列「当前选中单元」的后台任务（第二行是选中 agent 的工具面，
        // 不是全名册的任务汇总）；归属判据与环序共用 scope_agent_id
        let scope = app.units.scope_agent_id();
        for e in roster
            .tasks
            .iter()
            // 只放在跑的任务：名册带最近 20 条终态（给 /tasks 用），底部条
            // 不常驻它们——干完的活儿挂在下面不动，用户以为它还占着位置
            .filter(|e| crate::app::units::task_shown(e.status))
            .filter(|e| e.agent_id.as_deref() == scope.as_deref())
        {
            let (mark, color) = status_glyph(e.status, frame);
            tasks.push((
                ObserveTarget::Task(e.id.clone()),
                // 行本身就是归属（第一行 agent、第二行任务），段内不重复
                // 所属 agent 的名字——省出的宽度给任务摘要
                format!("💻 {} {mark}", truncate_width(&e.summary, 18)),
                color,
            ));
        }
    }

    // ── 逐行渲染：第一行 agent，第二行任务（无任务时留空行，高度固定）──
    app.units.bar_segments = Vec::new();
    let agent_area = Rect { height: 1, ..area };
    render_row(f, agent_area, &agents, app);
    if area.height >= 2 {
        let task_area = Rect {
            y: area.y + 1,
            height: 1,
            ..area
        };
        render_row(f, task_area, &tasks, app);
    }

    // 段位回写（鼠标点击命中；未显示的段不可点——用 Alt+←/→ 到达）
    app.units.bar_area = Some(area);
}

/// 渲染一行段（窗口化 + 高亮 + 段位回写）。段位带行坐标：两行共用一份命中表
fn render_row(f: &mut Frame, area: Rect, items: &[(ObserveTarget, String, Color)], app: &mut App) {
    // 段宽（含段前 1 空格间隔）
    let widths: Vec<u16> = items
        .iter()
        .map(|(_, t, _)| UnicodeWidthStr::width(t.as_str()) as u16 + 1)
        .collect();

    // ── 可见窗口：默认从头；选中段放不下就滑动窗口保证可见 ──
    let sel_idx = items
        .iter()
        .position(|(t, _, _)| *t == app.units.observe)
        .unwrap_or(usize::MAX);
    let budget = area.width.saturating_sub(6); // 预留尾部 +N 提示
    let (start, end) = if sel_idx < widths.len() {
        loop_window(&widths, sel_idx, budget)
    } else {
        // 选中段不在这行：窗口从头顶开始，不做滑动
        loop_window(&widths, usize::MAX, budget)
    };

    // ── 拼行 ──
    let mut spans: Vec<Span> = Vec::new();
    let mut x = area.x;
    if start > 0 {
        // 头部还有隐藏段（窗口滑到尾部时）：前导计数
        let head = format!("+{start} ");
        x += UnicodeWidthStr::width(head.as_str()) as u16;
        spans.push(Span::styled(head, Style::default().fg(theme::subtle())));
    } else {
        spans.push(Span::raw(" "));
        x += 1;
    }
    for (i, (target, text, color)) in items[start..end].iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw(" "));
            x += 1;
        }
        let label_w = UnicodeWidthStr::width(text.as_str()) as u16;
        let selected = &app.units.observe == target;
        let style = if selected {
            Style::default()
                .fg(theme::select_fg())
                .bg(theme::select_bg())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(*color)
        };
        spans.push(Span::styled(text.clone(), style));
        app.units
            .bar_segments
            .push((target.clone(), area.y, x, label_w));
        x += label_w;
    }
    if end < items.len() {
        spans.push(Span::styled(
            format!(" +{}", items.len() - end),
            Style::default().fg(theme::subtle()),
        ));
    }

    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// 可见窗口计算：从 start 起在预算内尽量多显示；选中段不在窗口内则把
/// 窗口滑到它开头（段本身超宽时至少可见其开头）。返回 (start, end) 半开区间
fn loop_window(widths: &[u16], sel_idx: usize, budget: u16) -> (usize, usize) {
    let mut start = 0usize;
    loop {
        let mut used: u16 = 1; // 左端 1 空格
        let mut end = start;
        while end < widths.len() && used + widths[end] <= budget {
            used += widths[end];
            end += 1;
        }
        if sel_idx == usize::MAX {
            // 选中段不在本行：不滑动，取从头开始能装下的那一段
            return (start, end);
        }
        // 选中段可见（在窗口内），或窗口已滑到它（段超宽兜底）
        if (start..end).contains(&sel_idx) || start >= sel_idx {
            return (start, end);
        }
        start = sel_idx;
    }
}

/// Main 段：本地状态（不依赖 roster）。阶段词是输入框标题的职责（同屏单一
/// 来源），这里只用一个忙碌 spinner 表示「main 在跑」——与子 agent / 任务
/// 的段（名字 + 状态字形）同构，不把 phase 词抄一遍
fn main_label(app: &App) -> (String, Color) {
    if app.phase.is_busy() && !app.picker.open {
        (
            format!("🤖 main {}", spinner_char(app.tick_frame)),
            theme::accent(),
        )
    } else {
        ("🤖 main".to_string(), theme::inactive())
    }
}

/// 会话阶段 → 状态词 + 色（输入框标题是唯一显示点；执行单元条只给
/// 忙碌 spinner，不抄状态词）
pub(crate) fn phase_label(phase: AppPhase) -> (&'static str, Color) {
    match phase {
        AppPhase::Idle => ("idle", theme::inactive()),
        AppPhase::Thinking => ("thinking", theme::warning()),
        AppPhase::Streaming => ("responding", theme::success()),
        AppPhase::ExecutingTools => ("working", theme::accent()),
        AppPhase::WaitingPermission => ("approval", theme::error()),
        AppPhase::WaitingQuestion => ("question", theme::warning()),
        AppPhase::Cancelling => ("stopping", theme::warning()),
    }
}

/// 状态 → 中文状态词（观察视图标题用）。词与字形同一个枚举，穷尽 match
pub(crate) fn status_word(status: RosterStatus) -> &'static str {
    match status {
        RosterStatus::Running => "运行中",
        RosterStatus::Cancelling => "取消中",
        RosterStatus::WaitingForUser => "待处理",
        RosterStatus::Idle => "待机",
        RosterStatus::Hibernated => "休眠",
        RosterStatus::Done => "已完成",
        RosterStatus::Failed => "失败",
        RosterStatus::Cancelled => "已取消",
        RosterStatus::TimedOut => "超时",
    }
}

/// 退出码那一段（`(exit 3)`）：状态词换成中文后，退出码不该跟着丢
pub(crate) fn status_detail(exit_code: Option<i32>) -> String {
    exit_code
        .map(|code| format!(" (exit {code})"))
        .unwrap_or_default()
}

/// 一条装配自检发现的显示文本与颜色：档位词（[错误] / [警告]）+ 原因。
/// `/status` 与子 agent 卡共用这一处，各写一份就是两种档位写法
pub(crate) fn readiness_line(finding: &ReadinessFindingView) -> (String, Color) {
    match finding.level {
        ReadinessLevelView::Error => (format!("[错误] {}", finding.message), theme::error()),
        ReadinessLevelView::Warning => (format!("[警告] {}", finding.message), theme::warning()),
    }
}

/// 有自检发现时的那一个 ⚠ 与它的颜色（最严重的一档）：子 agent 卡的状态位与
/// 名册行共用。没有发现回 None——没发现不挂任何标记
pub(crate) fn readiness_mark(findings: &[ReadinessFindingView]) -> Option<(&'static str, Color)> {
    if findings.is_empty() {
        return None;
    }
    let color = if findings
        .iter()
        .any(|finding| finding.level == ReadinessLevelView::Error)
    {
        theme::error()
    } else {
        theme::warning()
    };
    Some(("⚠", color))
}

/// 状态 → 状态字符与色。运行中的单元用 spinner 帧（动画）；其余静态点
fn status_glyph(status: RosterStatus, frame: u32) -> (&'static str, Color) {
    match status {
        RosterStatus::Running => (spinner_char(frame), theme::accent()),
        RosterStatus::Cancelling => ("⊘", theme::warning()),
        RosterStatus::WaitingForUser => ("◐", theme::warning()),
        RosterStatus::Idle | RosterStatus::Hibernated => ("○", theme::inactive()),
        // 终态不立即消失（条上留到名册刷新）：成功 / 失败必须一眼可辨
        RosterStatus::Done => ("✓", theme::success()),
        RosterStatus::Failed => ("✗", theme::error()),
        RosterStatus::Cancelled => ("⊘", theme::subtle()),
        RosterStatus::TimedOut => ("◷", theme::warning()),
    }
}

#[cfg(test)]
mod tests {
    use super::{loop_window, status_detail, status_glyph, status_word};
    use wem_protocol::wire::agent::session::RosterStatus;

    /// 两行形态：第一行 agent、第二行任务，任务段落在第二行且可点击命中。
    /// 高度固定两行——没有任务时第二行留空，不在任务出现/消失时抖高矮
    #[tokio::test]
    async fn task_row_renders_on_second_line_with_owner() {
        use crate::app::ObserveTarget;
        use wem_protocol::wire::agent::session::{
            RosterEntryView, RosterStatus, SessionRosterView,
        };

        let mut app = crate::tests::test_app().await;
        let entry = |id: &str, name: &str, status: RosterStatus| RosterEntryView {
            id: id.into(),
            agent_id: Some(id.into()),
            name: name.into(),
            summary: format!("任务 {id}"),
            status,
            model: "test".into(),
            thinking: wem_protocol::wire::agent::config::ThinkingLevelView::Off,
            thinking_source: wem_protocol::wire::agent::config::ThinkingSourceView::Global,
            thinking_levels: vec![wem_protocol::wire::agent::config::ThinkingLevelView::Off],
            running_tasks: 0,
            started_at: None,
            finished_at: None,
            exit_code: None,
            readiness: Vec::new(),
        };
        let mut task = entry("task-9", "", RosterStatus::Running);
        task.agent_id = Some("sub-1".into());
        app.units.apply_roster(SessionRosterView {
            main_agent: entry("main", "", RosterStatus::Idle),
            sub_agents: vec![entry("sub-1", "worker", RosterStatus::Running)],
            tasks: vec![task],
        });
        // 第二行只显示选中单元的任务：先观察 sub-1，它的任务才上条
        app.units.set_observe(ObserveTarget::Sub("sub-1".into()));
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 30)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();

        let area = app.units.bar_area.expect("渲染后有条区域");
        assert_eq!(area.height, 2, "有任务时条占两行");

        // 主视图下看不到 sub-1 的任务（scope 过滤）：切回 Main 重渲染，任务段消失
        app.units.set_observe(ObserveTarget::Main);
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        assert!(
            !app.units
                .bar_segments
                .iter()
                .any(|(t, ..)| matches!(t, ObserveTarget::Task(_))),
            "主视图第二行不显示子 agent 的任务"
        );
        // 回到 sub-1：任务段回来
        app.units.set_observe(ObserveTarget::Sub("sub-1".into()));
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let task_seg = app
            .units
            .bar_segments
            .iter()
            .find(|(t, _, _, _)| matches!(t, ObserveTarget::Task(id) if id == "task-9"))
            .cloned()
            .expect("应有任务段");
        assert_eq!(task_seg.1, area.y + 1, "任务段在第二行");
        // 点任务段切换观察目标
        let cx = task_seg.2 + task_seg.3 / 2;
        app.mouse_press(cx, task_seg.1);
        app.mouse_release(cx, task_seg.1);
        assert!(
            matches!(&app.units.observe, ObserveTarget::Task(id) if id == "task-9"),
            "点第二行任务段应切到任务视图"
        );

        // 清空任务重渲染：高度仍是两行（固定），不在任务消失时抖矮
        app.units.apply_roster(SessionRosterView {
            main_agent: entry("main", "", RosterStatus::Idle),
            sub_agents: vec![entry("sub-1", "worker", RosterStatus::Running)],
            tasks: vec![],
        });
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        assert_eq!(
            app.units.bar_area.expect("渲染后有条区域").height,
            2,
            "无任务时高度仍固定两行"
        );
    }

    /// 名册行的装配自检：有发现挂 ⚠，没有发现不挂任何标记
    #[tokio::test]
    async fn roster_row_marks_readiness_findings() {
        use crate::tests::{readiness_finding, roster_entry};
        use wem_protocol::wire::agent::session::{ReadinessLevelView, SessionRosterView};

        let bar_text =
            |app: &crate::app::App, term: &ratatui::Terminal<ratatui::backend::TestBackend>| {
                let area = app.units.bar_area.expect("渲染后有条区域");
                let buf = term.backend().buffer();
                (area.y..area.y + area.height)
                    .map(|y| {
                        (area.x..area.x + area.width)
                            .map(|x| buf[(x, y)].symbol())
                            .collect::<String>()
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };

        let mut app = crate::tests::test_app().await;
        app.units.apply_roster(SessionRosterView {
            main_agent: roster_entry("main", RosterStatus::Idle),
            sub_agents: vec![roster_entry("sub-1", RosterStatus::Running)],
            tasks: Vec::new(),
        });
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 30)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let text = bar_text(&app, &term);
        assert!(!text.contains('⚠'), "没有发现不挂标记: {text}");

        let mut sub = roster_entry("sub-1", RosterStatus::Running);
        sub.readiness = vec![readiness_finding(
            ReadinessLevelView::Error,
            "端点 official 缺少 api_key",
        )];
        app.units.apply_roster(SessionRosterView {
            main_agent: roster_entry("main", RosterStatus::Idle),
            sub_agents: vec![sub],
            tasks: Vec::new(),
        });
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let text = bar_text(&app, &term);
        assert!(text.contains('⚠'), "有发现就挂 ⚠: {text}");
    }

    /// 状态域的三套说法（中文词 / 字形 / 是否在跑）同源：同一个枚举，穷尽 match
    #[test]
    fn status_vocabulary_is_single_sourced() {
        for (status, running) in [
            (RosterStatus::Running, true),
            (RosterStatus::Cancelling, true),
            (RosterStatus::WaitingForUser, false),
            (RosterStatus::Done, false),
            (RosterStatus::Failed, false),
            (RosterStatus::Idle, false),
            (RosterStatus::Hibernated, false),
            (RosterStatus::Cancelled, false),
            (RosterStatus::TimedOut, false),
        ] {
            assert_eq!(crate::app::units::is_running(status), running, "{status:?}");
        }
        assert_eq!(status_word(RosterStatus::Running), "运行中");
        assert_eq!(status_word(RosterStatus::Cancelling), "取消中");
        assert_eq!(status_word(RosterStatus::Done), "已完成");
        assert_eq!(status_word(RosterStatus::Failed), "失败");
        assert_eq!(status_word(RosterStatus::TimedOut), "超时");
        assert_eq!(status_glyph(RosterStatus::Done, 0).0, "✓");
        assert_eq!(status_glyph(RosterStatus::Failed, 0).0, "✗");
        // 退出码那一段从字段来，不再从状态字串里切
        assert_eq!(status_detail(Some(0)), " (exit 0)");
        assert_eq!(status_detail(None), "");
    }

    /// 终态任务不上底部条：名册留最近 20 条终态（给 /tasks 查），条上只放在跑的；
    /// 干完的挂在下面不动，用户会以为它还占着位置
    #[tokio::test]
    async fn finished_tasks_leave_the_bar() {
        use crate::app::ObserveTarget;
        use wem_protocol::wire::agent::session::{RosterStatus, SessionRosterView};

        let mut app = crate::tests::test_app().await;
        let mut done = crate::tests::roster_entry("t-done", RosterStatus::Done);
        done.agent_id = Some("main".into());
        done.summary = "cargo build".into();
        done.exit_code = Some(0);
        let mut running = crate::tests::roster_entry("t-run", RosterStatus::Running);
        running.agent_id = Some("main".into());
        running.summary = "cargo test".into();
        app.units.apply_roster(SessionRosterView {
            main_agent: crate::tests::roster_entry("main", RosterStatus::Idle),
            sub_agents: Vec::new(),
            tasks: vec![done, running],
        });
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 30)).unwrap();
        term.draw(|f| crate::ui::render(f, &mut app)).unwrap();
        let on_bar: Vec<&str> = app
            .units
            .bar_segments
            .iter()
            .filter_map(|(t, ..)| match t {
                ObserveTarget::Task(id) => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(on_bar, vec!["t-run"], "只有还在跑的任务上条");
    }

    /// 全部装得下：窗口从头到尾
    #[test]
    fn window_all_fits() {
        let widths = [5u16, 5, 5];
        let (start, end) = loop_window(&widths, 0, 40);
        assert_eq!((start, end), (0, 3));
    }

    /// 选中段在窗口外：窗口滑到选中段
    #[test]
    fn window_slides_to_selection() {
        // 预算 12：从头只能放下 2 段（1 + 5 + 5 = 11，第 3 段放不下）
        let widths = [5u16, 5, 5, 5, 5];
        let (start, end) = loop_window(&widths, 4, 12);
        assert_eq!(start, 4, "窗口滑到选中段");
        assert!(start < end, "选中段可见");
    }

    /// 选中段超宽（宽于预算）：窗口停在它，至少可见开头
    #[test]
    fn window_oversized_segment_still_visible() {
        let widths = [5u16, 60, 5];
        let (start, _) = loop_window(&widths, 1, 12);
        assert_eq!(start, 1);
    }

    /// Main 段不抄阶段词（归输入框标题单一来源）：忙碌时只加忙碌字形
    #[tokio::test]
    async fn main_segment_omits_phase_word() {
        use crate::app::AppPhase;
        use ratatui::layout::Rect;

        let mut app = crate::tests::test_app().await;
        app.phase = AppPhase::ExecutingTools;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 1)).unwrap();
        terminal
            .draw(|f| super::render(f, Rect::new(0, 0, 60, 1), &mut app))
            .unwrap();
        let buf = terminal.backend().buffer();
        let text: String = (0..buf.area.width)
            .map(|x| buf[(x, 0)].symbol())
            .filter(|s| !s.is_empty())
            .collect();
        assert!(text.contains("main"), "{text}");
        assert!(!text.contains("working"), "条上不该出现阶段词: {text}");
    }
}

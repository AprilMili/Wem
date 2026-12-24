//! Header 状态栏（1 行）—— 对标 Claude Code / CodeWhale HeaderWidget
//!
//! 职责：连接状态 + 环境（model / context%）。

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use unicode_width::UnicodeWidthStr;

use crate::app::App;
use crate::app::root::env::{CONTEXT_CRIT_PCT, CONTEXT_WARN_PCT};
use crate::ui::base::theme;

pub fn render_header(f: &mut Frame, area: Rect, app: &App) {
    if area.height < 1 || area.width < 20 {
        return;
    }
    let w = area.width as usize;

    // 左侧不画「连接正常」的绿点：一个只表示「一切正常」的图标不携带任何
    // 信息，却常驻左上角。断线才有文案——那一刻它才是信息。品牌字与路径
    // 同理已移除（路径在会话选择页里已有）
    let mut spans: Vec<Span> = Vec::new();
    if !app.agent.client.connected() {
        spans.push(Span::styled(
            " reconnecting…",
            Style::default().fg(theme::error()),
        ));
    }
    // 运行阶段（谁在跑、跑多久、重试到第几次、为何在等）是全局事实，放全局那一行。
    // 常驻输入框的上边框左角的话，长起来会把边框挤成一条消息、还把输入框
    // 顶得更高；框顶只留与输入本身相关的标签（审批 / 回执）
    // 阶段行分两段：必写段（阶段词、本轮用时、重试次数与倒计时）先拼；可让位段
    //（静默原因、重试原因）等右侧芯片按优先级定好后再吃剩下的宽度
    let now = std::time::Instant::now();
    // 重试倒计时过期就整段收起：重试已发出，倒计时走完还写「Ns 后」就是假话
    let retry_wait = app
        .retry
        .as_ref()
        .and_then(|retry| retry.secs_left(now).map(|secs| (retry, secs)));
    let mut state = String::new();
    let mut state_color = None;
    if app.phase.is_busy() {
        let (label, color) = crate::ui::shell::units::phase_label(app.phase);
        let lead = if spans.is_empty() { " " } else { "  · " };
        state.push_str(lead);
        state.push_str(label);
        // 没有起始时刻（刚进阶段）就不写用时，只留阶段词
        if let Some(started) = app.run_started {
            state.push_str(" · ");
            state.push_str(&crate::ui::base::text::fmt_elapsed(started.elapsed()));
        }
        // 重试等待：第几次、还要多久（从事件到达起倒数）。原因在可让位段
        if let Some((retry, secs)) = retry_wait {
            state.push_str(&format!(
                " · 重试 {}/{} · {secs}s 后",
                retry.attempt, retry.max_attempts
            ));
        }
        state_color = Some(color);
    }

    // 右侧环境芯片：model / context%，按显示顺序建表
    // 每项带优先级（数值小 = 重要）：宽度不够时从最不重要的开始丢，而不是
    // 整组不画——60 列上一个长分支名就能把 model 和红色 ctx 预警一起
    // 吞掉，屏幕上只剩文件夹名
    //   0 = ctx 预警（≥80%，越界风险最该看见）、1 = model、2 = 普通 ctx%、
    //   3 = cache 命中率（省钱信号，比上下文占用次要）、4 = 输出速率 tok/s
    //   （「此刻多快」，最先让位）
    // 上下文阈值与上下文页进度条同源（app::env::CONTEXT_*_PCT），占用率也只
    // 在 app::env::context_percent 算一次（主视图与子 agent 共用这一份算式）；
    // 缓存命中率的阈值只此处用，留本地。
    // 颜色规则同步在 docs/06-clients/tui/06-visuals.md
    const CACHE_HIT_GOOD_PCT: u32 = 50;
    // 环境芯片的来源由观察目标决定：主视图读会话环境；观察子 agent 时换成
    // 「它自己」的事实——模型取该 agent roster 行（App::viewpoint_model），
    // ctx%、cache% 读该 agent 自己的 Usage 累积，tok/s 读它自己的流。都有对应
    // 事件，不拿主 agent 的数冒充；没有观测就不显示（流停下速率即无，判据在
    // StreamRate）。任务视图不跑模型（后台命令没有 model/窗口），口径同主视图
    let (context_pct, cache_pct, tokens_per_second) = match &app.units.observe {
        crate::app::ObserveTarget::Sub(id) => {
            let usage = app.units.usage.get(id);
            let rate = app
                .units
                .views
                .get(id)
                .and_then(|view| view.chat.stream_rate.tokens_per_second(now));
            (
                usage.and_then(|u| u.context_percent()),
                usage.and_then(|u| u.cache_hit_percent()),
                rate,
            )
        }
        _ => (
            app.env.context_percent(),
            app.env.last_cache_hit_percent(),
            app.main.chat.stream_rate.tokens_per_second(now),
        ),
    };
    let mut chips: Vec<(u8, String, Style)> = Vec::new();
    // 芯片按语义顺序摆放（model → ctx → cache → tok/s），优先级只决定宽度不够时
    // 先丢谁，不改变顺序——按优先级排列的话，宽屏上读起来是「ctx · cache ·
    // model」，与环境信息的主次关系相反
    let (model_text, model_style) = match app.viewpoint_model() {
        Some(model) => (model, Style::default().fg(theme::accent())),
        // 未知模型的文案只有一份（App::viewpoint_model_label）：默认模型或占位符
        None => (
            app.viewpoint_model_label(),
            Style::default().fg(theme::subtle()),
        ),
    };
    chips.push((1, model_text, model_style));
    if let Some(pct) = context_pct {
        let (color, prio) = if pct >= CONTEXT_CRIT_PCT {
            (theme::error(), 0)
        } else if pct >= CONTEXT_WARN_PCT {
            (theme::warning(), 0)
        } else {
            (theme::text(), 2)
        };
        chips.push((prio, format!("ctx {pct}%"), Style::default().fg(color)));
    }
    // 输入缓存命中率，取最近一次上报：命中高是省钱信号，给绿色。累计平均一收敛
    // 就不动了，压缩、改前缀造成的回退也看不出来，所以芯片用单次值（/status 给累计）。
    // 还没观测到上报时回 None，不显示（而不是显示 0%）
    if let Some(hit) = cache_pct {
        let color = if hit >= CACHE_HIT_GOOD_PCT {
            theme::success()
        } else {
            theme::text()
        };
        chips.push((3, format!("cache {hit}%"), Style::default().fg(color)));
    }
    if let Some(rate) = tokens_per_second {
        chips.push((
            4,
            format!("{rate} tok/s"),
            Style::default().fg(theme::text()),
        ));
    }
    const SEP_W: usize = 2;
    // 芯片按优先级定在必写段之后：必写段之外先满足芯片，剩余宽度才轮到可让位段。
    // 观察目标不在这里重复点名：一屏一身份——观察视图的标题已经写清
    //「在看哪个单元」，header 只提供环境数据（模型 / ctx%）。再挂一枚
    //「▸ 🧩 名字」芯片，就与标题、单元条、输入框目标芯片同说一件事
    // 取舍：先丢优先级最低的，至少留一项
    let base_left_w: usize =
        spans.iter().map(|s| s.width()).sum::<usize>() + UnicodeWidthStr::width(state.as_str());
    // 预留：1 空格间隔 + 1 列右侧边距（芯片不与终端右边缘贴死；面板背景
    // 仍铺满整行）
    let budget = w.saturating_sub(base_left_w + 2);
    let mut keep = vec![true; chips.len()];
    let used = |keep: &Vec<bool>| -> usize {
        let n = keep.iter().filter(|k| **k).count();
        if n == 0 {
            return 0;
        }
        let sum: usize = chips
            .iter()
            .zip(keep)
            .filter(|(_, k)| **k)
            .map(|((_, text, _), _)| UnicodeWidthStr::width(text.as_str()))
            .sum();
        sum + SEP_W * (n - 1)
    };
    let mut by_priority: Vec<usize> = (0..chips.len()).collect();
    by_priority.sort_by_key(|&i| std::cmp::Reverse(chips[i].0));
    for &i in &by_priority {
        if used(&keep) <= budget || keep.iter().filter(|k| **k).count() <= 1 {
            break;
        }
        keep[i] = false;
    }

    // 可让位段（静默原因在前：它说的是此刻在等什么）是整行最不重要的文字：
    // 芯片定下来之后的余量给它。每个词自带「 · 」占 3 列，正文只拿余量减 3；
    // 余量自己还得留出芯片前的 1 列间隔与右侧的 1 列边距——少留一列，原因写满
    // 余量时 padding 就成了 0，整组芯片在装配那一步被静默丢掉
    if app.phase.is_busy() {
        let mut spare = w.saturating_sub(base_left_w + used(&keep) + 2);
        let mut yieldable: Vec<String> = app.stall_reason().into_iter().collect();
        if let Some((retry, _)) = retry_wait {
            yieldable.push(retry.reason.clone());
        }
        for text in yieldable {
            let text = crate::ui::base::text::truncate_width(&text, spare.saturating_sub(3));
            if text.is_empty() {
                continue;
            }
            spare = spare.saturating_sub(UnicodeWidthStr::width(text.as_str()) + 3);
            state.push_str(&format!(" · {text}"));
        }
    }
    if let Some(color) = state_color {
        spans.push(Span::styled(
            state,
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ));
    }
    let left_w: usize = spans.iter().map(|s| s.width()).sum();

    // 装配（唯一幸存者还超宽时按列截断——超长分支名不该撑破 header）
    let survivors = keep.iter().filter(|k| **k).count();
    let mut right: Vec<Span> = Vec::new();
    for (i, (_, text, style)) in chips.iter().enumerate() {
        if !keep[i] {
            continue;
        }
        let text = if survivors == 1 {
            crate::ui::base::text::truncate_width(text, budget)
        } else {
            text.clone()
        };
        if !right.is_empty() {
            right.push(Span::raw("  "));
        }
        right.push(Span::styled(text, *style));
    }

    // 弹性空白 + 右侧
    let padding = w.saturating_sub(left_w + used(&keep) + 1);
    if padding > 0 {
        spans.push(Span::raw(" ".repeat(padding)));
        spans.extend(right);
    }

    // 整行铺面板背景（span 未指定 bg 的地方继承，chip 类自带 bg 不受影响）
    f.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(theme::surface_raised())),
        area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::roster_entry;
    use wem_protocol::wire::agent::context::ContextUsedView;
    use wem_protocol::wire::agent::session::{RosterEntryView, RosterStatus, SessionRosterView};

    /// 观测到上报后状态栏出现缓存命中率芯片（没有上报时不显示）
    #[tokio::test]
    async fn cache_hit_chip_shows_after_usage() {
        let mut app = crate::tests::test_app().await;
        assert!(!render_once(&app).contains("cache"), "无上报时不显示命中率");

        app.env.total_input_tokens = 10_000;
        app.env.total_cached_input_tokens = 7_500;
        // 芯片取最近一次上报：光有累计值不够
        app.env.record_usage_report(10_000, 7_500, 10);
        let text = render_once(&app);
        assert!(text.contains("cache 75%"), "应显示缓存命中率: {text:?}");
    }

    /// 上下文芯片的百分比来自 EnvInfo::context_percent（与 /status、上下文页
    /// 同源）；窗口未知时不出现芯片
    #[tokio::test]
    async fn context_chip_uses_the_single_percent() {
        let mut app = crate::tests::test_app().await;

        app.env.used = ContextUsedView::default();
        app.env.budget_tokens = 0;
        assert!(!render_once(&app).contains("ctx"), "窗口未知时不显示芯片");

        app.env.used.total = 90_000;
        app.env.budget_tokens = 100_000;
        assert!(
            render_once(&app).contains("ctx 90%"),
            "芯片应显示 context_percent 的值"
        );
    }

    fn render_at(app: &App, width: u16) -> String {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 1))
            .expect("test backend");
        term.draw(|f| render_header(f, f.area(), app))
            .expect("render");
        let buf = term.backend().buffer();
        (0..width).map(|x| buf[(x, 0)].symbol()).collect()
    }

    fn render_once(app: &App) -> String {
        render_at(app, 100)
    }

    /// 缓冲区里宽字符占两格、第二格是空的：去掉所有空白再比对
    fn flat_at(app: &App, width: u16) -> String {
        render_at(app, width)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect()
    }

    fn flat(app: &App) -> String {
        flat_at(app, 100)
    }

    /// 名册夹具：主 agent（idle，模型 main-model）与一个运行中的子 agent s1，
    /// 两行都带名字；子 agent 的模型由参数给（空串 = 首次推送还没带上模型）
    fn roster_with_sub(model: &str) -> SessionRosterView {
        let row = |id: &str, status: RosterStatus, model: &str| RosterEntryView {
            name: "修复登录".into(),
            model: model.into(),
            ..roster_entry(id, status)
        };
        SessionRosterView {
            main_agent: row("main", RosterStatus::Idle, "main-model"),
            sub_agents: vec![row("s1", RosterStatus::Running, model)],
            tasks: Vec::new(),
        }
    }

    /// 观察子 agent 时环境芯片换成它自己的：模型取 roster 行，ctx% 与
    /// cache% 取该 agent 自己的 Usage 累积。主 agent 的数字不能顶替
    ///（顶替了就是「header 显示的是主 agent 数据」）
    #[tokio::test]
    async fn observing_a_sub_agent_shows_its_own_model_and_context() {
        let mut app = crate::tests::test_app().await;
        app.env.model = Some("main-model".into());
        app.env.used.total = 90_000;
        app.env.budget_tokens = 100_000;
        app.env.total_input_tokens = 10_000;
        app.env.total_cached_input_tokens = 7_500;
        app.env.record_usage_report(10_000, 7_500, 10);
        app.units.apply_roster(roster_with_sub("sub-model"));
        app.units
            .set_observe(crate::app::ObserveTarget::Sub("s1".into()));

        // 还没有该 agent 的用量：不显示 ctx% / cache%，更不拿主 agent 的
        // 90% 顶替
        let text = render_once(&app);
        assert!(
            text.contains("sub-model"),
            "模型芯片应是该 agent 自己的: {text:?}"
        );
        assert!(!text.contains("ctx"), "没有用量就不显示 ctx%: {text:?}");
        assert!(
            !text.contains("cache"),
            "没有该 agent 的观测就不显示 cache: {text:?}"
        );
        assert!(
            !text.contains("🧩"),
            "观察身份由视图标题说，header 不重复: {text:?}"
        );

        app.units.usage.insert(
            "s1".into(),
            crate::app::units::SubUsage {
                used: ContextUsedView {
                    total: 30_000,
                    ..Default::default()
                },
                budget_tokens: 60_000,
                total_input_tokens: 8_000,
                total_cached_input_tokens: 6_000,
                last_input_tokens: 8_000,
                last_cached_input_tokens: 6_000,
            },
        );
        let text = render_once(&app);
        assert!(
            text.contains("ctx 50%"),
            "ctx% 应是该 agent 自己的用量: {text:?}"
        );
        assert!(
            text.contains("cache 75%"),
            "cache% 应是该 agent 自己最近一次上报的命中率（6000/8000）: {text:?}"
        );

        // 回主视图：口径回到会话环境
        app.units.set_observe(crate::app::ObserveTarget::Main);
        let text = render_once(&app);
        assert!(text.contains("main-model"));
        assert!(text.contains("ctx 90%"));
        assert!(text.contains("cache 75%"));
    }

    /// roster 行还没有模型名（首次推送就在观察）时用 dim 占位符，不编一个
    /// 模型名出来
    #[tokio::test]
    async fn unknown_sub_agent_model_shows_a_placeholder() {
        let mut app = crate::tests::test_app().await;
        app.env.model = Some("main-model".into());
        app.units.apply_roster(roster_with_sub(""));
        app.units
            .set_observe(crate::app::ObserveTarget::Sub("s1".into()));

        let text = render_once(&app);
        assert!(text.contains('…'), "缺模型名用占位符: {text:?}");
        assert!(
            !text.contains("main-model"),
            "不回落到主 agent 的模型名: {text:?}"
        );
    }

    /// 运行阶段在 header：阶段词常驻，静默够久才补「为何在等」。不写中断键提示——
    /// 跑起来时用户知道 Esc，常驻文字只在挤宽度
    #[tokio::test]
    async fn running_state_lives_in_header() {
        let mut app = crate::tests::test_app().await;
        assert!(!flat(&app).contains("responding"), "空闲不显示运行态");
        app.phase = crate::app::AppPhase::Streaming;
        let fresh = flat(&app);
        assert!(fresh.contains("responding"), "阶段词: {fresh:?}");
        assert!(!fresh.contains("Esc/Ctrl+C"), "不写中断键提示: {fresh:?}");
        assert!(!fresh.contains("等待模型响应"), "30 秒内不解释: {fresh:?}");

        app.last_activity = std::time::Instant::now() - std::time::Duration::from_secs(31);
        let stalled = flat(&app);
        assert!(
            stalled.contains("等待模型响应"),
            "静默够久要解释: {stalled:?}"
        );
    }

    fn retrying(app: &mut App, reason: &str) {
        app.phase = crate::app::AppPhase::Streaming;
        app.retry = Some(crate::app::RetryWait {
            attempt: 2,
            max_attempts: 5,
            since: std::time::Instant::now(),
            delay: std::time::Duration::from_millis(4_000),
            reason: reason.into(),
        });
    }

    /// 重试期间阶段行写明第几次、还要多久、为什么；静默再久也不补「等待模型响应」
    #[tokio::test]
    async fn a_retry_wait_is_written_into_the_phase_line() {
        let mut app = crate::tests::test_app().await;
        app.phase = crate::app::AppPhase::Streaming;
        assert!(!flat(&app).contains("重试"), "没有重试就不写");

        retrying(&mut app, "API error (status 503): 上游暂时不可用");
        let text = flat(&app);
        assert!(text.contains("重试2/5·4s后"), "第几次、还要多久: {text:?}");
        assert!(
            text.contains("APIerror(status503):上游暂时不可用"),
            "原因摘要接在阶段行里: {text:?}"
        );

        app.last_activity = std::time::Instant::now() - std::time::Duration::from_secs(31);
        assert!(
            !flat(&app).contains("等待模型响应"),
            "事实是重试，不再补兜底那句"
        );
    }

    /// 原因是整行最可以让位的文字：放不下按宽度截断，但不挤掉右侧芯片
    /// （写满余量的那一刻才是最容易把芯片挤没的，所以 64 列正好压在这里）
    #[tokio::test]
    async fn a_long_retry_reason_is_cut_to_the_spare_width_without_starving_the_last_chip() {
        let mut app = crate::tests::test_app().await;
        retrying(&mut app, "API error (status 503): 上游暂时不可用");

        let text = flat_at(&app, 64);
        assert!(text.contains("APIerror"), "原因前半截留着: {text:?}");
        assert!(!text.contains("上游"), "放不下的尾部不写: {text:?}");
        assert!(text.contains('…'), "截断要给出省略号: {text:?}");
        assert!(text.contains("test"), "model 芯片仍在: {text:?}");
        assert!(text.contains("ctx0%"), "ctx% 芯片仍在: {text:?}");
    }

    /// 重试等待有期限：倒计时走完就不再写「Ns 后」、原因收起，静默够久后兜底的
    /// 「等待模型响应」回来——重试已发出，阶段行不能一直停在「1s 后」
    #[tokio::test]
    async fn an_expired_retry_wait_stops_claiming_a_countdown() {
        let mut app = crate::tests::test_app().await;
        retrying(&mut app, "API error (status 503): 上游暂时不可用");
        if let Some(retry) = app.retry.as_mut() {
            retry.since = std::time::Instant::now() - std::time::Duration::from_secs(10);
        }
        app.last_activity = std::time::Instant::now() - std::time::Duration::from_secs(31);
        let text = flat(&app);
        assert!(!text.contains("重试"), "等待已走完，不再写倒计时: {text:?}");
        assert!(!text.contains("APIerror"), "原因随之收起: {text:?}");
        assert!(text.contains("等待模型响应"), "兜底那句回来: {text:?}");
    }

    /// 阶段行里的用时只有本轮：从发出去那一刻起常驻，没有起始时刻就不写
    #[tokio::test]
    async fn the_phase_line_shows_the_run_elapsed_only() {
        let mut app = crate::tests::test_app().await;
        app.phase = crate::app::AppPhase::Streaming;
        let text = flat(&app);
        assert!(!text.contains("·"), "没有起点只留阶段词: {text:?}");

        app.run_started = Some(std::time::Instant::now() - std::time::Duration::from_secs(62));
        let text = flat(&app);
        assert!(text.contains("responding·1m2s"), "本轮用时: {text:?}");
    }

    /// tok/s 芯片只在有流式输出时出现：增量到达后出现，流一结束（工具开跑、本轮
    /// 落定）就消失——阶段行还在，证明不是整行没画
    #[tokio::test]
    async fn tokens_per_second_chip_shows_only_while_the_stream_is_arriving() {
        use wem_protocol::wire::agent::event::AgentEvent;

        let mut app = crate::tests::test_app().await;
        app.phase = crate::app::AppPhase::Streaming;
        app.main.chat.apply_event(&AgentEvent::TextDelta {
            text: String::new(),
        });
        assert!(!render_once(&app).contains("tok/s"), "没有增量就没有速率");

        // 400 个 ASCII 字符 = 100 token，起步按最短一秒计 → 100 tok/s
        app.main.chat.apply_event(&AgentEvent::TextDelta {
            text: "x".repeat(400),
        });
        let text = render_once(&app);
        assert!(text.contains("100 tok/s"), "{text:?}");

        // 模型转去调工具：这条流结束，芯片消失
        app.phase = crate::app::AppPhase::ExecutingTools;
        app.main.chat.apply_event(&AgentEvent::ToolCallBegin {
            id: "t1".into(),
            name: "read_file".into(),
            args: serde_json::json!({"path": "a.md"}),
        });
        let text = render_once(&app);
        assert!(text.contains("working"), "阶段行还在: {text:?}");
        assert!(!text.contains("tok/s"), "流结束芯片就消失: {text:?}");

        // 思考增量也是模型在出的 token；落定同样作废
        app.phase = crate::app::AppPhase::Streaming;
        app.main.chat.apply_event(&AgentEvent::ThinkingDelta {
            text: "想".repeat(100),
        });
        assert!(render_once(&app).contains("100 tok/s"), "思考期间也报速率");
        app.main.chat.finalize_streaming();
        assert!(!render_once(&app).contains("tok/s"), "落定后消失");
    }

    /// tok/s 是优先级最低的芯片：窄宽度下它先于 ctx%、model 让位。
    /// 逐列收窄到它刚消失的那一列，而不是写死一个宽度——基准宽度与芯片宽度
    /// 一变，写死的列就会跑到「什么都还没丢」的地方去
    #[tokio::test]
    async fn tokens_per_second_is_the_first_chip_dropped_when_narrow() {
        use wem_protocol::wire::agent::event::AgentEvent;

        let mut app = crate::tests::test_app().await;
        app.phase = crate::app::AppPhase::Streaming;
        app.main.chat.apply_event(&AgentEvent::TextDelta {
            text: "x".repeat(400),
        });
        let wide = render_at(&app, 60);
        assert!(wide.contains("100 tok/s"), "放得下就显示: {wide:?}");

        let mut width = 60;
        while width > 20 && render_at(&app, width).contains("tok/s") {
            width -= 1;
        }
        let narrow = render_at(&app, width);
        assert!(
            !narrow.contains("tok/s"),
            "{width} 列上先丢 tok/s: {narrow:?}"
        );
        assert!(narrow.contains("ctx"), "ctx% 留着: {narrow:?}");
        assert!(narrow.contains("test"), "model 留着: {narrow:?}");
    }

    /// 模型未知时的文案：主视图/任务视图（None）写「默认模型」，不露空串；
    /// 观察子 agent 而它自己的模型还没到是占位符「…」，不写成默认模型
    #[tokio::test]
    async fn unknown_model_chip_says_default_only_on_the_main_view() {
        let mut app = crate::tests::test_app().await;
        app.env.model = None;
        let text = flat(&app);
        assert!(
            text.contains("默认模型"),
            "主视图 None 应显示默认模型: {text:?}"
        );
        assert!(!text.contains('…'), "主视图不显示占位符: {text:?}");

        app.env.model = Some("main-model".into());
        app.units.apply_roster(roster_with_sub(""));
        app.units
            .set_observe(crate::app::ObserveTarget::Sub("s1".into()));
        let text = flat(&app);
        assert!(text.contains('…'), "子 agent 未知模型是占位符: {text:?}");
        assert!(
            !text.contains("默认模型") && !text.contains("main-model"),
            "子 agent 未知不写成默认模型、也不拿主 agent 的顶替: {text:?}"
        );
    }
}

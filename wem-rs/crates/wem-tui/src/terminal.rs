//! 终端生命周期：进入 = 先复位再启用，退出 = 恢复。两端对称。
//!
//! 为什么进入要先复位：同一终端里，上一个实例可能没走完正常退出（Ctrl+C
//! 后的异常路径、崩溃、被 kill），Guard 没机会执行，终端里留着它启用的
//! 模式。新实例只「叠加启用」不清理的话，残留会一直跟着：
//! - 悬空的同步更新块（BSU 已发、ESU 没到）最要紧——终端会把新实例
//!   的帧继续攒着不画，「同终端重启后回显发粘」正是这个形态；
//! - 双推的 kitty 键盘档、残留的鼠标捕获 / 焦点上报 / bracketed paste。
//!
//! 复位序列全部幂等（多关无害，不支持的终端直接忽略），一次 queue 一次
//! flush——Windows 上每次写都是一次 ConPTY 往返。对标：CodeWhale 的
//! recover_terminal_modes（FocusGained 时重放）、Codex 每次 poll 前重申
//! 输入模式。

use std::io::{self, Write};

use crossterm::cursor::Show;
use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::queue;
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen};

/// 进入：复位残留 → raw mode → 启用本实例需要的模式
pub fn enter() -> io::Result<()> {
    let mut out = io::stdout();
    // ── 复位：清掉上一实例可能留下的模式（全部幂等）──
    // 结束任何悬空的同步更新块（\x1b[?2026l）
    let _ = out.write_all(b"\x1b[?2026l");
    // kitty 键盘档：可能被 push 过多层，连 pop 两次清干净
    let _ = queue!(out, PopKeyboardEnhancementFlags);
    let _ = queue!(out, PopKeyboardEnhancementFlags);
    let _ = queue!(
        out,
        DisableMouseCapture,
        DisableFocusChange,
        DisableBracketedPaste,
        LeaveAlternateScreen,
        Show
    );

    // ── 启用 ──
    crossterm::terminal::enable_raw_mode()?;
    queue!(
        out,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableFocusChange,
        EnableBracketedPaste
    )?;
    // 键盘增强协议：支持的终端（Kitty / WezTerm / Ghostty）才会把 Shift+Enter
    // 的修饰位送过来。Windows Terminal 不支持（VT 输入模式下 Enter 只发 \r），
    // 在它上面换行用 Alt+Enter（ESC+CR）或 Ctrl+J
    let _ = queue!(
        out,
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    );
    out.flush()
}

/// 退出恢复：TerminalGuard::drop 调用（正常退出与异常路径同一份）
pub fn restore() {
    let _ = crossterm::terminal::disable_raw_mode();
    let mut out = io::stdout();
    // 先收掉悬空的同步更新块：本实例若在 BSU 与 ESU 之间被打断（Ctrl+C / 关窗 /
    // panic），终端会一直攒着帧不画——和 enter() 的第一句同一串复位，别漏
    let _ = out.write_all(b"\x1b[?2026l");
    let _ = queue!(
        out,
        PopKeyboardEnhancementFlags,
        DisableMouseCapture,
        DisableFocusChange,
        DisableBracketedPaste,
        LeaveAlternateScreen,
        Show
    );
    let _ = out.flush();
}

/// 装 panic hook：panic 先恢复终端再打错误（默认 hook 会把回溯打在备用屏里，
/// 退出后就看不见了；Guard 的 Drop 也兜不住 sync block 那种半截状态）。
/// 只装一次，同一个 panic 会先走这里再看 Guard 的 drop——两句 restore 幂等
pub fn install_panic_hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            previous(info);
        }));
    });
}

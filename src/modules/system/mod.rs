use egui::{Align2, FontId, Painter, Rect, pos2, vec2};

use crate::app::i18n::{pick, tr};
use crate::app::theme::THEME;
use crate::core::metrics::{MetricsSnapshot, human_bytes};
use crate::ui::components::bar::{bar, usage_color};
use crate::ui::components::graph::line_graph;
use crate::ui::components::panel::{clamp_text, kv_row, panel};

pub fn draw_sysinfo(painter: &Painter, rect: Rect, metrics: &MetricsSnapshot) {
    let inner = panel(painter, rect, tr("系统 // 信息", "SYSTEM // INFO"));

    let rows = [
        (tr("主机", "HOST"), metrics.host.clone()),
        (tr("内核", "KERNEL"), clamp_text(&metrics.kernel, 20)),
        (tr("发行版", "DISTRO"), clamp_text(&metrics.os, 20)),
        (tr("处理器", "CPU"), clamp_text(&metrics.cpu_brand, 20)),
        (tr("运行时间", "UPTIME"), format_uptime(metrics.uptime)),
        (tr("进程", "PROCS"), metrics.processes.to_string()),
        (
            tr("负载", "LOAD"),
            format!(
                "{:.2}  {:.2}  {:.2}",
                metrics.load[0], metrics.load[1], metrics.load[2]
            ),
        ),
    ];

    for (index, (label, value)) in rows.iter().enumerate() {
        kv_row(painter, inner, index, label, value, THEME.text);
    }
}

pub fn draw_cpu(painter: &Painter, rect: Rect, metrics: &MetricsSnapshot) {
    let inner = panel(painter, rect, tr("处理器 // 负载", "CPU // LOAD"));
    if inner.height() < 10.0 {
        return;
    }

    painter.text(
        pos2(inner.min.x, inner.min.y),
        Align2::LEFT_TOP,
        format!("{:.0}%", metrics.cpu_avg),
        FontId::monospace(21.0),
        usage_color(metrics.cpu_avg),
    );

    let graph = Rect::from_min_max(pos2(inner.min.x + 56.0, inner.min.y), inner.max);
    painter.text(
        pos2(graph.min.x, inner.min.y),
        Align2::LEFT_TOP,
        pick(
            format!(
                "{}核 · 负载 {:.2}",
                metrics.cpu_per_core.len(),
                metrics.load[0]
            ),
            format!(
                "{}T · LOAD {:.2}",
                metrics.cpu_per_core.len(),
                metrics.load[0]
            ),
        ),
        FontId::monospace(8.0),
        THEME.muted,
    );
    let graph = Rect::from_min_max(pos2(graph.min.x, inner.min.y + 12.0), inner.max);
    if graph.height() > 6.0 {
        line_graph(
            painter,
            graph,
            &[(metrics.cpu_hist.as_slice(), THEME.accent)],
            100.0,
        );
        painter.text(
            pos2(graph.max.x - 3.0, graph.min.y + 1.0),
            Align2::RIGHT_TOP,
            "90s",
            FontId::monospace(7.0),
            THEME.muted,
        );
    }
}

/// Scrollable process list. `scroll` is the first visible row.
pub fn draw_tasks(painter: &Painter, rect: Rect, metrics: &MetricsSnapshot, scroll: usize) {
    let inner = panel(painter, rect, tr("任务 // 进程", "TASKS // PROCESS"));
    if inner.height() < 22.0 {
        return;
    }

    let header_y = inner.min.y;
    painter.text(
        pos2(inner.min.x, header_y),
        Align2::LEFT_TOP,
        "PID",
        FontId::monospace(8.0),
        THEME.muted,
    );
    painter.text(
        pos2(inner.min.x + 42.0, header_y),
        Align2::LEFT_TOP,
        tr("名称", "NAME"),
        FontId::monospace(8.0),
        THEME.muted,
    );
    painter.text(
        pos2(inner.max.x - 74.0, header_y),
        Align2::RIGHT_TOP,
        "CPU%",
        FontId::monospace(8.0),
        THEME.muted,
    );
    painter.text(
        pos2(inner.max.x, header_y),
        Align2::RIGHT_TOP,
        tr("内存", "MEM"),
        FontId::monospace(8.0),
        THEME.muted,
    );

    let rows = ((inner.height() - 16.0) / 15.0).floor() as usize;
    if rows == 0 || metrics.process_rows.is_empty() {
        return;
    }
    let scroll = scroll.min(metrics.process_rows.len().saturating_sub(1));
    let list = Rect::from_min_max(
        pos2(inner.min.x, inner.min.y + 15.0),
        pos2(inner.max.x, inner.max.y),
    );
    let clip = painter.with_clip_rect(list);
    for (index, process) in metrics
        .process_rows
        .iter()
        .skip(scroll)
        .take(rows)
        .enumerate()
    {
        let y = list.min.y + index as f32 * 15.0;
        let name_width = ((list.width() - 150.0) / 5.0) as usize;
        clip.text(
            pos2(list.min.x, y),
            Align2::LEFT_TOP,
            format!("{:>5}", process.pid),
            FontId::monospace(9.0),
            THEME.muted,
        );
        clip.text(
            pos2(list.min.x + 42.0, y),
            Align2::LEFT_TOP,
            clamp_text(&process.name, name_width.max(6)),
            FontId::monospace(9.5),
            THEME.text,
        );
        clip.text(
            pos2(list.max.x - 74.0, y),
            Align2::RIGHT_TOP,
            format!("{:>5.1}", process.cpu),
            FontId::monospace(9.0),
            usage_color(process.cpu),
        );
        clip.text(
            pos2(list.max.x, y),
            Align2::RIGHT_TOP,
            human_bytes(process.mem),
            FontId::monospace(8.5),
            THEME.muted,
        );
    }

    // Scrollbar on the right edge.
    if metrics.process_rows.len() > rows {
        let track = Rect::from_min_max(
            pos2(rect.max.x - 2.0, list.min.y),
            pos2(rect.max.x - 1.0, list.max.y),
        );
        let fraction = rows as f32 / metrics.process_rows.len() as f32;
        let thumb_h = (track.height() * fraction).max(10.0);
        let travel = track.height() - thumb_h;
        let offset = scroll as f32 / (metrics.process_rows.len() - rows) as f32;
        painter.rect_filled(
            Rect::from_min_size(
                pos2(track.min.x, track.min.y + travel * offset),
                vec2(track.width(), thumb_h),
            ),
            0.0,
            THEME.accent_dim,
        );
    }
}

pub fn draw_memory(painter: &Painter, rect: Rect, metrics: &MetricsSnapshot) {
    let inner = panel(painter, rect, tr("内存 // 交换", "MEMORY // SWAP"));

    let used_gb = metrics.mem_used as f64 / 1024.0 / 1024.0 / 1024.0;
    let total_gb = metrics.mem_total as f64 / 1024.0 / 1024.0 / 1024.0;
    let percent = if metrics.mem_total > 0 {
        metrics.mem_used as f32 / metrics.mem_total as f32 * 100.0
    } else {
        0.0
    };
    let swap_percent = if metrics.swap_total > 0 {
        metrics.swap_used as f32 / metrics.swap_total as f32 * 100.0
    } else {
        0.0
    };

    // Compact single-line layout for short panels.
    if inner.height() < 56.0 {
        painter.text(
            pos2(inner.min.x, inner.min.y),
            Align2::LEFT_TOP,
            format!("{used_gb:.1} / {total_gb:.1} GB"),
            FontId::monospace(11.0),
            THEME.accent,
        );
        painter.text(
            pos2(inner.max.x, inner.min.y + 1.0),
            Align2::RIGHT_TOP,
            pick(
                format!("内存 {percent:.0}% · 交换 {swap_percent:.0}%"),
                format!("MEM {percent:.0}% · SWP {swap_percent:.0}%"),
            ),
            FontId::monospace(8.0),
            THEME.muted,
        );
        if inner.height() > 26.0 {
            bar(
                painter,
                Rect::from_min_size(
                    pos2(inner.min.x, inner.min.y + 21.0),
                    egui::vec2(inner.width(), 5.0),
                ),
                percent / 100.0,
                usage_color(percent),
            );
        }
        return;
    }

    painter.text(
        pos2(inner.min.x, inner.min.y),
        Align2::LEFT_TOP,
        format!("{used_gb:.1} / {total_gb:.1} GB"),
        FontId::monospace(16.0),
        THEME.accent,
    );
    painter.text(
        pos2(inner.max.x, inner.min.y + 4.0),
        Align2::RIGHT_TOP,
        format!("{percent:.0}%"),
        FontId::monospace(10.0),
        THEME.muted,
    );

    bar(
        painter,
        Rect::from_min_size(
            pos2(inner.min.x, inner.min.y + 26.0),
            egui::vec2(inner.width(), 6.0),
        ),
        percent / 100.0,
        usage_color(percent),
    );

    let swap_percent = if metrics.swap_total > 0 {
        metrics.swap_used as f32 / metrics.swap_total as f32 * 100.0
    } else {
        0.0
    };
    painter.text(
        pos2(inner.min.x, inner.min.y + 40.0),
        Align2::LEFT_TOP,
        tr("交换", "SWAP"),
        FontId::monospace(9.0),
        THEME.muted,
    );
    painter.text(
        pos2(inner.max.x, inner.min.y + 40.0),
        Align2::RIGHT_TOP,
        if metrics.swap_total == 0 {
            tr("无", "none").to_string()
        } else {
            format!("{swap_percent:.0}%")
        },
        FontId::monospace(9.0),
        THEME.muted,
    );
    bar(
        painter,
        Rect::from_min_size(
            pos2(inner.min.x, inner.min.y + 54.0),
            egui::vec2(inner.width(), 4.0),
        ),
        swap_percent / 100.0,
        THEME.accent_dim,
    );

    painter.text(
        pos2(inner.min.x, inner.max.y - 4.0),
        Align2::LEFT_BOTTOM,
        pick(
            format!("{} 个进程", metrics.processes),
            format!("{} PROCESSES", metrics.processes),
        ),
        FontId::monospace(9.0),
        THEME.muted,
    );
}

pub fn format_uptime(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let minutes = (seconds % 3_600) / 60;
    if days > 0 {
        format!("{days}d {hours:02}:{minutes:02}")
    } else {
        format!("{hours:02}:{minutes:02}")
    }
}

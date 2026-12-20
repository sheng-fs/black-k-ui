use egui::{Align2, FontId, Painter, Rect, pos2};

use crate::app::i18n::{pick, tr};
use crate::app::theme::THEME;
use crate::core::metrics::{MetricsSnapshot, human_rate};
use crate::services::netmon::Peer;
use crate::ui::components::graph::line_graph;
use crate::ui::components::panel::{clamp_text, panel};

pub fn draw_network(painter: &Painter, rect: Rect, metrics: &MetricsSnapshot, peers: &[Peer]) {
    let inner = panel(painter, rect, tr("网络 // 流量", "NETWORK // TRAFFIC"));

    painter.text(
        pos2(inner.min.x, inner.min.y),
        Align2::LEFT_TOP,
        format!("↓ {}", human_rate(metrics.net_rx)),
        FontId::monospace(10.0),
        THEME.accent,
    );
    painter.text(
        pos2(inner.min.x + inner.width() * 0.5, inner.min.y),
        Align2::LEFT_TOP,
        format!("↑ {}", human_rate(metrics.net_tx)),
        FontId::monospace(10.0),
        THEME.cyan,
    );
    painter.text(
        pos2(inner.max.x, inner.min.y),
        Align2::RIGHT_TOP,
        pick(
            format!("{} 节点", peers.len()),
            format!("{} PEERS", peers.len()),
        ),
        FontId::monospace(8.5),
        THEME.muted,
    );

    let body = Rect::from_min_max(
        pos2(inner.min.x, inner.min.y + 18.0),
        pos2(inner.max.x, inner.max.y),
    );
    if body.height() < 20.0 {
        return;
    }
    let graph_width = (body.width() * 0.54).max(80.0);
    let graph_rect = Rect::from_min_max(body.min, pos2(body.min.x + graph_width, body.max.y));
    line_graph(
        painter,
        graph_rect,
        &[
            (metrics.net_rx_hist.as_slice(), THEME.accent),
            (metrics.net_tx_hist.as_slice(), THEME.cyan),
        ],
        1024.0,
    );
    painter.text(
        pos2(graph_rect.max.x - 4.0, graph_rect.max.y - 3.0),
        Align2::RIGHT_BOTTOM,
        "60s",
        FontId::monospace(7.0),
        THEME.muted,
    );

    // Remote peers resolved by the connection watcher.
    let list = Rect::from_min_max(pos2(graph_rect.max.x + 8.0, body.min.y), body.max);
    if list.width() < 40.0 {
        return;
    }
    let rows = ((list.height() + 2.0) / 12.0).floor() as usize;
    let clip = painter.with_clip_rect(list);
    for (index, peer) in peers.iter().take(rows.max(1)).enumerate() {
        let y = list.min.y + index as f32 * 12.0;
        let color = if peer.local {
            THEME.muted
        } else {
            THEME.accent
        };
        let place = if peer.place.is_empty() {
            peer.ip.to_string()
        } else {
            peer.place.clone()
        };
        let place = clamp_text(&place, 16);
        clip.text(
            pos2(list.min.x, y),
            Align2::LEFT_TOP,
            format!("{}:{:<5}", peer.ip, peer.port),
            FontId::monospace(7.5),
            THEME.muted,
        );
        clip.text(
            pos2(list.min.x, y + 6.0),
            Align2::LEFT_TOP,
            place,
            FontId::monospace(8.0),
            color,
        );
    }
    if peers.is_empty() {
        painter.text(
            pos2(list.min.x, list.min.y),
            Align2::LEFT_TOP,
            tr("暂无远程节点", "no remote peers"),
            FontId::monospace(8.0),
            THEME.muted,
        );
    }
}

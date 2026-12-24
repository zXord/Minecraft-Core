//! Isolate live telemetry from the editable dashboard. Replacing this
//! read-only document never reloads a command or unsaved port/RAM field.
use super::*;

impl Page<'_> {
    pub(super) fn readout(&self) -> Result<Response> {
        let snap = self
            .service
            .hub
            .process(&self.item.id)
            .map(|p| p.snapshot())
            .unwrap_or_default();
        let active = snap.state.active();
        let refresh = if active {
            "<meta http-equiv=refresh content=2>"
        } else {
            ""
        };
        let mut html = format!(
            r#"<!doctype html><html lang="en"><head><meta charset="utf-8">{refresh}<title>Server metrics and console</title><style>{}</style></head><body>"#,
            include_str!("live.css")
        );
        if active {
            html.push_str("<div class=stats>");
            let cards = [
                ("Java memory", snap.java_memory_label()),
                ("Heap limit", format!("{} GB", self.cfg.max_ram)),
                ("Uptime", snap.elapsed_label()),
                ("Players online", snap.players.len().to_string()),
            ];
            for (name, value) in cards {
                write!(
                    html,
                    "<section><h3>{name}</h3><strong>{value}</strong></section>"
                )?;
            }
            html.push_str("</div>");
        }
        html.push_str("<pre aria-label='Server Console'><span>");
        if snap.lines.is_empty() {
            html.push_str("<i>No console output yet.</i>");
        } else {
            for line in snap.lines.iter().skip(snap.lines.len().saturating_sub(500)) {
                writeln!(html, "{}", esc(line))?;
            }
        }
        html.push_str("</span></pre></body></html>");
        let mut response = Html(html).into_response();
        response.extensions_mut().insert(LiveReadout);
        Ok(response)
    }
}
